//! Opt-in SQLite WAL channel-scoped geofencing and alert rules engine.
//!
//! Persists channel-scoped polygon rules (enter/exit/both, filtered by CoT
//! affiliation, optional `broadcast_cot` TAK `b-a-g` alert emission) and
//! bounded breach history with acknowledgement tracking. Evaluates incoming
//! authorized CoT track positions (mTLS XML, decoded TAK Protocol v1, and
//! loopback UDP ingest) with deterministic ray-casting point-in-polygon
//! geometry and a bounded in-memory `(rule_id, uid) -> inside` state tracker
//! so crossings fire once without alert storms. Ignores synthetic
//! `rt-geofence-*` UIDs so emitted CoT alerts can never self-loop.
use crate::{channel, device, shared_point::zulu};
use roxmltree::{Document, ParsingOptions};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, TransactionBehavior, params, types::Value as SqlValue,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Maximum number of geofence rules persisted in the store.
pub const MAX_GEOFENCE_RULES: usize = 256;
/// Maximum number of breach history rows retained (oldest-first pruning).
pub const MAX_GEOFENCE_BREACHES: usize = 2_000;
/// Maximum number of `(rule_id, uid)` inside/outside transition states held in memory.
pub const MAX_TRACKED_STATES: usize = 10_000;
/// Minimum vertices for a valid geofence polygon.
pub const MIN_VERTICES: usize = 3;
/// Maximum vertices for a valid geofence polygon.
pub const MAX_VERTICES: usize = 64;
/// Maximum rule name length in characters.
pub const MAX_RULE_NAME_CHARS: usize = 96;
/// Prefix reserved for synthetic CoT alerts broadcast by the geofence engine.
pub const SYNTHETIC_UID_PREFIX: &str = "rt-geofence-";

const MAX_UID_LEN: usize = 256;
const MAX_COT_TYPE_LEN: usize = 128;
const MAX_CALLSIGN_LEN: usize = 96;
const ALERT_STALE_MS: i64 = 15 * 60 * 1000;
const BOUNDARY_EPSILON: f64 = 1e-12;

const SCHEMA_SQL: &str = "
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS geofence_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS geofence_rules (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    channel TEXT NOT NULL,
    trigger_mode TEXT NOT NULL CHECK (trigger_mode IN ('enter', 'exit', 'both')),
    affiliation TEXT NOT NULL CHECK (affiliation IN ('all', 'friendly', 'hostile', 'neutral', 'unknown')),
    vertices_json TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    broadcast_cot INTEGER NOT NULL CHECK (broadcast_cot IN (0, 1)),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_geofence_rules_channel_enabled
    ON geofence_rules(channel, enabled);
CREATE TABLE IF NOT EXISTS geofence_breaches (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    rule_id INTEGER NOT NULL,
    rule_name TEXT NOT NULL,
    channel TEXT NOT NULL,
    uid TEXT NOT NULL,
    callsign TEXT NOT NULL,
    cot_type TEXT NOT NULL,
    affiliation TEXT NOT NULL,
    transition TEXT NOT NULL CHECK (transition IN ('enter', 'exit')),
    lat REAL NOT NULL,
    lon REAL NOT NULL,
    occurred_at_ms INTEGER NOT NULL,
    acknowledged_at_ms INTEGER,
    acknowledged_by TEXT
);
CREATE INDEX IF NOT EXISTS idx_geofence_breaches_channel_time
    ON geofence_breaches(channel, occurred_at_ms DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_geofence_breaches_rule_id
    ON geofence_breaches(rule_id);
COMMIT;
";

fn io_error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn clean_text(raw: &str, max_chars: usize) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{FFFE}' | '\u{FFFF}'))
        .take(max_chars)
        .collect()
}

fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\u{0000}'..='\u{0008}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000E}'..='\u{001F}'
            | '\u{FFFE}'
            | '\u{FFFF}' => {}
            other => out.push(other),
        }
    }
    out
}

/// Structured error for geofence store operations so SQLite failures map cleanly to HTTP 503.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    Invalid(String),
    Forbidden(&'static str),
    NotFound,
    Conflict(&'static str),
    Unavailable,
}

impl StoreError {
    pub fn status(&self) -> u16 {
        match self {
            Self::Invalid(_) => 400,
            Self::Forbidden(_) => 403,
            Self::NotFound => 404,
            Self::Conflict(_) => 409,
            Self::Unavailable => 503,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Invalid(msg) => msg,
            Self::Forbidden(msg) | Self::Conflict(msg) => msg,
            Self::NotFound => "Unknown geofence resource.",
            Self::Unavailable => "Geofence store is temporarily unavailable.",
        }
    }
}

/// Crossing direction that triggers a geofence rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerMode {
    Enter,
    Exit,
    Both,
}

impl TriggerMode {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "enter" => Ok(Self::Enter),
            "exit" => Ok(Self::Exit),
            "both" => Ok(Self::Both),
            _ => Err("triggerMode must be enter, exit, or both.".into()),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Enter => "enter",
            Self::Exit => "exit",
            Self::Both => "both",
        }
    }

    pub fn matches(self, transition: Transition) -> bool {
        matches!(
            (self, transition),
            (Self::Enter, Transition::Enter) | (Self::Exit, Transition::Exit) | (Self::Both, _)
        )
    }
}

/// CoT affiliation filter applied by a geofence rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AffiliationFilter {
    All,
    Friendly,
    Hostile,
    Neutral,
    Unknown,
}

impl AffiliationFilter {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "all" => Ok(Self::All),
            "friendly" => Ok(Self::Friendly),
            "hostile" => Ok(Self::Hostile),
            "neutral" => Ok(Self::Neutral),
            "unknown" => Ok(Self::Unknown),
            _ => Err("affiliation must be all, friendly, hostile, neutral, or unknown.".into()),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Friendly => "friendly",
            Self::Hostile => "hostile",
            Self::Neutral => "neutral",
            Self::Unknown => "unknown",
        }
    }

    pub fn matches(self, track_affiliation: &str) -> bool {
        match self {
            Self::All => true,
            other => other.as_str() == track_affiliation,
        }
    }
}

/// Recorded boundary crossing direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    Enter,
    Exit,
}

impl Transition {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "enter" => Ok(Self::Enter),
            "exit" => Ok(Self::Exit),
            _ => Err("invalid geofence transition".into()),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Enter => "enter",
            Self::Exit => "exit",
        }
    }
}

/// Classify a CoT event `type` attribute into a canonical affiliation label.
pub fn classify_cot_affiliation(cot_type: &str) -> &'static str {
    if cot_type == "a-f" || cot_type.starts_with("a-f-") {
        "friendly"
    } else if cot_type == "a-h" || cot_type.starts_with("a-h-") {
        "hostile"
    } else if cot_type == "a-n" || cot_type.starts_with("a-n-") {
        "neutral"
    } else if cot_type == "a-u" || cot_type.starts_with("a-u-") {
        "unknown"
    } else {
        "other"
    }
}

/// Validate a geofence rule display name (1–96 non-control characters after trimming).
pub fn validate_rule_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_RULE_NAME_CHARS
        || trimmed
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{FFFE}' | '\u{FFFF}'))
    {
        return Err("Geofence name must be 1-96 non-control characters.".into());
    }
    Ok(trimmed.to_owned())
}

/// Validate `3..=64` finite WGS84 `[lat, lon]` polygon vertices with at least 3 distinct points.
pub fn validate_vertices(raw: &[[f64; 2]]) -> Result<Vec<[f64; 2]>, String> {
    if !(MIN_VERTICES..=MAX_VERTICES).contains(&raw.len()) {
        return Err(format!(
            "Geofence polygon requires between {MIN_VERTICES} and {MAX_VERTICES} vertices."
        ));
    }
    let mut out = Vec::with_capacity(raw.len());
    let mut distinct: Vec<[f64; 2]> = Vec::new();
    for &[lat, lon] in raw {
        if !lat.is_finite()
            || !lon.is_finite()
            || !(-90.0..=90.0).contains(&lat)
            || !(-180.0..=180.0).contains(&lon)
        {
            return Err(
                "Every vertex must be finite WGS84 [lat, lon] within [-90, 90] and [-180, 180]."
                    .into(),
            );
        }
        let norm = [
            if lat == 0.0 { 0.0 } else { lat },
            if lon == 0.0 { 0.0 } else { lon },
        ];
        if !distinct
            .iter()
            .any(|d| (d[0] - norm[0]).abs() <= 1e-9 && (d[1] - norm[1]).abs() <= 1e-9)
        {
            distinct.push(norm);
        }
        out.push(norm);
    }
    if distinct.len() < MIN_VERTICES {
        return Err("Geofence polygon must have at least 3 distinct vertices.".into());
    }
    Ok(out)
}

fn point_on_segment(lat: f64, lon: f64, a: [f64; 2], b: [f64; 2]) -> bool {
    let min_lat = a[0].min(b[0]) - BOUNDARY_EPSILON;
    let max_lat = a[0].max(b[0]) + BOUNDARY_EPSILON;
    let min_lon = a[1].min(b[1]) - BOUNDARY_EPSILON;
    let max_lon = a[1].max(b[1]) + BOUNDARY_EPSILON;
    if lat < min_lat || lat > max_lat || lon < min_lon || lon > max_lon {
        return false;
    }
    let dx = b[1] - a[1];
    let dy = b[0] - a[0];
    let len_sq = dx * dx + dy * dy;
    if len_sq <= BOUNDARY_EPSILON * BOUNDARY_EPSILON {
        return (lat - a[0]).hypot(lon - a[1]) <= BOUNDARY_EPSILON;
    }
    let cross = (lat - a[0]) * dx - (lon - a[1]) * dy;
    cross.abs() <= BOUNDARY_EPSILON * len_sq.sqrt()
}

/// Deterministic ray-casting point-in-polygon test in WGS84 `[lat, lon]` coordinates.
///
/// Treats vertices and polygon edges as inclusively inside. Returns `false` for
/// non-finite coordinates or polygons with fewer than 3 vertices.
pub fn point_in_polygon(lat: f64, lon: f64, vertices: &[[f64; 2]]) -> bool {
    if !lat.is_finite() || !lon.is_finite() || vertices.len() < MIN_VERTICES {
        return false;
    }
    let n = vertices.len();
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let vi = vertices[i];
        let vj = vertices[j];
        if !vi[0].is_finite() || !vi[1].is_finite() || !vj[0].is_finite() || !vj[1].is_finite() {
            return false;
        }
        if point_on_segment(lat, lon, vj, vi) {
            return true;
        }
        let straddles = (vi[0] > lat) != (vj[0] > lat);
        if straddles {
            let intersect_lon = vi[1] + (lat - vi[0]) * (vj[1] - vi[1]) / (vj[0] - vi[0]);
            if lon < intersect_lon {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

/// Persisted channel-scoped geofence rule.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub id: i64,
    pub name: String,
    pub channel: String,
    pub trigger_mode: TriggerMode,
    pub affiliation: AffiliationFilter,
    pub vertices: Vec<[f64; 2]>,
    pub enabled: bool,
    pub broadcast_cot: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl Rule {
    /// Render sanitized JSON fields for `/map/api/geofences` and SSE pushes.
    pub fn json(&self, can_manage: bool) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "channel": self.channel,
            "triggerMode": self.trigger_mode.as_str(),
            "affiliation": self.affiliation.as_str(),
            "vertices": self.vertices,
            "enabled": self.enabled,
            "broadcastCot": self.broadcast_cot,
            "createdAt": self.created_at_ms as f64 / 1e3,
            "updatedAt": self.updated_at_ms as f64 / 1e3,
            "canManage": can_manage,
        })
    }
}

/// Validated input for creating or updating a geofence rule.
#[derive(Clone, Debug, PartialEq)]
pub struct RuleInput {
    pub name: String,
    pub channel: String,
    pub trigger_mode: TriggerMode,
    pub affiliation: AffiliationFilter,
    pub vertices: Vec<[f64; 2]>,
    pub enabled: bool,
    pub broadcast_cot: bool,
}

/// Persisted geofence breach record.
#[derive(Clone, Debug, PartialEq)]
pub struct Breach {
    pub id: i64,
    pub rule_id: i64,
    pub rule_name: String,
    pub channel: String,
    pub uid: String,
    pub callsign: String,
    pub cot_type: String,
    pub affiliation: String,
    pub transition: Transition,
    pub lat: f64,
    pub lon: f64,
    pub occurred_at_ms: i64,
    pub acknowledged_at_ms: Option<i64>,
    pub acknowledged_by: Option<String>,
}

impl Breach {
    /// Render sanitized JSON fields for `/map/api/geofences/breaches` and SSE pushes.
    pub fn json(&self, can_acknowledge: bool) -> Value {
        json!({
            "id": self.id,
            "ruleId": self.rule_id,
            "ruleName": self.rule_name,
            "channel": self.channel,
            "uid": self.uid,
            "callsign": self.callsign,
            "cotType": self.cot_type,
            "affiliation": self.affiliation,
            "transition": self.transition.as_str(),
            "latitude": self.lat,
            "longitude": self.lon,
            "occurredAt": self.occurred_at_ms as f64 / 1e3,
            "acknowledgedAt": self.acknowledged_at_ms.map(|ms| ms as f64 / 1e3),
            "acknowledgedBy": self.acknowledged_by,
            "canAcknowledge": can_acknowledge,
        })
    }
}

/// Breach paired with whether its triggering rule requested TAK CoT broadcast.
#[derive(Clone, Debug, PartialEq)]
pub struct TriggeredBreach {
    pub breach: Breach,
    pub broadcast_cot: bool,
}

/// Summary counts for Admin Health and Prometheus metrics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub rule_count: u64,
    pub enabled_rule_count: u64,
    pub breach_count: u64,
    pub unacknowledged_count: u64,
}

/// Parsed positional CoT track attributes used for geofence evaluation.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedTrack {
    pub uid: String,
    pub callsign: String,
    pub cot_type: String,
    pub affiliation: &'static str,
    pub lat: f64,
    pub lon: f64,
}

/// Extract positional track fields from a CoT XML `<event>`.
///
/// Ignores non-track CoT types (`b-*`, `t-*`), malformed XML/DTDs, invalid
/// coordinates, and synthetic `rt-geofence-*` UIDs so emitted alerts can never
/// trigger self-loops.
pub fn parse_track(event: &[u8]) -> Option<ParsedTrack> {
    let xml = std::str::from_utf8(event).ok()?;
    let document = Document::parse_with_options(
        xml,
        ParsingOptions {
            allow_dtd: false,
            ..Default::default()
        },
    )
    .ok()?;
    let root = document.root_element();
    if !root.has_tag_name("event") {
        return None;
    }
    let cot_type = root.attribute("type")?.trim();
    if !cot_type.starts_with("a-")
        || cot_type.len() > MAX_COT_TYPE_LEN
        || cot_type.chars().any(char::is_control)
    {
        return None;
    }
    let uid: String = root
        .attribute("uid")?
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{FFFE}' | '\u{FFFF}'))
        .collect();
    if uid.is_empty() || uid.len() > MAX_UID_LEN || uid.starts_with(SYNTHETIC_UID_PREFIX) {
        return None;
    }
    let point = root.children().find(|n| n.has_tag_name("point"))?;
    let lat: f64 = point.attribute("lat")?.parse().ok()?;
    let lon: f64 = point.attribute("lon")?.parse().ok()?;
    if !lat.is_finite()
        || !lon.is_finite()
        || !(-90.0..=90.0).contains(&lat)
        || !(-180.0..=180.0).contains(&lon)
    {
        return None;
    }
    let callsign = root
        .children()
        .find(|n| n.has_tag_name("detail"))
        .and_then(|detail| detail.children().find(|n| n.has_tag_name("contact")))
        .and_then(|contact| contact.attribute("callsign"))
        .map(|raw| clean_text(raw, MAX_CALLSIGN_LEN))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| uid.chars().take(MAX_CALLSIGN_LEN).collect());
    let affiliation = classify_cot_affiliation(cot_type);
    Some(ParsedTrack {
        uid,
        callsign,
        cot_type: cot_type.to_owned(),
        affiliation,
        lat,
        lon,
    })
}

/// Build a strictly XML-escaped TAK CoT geofence alert (`type="b-a-g"`) for
/// `breach`, using a synthetic `rt-geofence-<rule_id>-<breach_id>` UID.
pub fn build_alert_cot(breach: &Breach) -> Vec<u8> {
    let uid = format!("{SYNTHETIC_UID_PREFIX}{}-{}", breach.rule_id, breach.id);
    let now_z = zulu(breach.occurred_at_ms);
    let stale_z = zulu(breach.occurred_at_ms.saturating_add(ALERT_STALE_MS));
    let raw_callsign = format!("GEOFENCE: {}", breach.rule_name);
    let callsign = escape_xml(&clean_text(&raw_callsign, MAX_CALLSIGN_LEN));
    let verb = match breach.transition {
        Transition::Enter => "entered",
        Transition::Exit => "exited",
    };
    let raw_remarks = format!(
        "Geofence '{}' ({}) {} by {} [{}] on channel '{}'",
        breach.rule_name,
        breach.transition.as_str(),
        verb,
        breach.callsign,
        breach.uid,
        breach.channel
    );
    let remarks = escape_xml(&raw_remarks);
    format!(
        concat!(
            r#"<event version="2.0" uid="{uid}" type="b-a-g" time="{now}" start="{now}" stale="{stale}" how="h-g-i-g-o">"#,
            r#"<point lat="{lat:.6}" lon="{lon:.6}" hae="9999999.0" ce="9999999.0" le="9999999.0"/>"#,
            r#"<detail><contact callsign="{callsign}"/><remarks>{remarks}</remarks></detail>"#,
            r#"</event>"#,
        ),
        uid = uid,
        now = now_z,
        stale = stale_z,
        lat = breach.lat,
        lon = breach.lon,
        callsign = callsign,
        remarks = remarks,
    )
    .into_bytes()
}

struct StateTracker {
    seq: u64,
    max_entries: usize,
    entries: HashMap<(i64, String), (bool, u64)>,
}

impl StateTracker {
    fn new(max_entries: usize) -> Self {
        Self {
            seq: 0,
            max_entries,
            entries: HashMap::new(),
        }
    }

    fn update(&mut self, rule_id: i64, uid: &str, inside: bool) -> Option<Transition> {
        self.seq = self.seq.wrapping_add(1);
        let key = (rule_id, uid.to_owned());
        if let Some((prev_inside, touched)) = self.entries.get_mut(&key) {
            let previous = *prev_inside;
            *prev_inside = inside;
            *touched = self.seq;
            return match (previous, inside) {
                (false, true) => Some(Transition::Enter),
                (true, false) => Some(Transition::Exit),
                _ => None,
            };
        }
        if self.entries.len() >= self.max_entries
            && let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, touched))| *touched)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest_key);
        }
        self.entries.insert(key, (inside, self.seq));
        // A track first observed already inside a zone counts as an initial
        // entry (checked against the rule's trigger_mode: `exit`-only rules
        // simply record `inside = true` and fire when it later exits).
        if inside {
            Some(Transition::Enter)
        } else {
            None
        }
    }

    fn clear_rule(&mut self, rule_id: i64) {
        self.entries.retain(|(id, _), _| *id != rule_id);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Durable SQLite WAL store for channel-scoped geofence rules and breach history.
#[derive(Clone)]
pub struct Store {
    path: PathBuf,
    max_rules: usize,
    max_breaches: usize,
    write_lock: Arc<Mutex<()>>,
    tracker: Arc<Mutex<StateTracker>>,
}

impl Store {
    /// Open an existing geofence store or initialize a new one at `path`.
    ///
    /// Enables SQLite WAL mode and fails closed if an existing path is not a
    /// regular file, fails SQLite integrity checks, or has an invalid schema.
    pub fn open_or_init(path: &Path) -> io::Result<Self> {
        let exists = match fs::symlink_metadata(path) {
            Ok(meta) => {
                if !meta.is_file() {
                    return Err(io_error("geofence store path must be a regular file"));
                }
                true
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(err),
        };

        let now = now_ms();
        if !exists {
            let db = Connection::open(path).map_err(io_error)?;
            db.busy_timeout(Duration::from_secs(5)).map_err(io_error)?;
            let _: String = db
                .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))
                .map_err(io_error)?;
            db.execute_batch(SCHEMA_SQL).map_err(io_error)?;
            db.execute(
                "INSERT INTO geofence_meta (id, schema_version, updated_at_ms) VALUES (1, 1, ?1)",
                [now],
            )
            .map_err(io_error)?;
            crate::audit::record("geofence_store", "initialized", None, None);
        } else {
            let db = open_db(path, false)?;
            verify_integrity_and_schema(&db)?;
            let mode: String = db
                .query_row("PRAGMA journal_mode", [], |r| r.get(0))
                .map_err(io_error)?;
            drop(db);
            if !mode.eq_ignore_ascii_case("wal")
                && let Ok(writer) = open_db(path, true)
            {
                let _ =
                    writer.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0));
            }
        }

        Ok(Self {
            path: path.to_path_buf(),
            max_rules: MAX_GEOFENCE_RULES,
            max_breaches: MAX_GEOFENCE_BREACHES,
            write_lock: Arc::new(Mutex::new(())),
            tracker: Arc::new(Mutex::new(StateTracker::new(MAX_TRACKED_STATES))),
        })
    }

    /// Open an already-initialized geofence store without creating a new file.
    pub fn open_existing(path: &Path) -> io::Result<Self> {
        let db = open_db(path, false)?;
        verify_integrity_and_schema(&db)?;
        Ok(Self {
            path: path.to_path_buf(),
            max_rules: MAX_GEOFENCE_RULES,
            max_breaches: MAX_GEOFENCE_BREACHES,
            write_lock: Arc::new(Mutex::new(())),
            tracker: Arc::new(Mutex::new(StateTracker::new(MAX_TRACKED_STATES))),
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Override store caps for deterministic unit/integration tests.
    pub fn with_limits(
        mut self,
        max_rules: usize,
        max_breaches: usize,
        max_tracked_states: usize,
    ) -> io::Result<Self> {
        if max_rules == 0
            || max_rules > MAX_GEOFENCE_RULES
            || max_breaches == 0
            || max_breaches > MAX_GEOFENCE_BREACHES
            || max_tracked_states == 0
            || max_tracked_states > MAX_TRACKED_STATES
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid geofence store limits",
            ));
        }
        self.max_rules = max_rules;
        self.max_breaches = max_breaches;
        self.tracker = Arc::new(Mutex::new(StateTracker::new(max_tracked_states)));
        Ok(self)
    }

    fn connect(&self, write: bool) -> Result<Connection, StoreError> {
        let db = open_db(&self.path, write).map_err(|_| StoreError::Unavailable)?;
        verify_schema(&db).map_err(|_| StoreError::Unavailable)?;
        Ok(db)
    }

    /// Return aggregate rule and breach counts for Admin Health and Prometheus metrics.
    pub fn status(&self) -> Result<Status, StoreError> {
        let db = self.connect(false)?;
        let (rule_count, enabled_rule_count): (i64, i64) = db
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN enabled = 1 THEN 1 ELSE 0 END), 0)
                 FROM geofence_rules",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|_| StoreError::Unavailable)?;
        let (breach_count, unacknowledged_count): (i64, i64) = db
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN acknowledged_at_ms IS NULL THEN 1 ELSE 0 END), 0)
                 FROM geofence_breaches",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|_| StoreError::Unavailable)?;
        Ok(Status {
            rule_count: u64::try_from(rule_count).unwrap_or(0),
            enabled_rule_count: u64::try_from(enabled_rule_count).unwrap_or(0),
            breach_count: u64::try_from(breach_count).unwrap_or(0),
            unacknowledged_count: u64::try_from(unacknowledged_count).unwrap_or(0),
        })
    }

    /// List geofence rules strictly restricted to `channels`.
    /// Connects and validates the store first so corrupt/missing stores always fail closed.
    pub fn list_rules_for_channels(&self, channels: &[String]) -> Result<Vec<Rule>, StoreError> {
        let db = self.connect(false)?;
        if channels.is_empty() {
            return Ok(Vec::new());
        }
        let mut sql = String::from(
            "SELECT id, name, channel, trigger_mode, affiliation, vertices_json,
                    enabled, broadcast_cot, created_at_ms, updated_at_ms
             FROM geofence_rules
             WHERE channel IN (",
        );
        let mut args = Vec::with_capacity(channels.len());
        for (i, ch) in channels.iter().enumerate() {
            if i > 0 {
                sql.push(',');
            }
            let _ = write!(sql, "?{}", i + 1);
            args.push(SqlValue::Text(ch.clone()));
        }
        sql.push_str(") ORDER BY channel ASC, name ASC, id ASC");
        let mut stmt = db.prepare(&sql).map_err(|_| StoreError::Unavailable)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args.iter()), map_rule_row)
            .map_err(|_| StoreError::Unavailable)?;
        let mut rules = Vec::new();
        for row in rows {
            rules.push(row.map_err(|_| StoreError::Unavailable)?);
        }
        Ok(rules)
    }

    /// Fetch a single geofence rule by ID.
    pub fn get_rule(&self, id: i64) -> Result<Option<Rule>, StoreError> {
        if id <= 0 {
            return Err(StoreError::Invalid("Invalid geofence rule ID.".into()));
        }
        let db = self.connect(false)?;
        db.query_row(
            "SELECT id, name, channel, trigger_mode, affiliation, vertices_json,
                    enabled, broadcast_cot, created_at_ms, updated_at_ms
             FROM geofence_rules WHERE id = ?1",
            [id],
            map_rule_row,
        )
        .optional()
        .map_err(|_| StoreError::Unavailable)
    }

    /// Create a validated geofence rule enforcing `MAX_GEOFENCE_RULES`.
    pub fn create_rule(&self, input: &RuleInput) -> Result<Rule, StoreError> {
        let name = validate_rule_name(&input.name).map_err(StoreError::Invalid)?;
        channel::validate_name(&input.channel).map_err(|e| StoreError::Invalid(e.to_string()))?;
        let vertices = validate_vertices(&input.vertices).map_err(StoreError::Invalid)?;
        let vertices_json =
            serde_json::to_string(&vertices).map_err(|_| StoreError::Unavailable)?;

        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| StoreError::Unavailable)?;
        let count: i64 = tx
            .query_row("SELECT COUNT(*) FROM geofence_rules", [], |r| r.get(0))
            .map_err(|_| StoreError::Unavailable)?;
        if usize::try_from(count).unwrap_or(usize::MAX) >= self.max_rules {
            return Err(StoreError::Conflict(
                "Maximum number of geofence rules reached.",
            ));
        }
        let now = now_ms();
        tx.execute(
            "INSERT INTO geofence_rules (
                name, channel, trigger_mode, affiliation, vertices_json,
                enabled, broadcast_cot, created_at_ms, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                &name,
                &input.channel,
                input.trigger_mode.as_str(),
                input.affiliation.as_str(),
                &vertices_json,
                i64::from(input.enabled),
                i64::from(input.broadcast_cot),
                now,
                now,
            ],
        )
        .map_err(|_| StoreError::Unavailable)?;
        let id = tx.last_insert_rowid();
        tx.commit().map_err(|_| StoreError::Unavailable)?;
        Ok(Rule {
            id,
            name,
            channel: input.channel.clone(),
            trigger_mode: input.trigger_mode,
            affiliation: input.affiliation,
            vertices,
            enabled: input.enabled,
            broadcast_cot: input.broadcast_cot,
            created_at_ms: now,
            updated_at_ms: now,
        })
    }

    /// Update an existing geofence rule and reset its in-memory crossing state.
    pub fn update_rule(&self, id: i64, input: &RuleInput) -> Result<Rule, StoreError> {
        if id <= 0 {
            return Err(StoreError::Invalid("Invalid geofence rule ID.".into()));
        }
        let name = validate_rule_name(&input.name).map_err(StoreError::Invalid)?;
        channel::validate_name(&input.channel).map_err(|e| StoreError::Invalid(e.to_string()))?;
        let vertices = validate_vertices(&input.vertices).map_err(StoreError::Invalid)?;
        let vertices_json =
            serde_json::to_string(&vertices).map_err(|_| StoreError::Unavailable)?;

        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| StoreError::Unavailable)?;
        let created_at_ms: Option<i64> = tx
            .query_row(
                "SELECT created_at_ms FROM geofence_rules WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| StoreError::Unavailable)?;
        let Some(created_at_ms) = created_at_ms else {
            return Err(StoreError::NotFound);
        };
        let now = now_ms();
        tx.execute(
            "UPDATE geofence_rules
             SET name = ?1, channel = ?2, trigger_mode = ?3, affiliation = ?4,
                 vertices_json = ?5, enabled = ?6, broadcast_cot = ?7, updated_at_ms = ?8
             WHERE id = ?9",
            params![
                &name,
                &input.channel,
                input.trigger_mode.as_str(),
                input.affiliation.as_str(),
                &vertices_json,
                i64::from(input.enabled),
                i64::from(input.broadcast_cot),
                now,
                id,
            ],
        )
        .map_err(|_| StoreError::Unavailable)?;
        tx.commit().map_err(|_| StoreError::Unavailable)?;
        self.tracker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear_rule(id);
        Ok(Rule {
            id,
            name,
            channel: input.channel.clone(),
            trigger_mode: input.trigger_mode,
            affiliation: input.affiliation,
            vertices,
            enabled: input.enabled,
            broadcast_cot: input.broadcast_cot,
            created_at_ms,
            updated_at_ms: now,
        })
    }

    /// Enable, disable, or toggle an existing geofence rule and reset its tracking state.
    pub fn set_rule_enabled(&self, id: i64, enabled: Option<bool>) -> Result<Rule, StoreError> {
        if id <= 0 {
            return Err(StoreError::Invalid("Invalid geofence rule ID.".into()));
        }
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| StoreError::Unavailable)?;
        let existing: Option<Rule> = tx
            .query_row(
                "SELECT id, name, channel, trigger_mode, affiliation, vertices_json,
                        enabled, broadcast_cot, created_at_ms, updated_at_ms
                 FROM geofence_rules WHERE id = ?1",
                [id],
                map_rule_row,
            )
            .optional()
            .map_err(|_| StoreError::Unavailable)?;
        let Some(mut rule) = existing else {
            return Err(StoreError::NotFound);
        };
        let next_enabled = enabled.unwrap_or(!rule.enabled);
        let now = now_ms();
        tx.execute(
            "UPDATE geofence_rules SET enabled = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![i64::from(next_enabled), now, id],
        )
        .map_err(|_| StoreError::Unavailable)?;
        tx.commit().map_err(|_| StoreError::Unavailable)?;
        self.tracker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear_rule(id);
        rule.enabled = next_enabled;
        rule.updated_at_ms = now;
        Ok(rule)
    }

    /// Delete a geofence rule by ID and clear its in-memory crossing state.
    pub fn delete_rule(&self, id: i64) -> Result<bool, StoreError> {
        if id <= 0 {
            return Err(StoreError::Invalid("Invalid geofence rule ID.".into()));
        }
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| StoreError::Unavailable)?;
        let deleted = tx
            .execute("DELETE FROM geofence_rules WHERE id = ?1", [id])
            .map_err(|_| StoreError::Unavailable)?;
        tx.commit().map_err(|_| StoreError::Unavailable)?;
        if deleted > 0 {
            self.tracker
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_rule(id);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// List breach history rows strictly restricted to `channels`, ordered newest first.
    /// Connects and validates the store first so corrupt/missing stores always fail closed.
    pub fn list_breaches_for_channels(
        &self,
        channels: &[String],
        limit: usize,
    ) -> Result<Vec<Breach>, StoreError> {
        let db = self.connect(false)?;
        if channels.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let clamped_limit = limit.min(self.max_breaches) as i64;
        let mut sql = String::from(
            "SELECT id, rule_id, rule_name, channel, uid, callsign, cot_type, affiliation,
                    transition, lat, lon, occurred_at_ms, acknowledged_at_ms, acknowledged_by
             FROM geofence_breaches
             WHERE channel IN (",
        );
        let mut args = Vec::with_capacity(channels.len() + 1);
        for (i, ch) in channels.iter().enumerate() {
            if i > 0 {
                sql.push(',');
            }
            let _ = write!(sql, "?{}", i + 1);
            args.push(SqlValue::Text(ch.clone()));
        }
        let limit_idx = args.len() + 1;
        let _ = write!(
            sql,
            ") ORDER BY occurred_at_ms DESC, id DESC LIMIT ?{limit_idx}"
        );
        args.push(SqlValue::Integer(clamped_limit));
        let mut stmt = db.prepare(&sql).map_err(|_| StoreError::Unavailable)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args.iter()), map_breach_row)
            .map_err(|_| StoreError::Unavailable)?;
        let mut breaches = Vec::new();
        for row in rows {
            breaches.push(row.map_err(|_| StoreError::Unavailable)?);
        }
        Ok(breaches)
    }

    /// Fetch a single breach record by ID.
    pub fn get_breach(&self, id: i64) -> Result<Option<Breach>, StoreError> {
        if id <= 0 {
            return Err(StoreError::Invalid("Invalid breach ID.".into()));
        }
        let db = self.connect(false)?;
        db.query_row(
            "SELECT id, rule_id, rule_name, channel, uid, callsign, cot_type, affiliation,
                    transition, lat, lon, occurred_at_ms, acknowledged_at_ms, acknowledged_by
             FROM geofence_breaches WHERE id = ?1",
            [id],
            map_breach_row,
        )
        .optional()
        .map_err(|_| StoreError::Unavailable)
    }

    /// Mark a breach as acknowledged (idempotent if already acknowledged).
    pub fn acknowledge_breach(&self, id: i64, actor: &str) -> Result<Breach, StoreError> {
        if id <= 0 {
            return Err(StoreError::Invalid("Invalid breach ID.".into()));
        }
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| StoreError::Unavailable)?;
        let existing: Option<Breach> = tx
            .query_row(
                "SELECT id, rule_id, rule_name, channel, uid, callsign, cot_type, affiliation,
                        transition, lat, lon, occurred_at_ms, acknowledged_at_ms, acknowledged_by
                 FROM geofence_breaches WHERE id = ?1",
                [id],
                map_breach_row,
            )
            .optional()
            .map_err(|_| StoreError::Unavailable)?;
        let Some(mut breach) = existing else {
            return Err(StoreError::NotFound);
        };
        if breach.acknowledged_at_ms.is_none() {
            let now = now_ms();
            tx.execute(
                "UPDATE geofence_breaches
                 SET acknowledged_at_ms = ?1, acknowledged_by = ?2
                 WHERE id = ?3",
                params![now, actor, id],
            )
            .map_err(|_| StoreError::Unavailable)?;
            breach.acknowledged_at_ms = Some(now);
            breach.acknowledged_by = Some(actor.to_owned());
        }
        tx.commit().map_err(|_| StoreError::Unavailable)?;
        Ok(breach)
    }

    /// Evaluate an incoming CoT event attributed to `sender` (64-hex SHA-256 identity)
    /// against all enabled geofence rules on the sender's currently authorized `send` channels.
    pub fn evaluate_identity(
        &self,
        devices: &device::Store,
        sender: &str,
        channel_scope: Option<&str>,
        event: &[u8],
        session: Option<&str>,
    ) -> Result<Vec<TriggeredBreach>, StoreError> {
        self.evaluate_identity_at(devices, sender, channel_scope, event, session, now_ms())
    }

    /// Deterministic-clock version of `evaluate_identity` for unit and integration tests.
    pub fn evaluate_identity_at(
        &self,
        devices: &device::Store,
        sender: &str,
        channel_scope: Option<&str>,
        event: &[u8],
        session: Option<&str>,
        now: i64,
    ) -> Result<Vec<TriggeredBreach>, StoreError> {
        let Some(track) = parse_track(event) else {
            return Ok(Vec::new());
        };
        let send_channels: Vec<String> = match devices.publication_channels(sender) {
            Ok(channels) => channels
                .into_iter()
                .filter(|ch| channel_scope.is_none_or(|scope| scope == ch))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => return Ok(Vec::new()),
            Err(_) => return Err(StoreError::Unavailable),
        };
        if send_channels.is_empty() {
            return Ok(Vec::new());
        }

        let rules = self
            .load_enabled_rules_for_channels(&send_channels)
            .inspect_err(|_| {
                crate::audit::record("geofence_store", "unavailable", None, None);
            })?;
        if rules.is_empty() {
            return Ok(Vec::new());
        }

        let mut pending: Vec<(&Rule, Transition)> = Vec::new();
        {
            let mut tracker = self.tracker.lock().unwrap_or_else(|e| e.into_inner());
            for rule in &rules {
                if !rule.affiliation.matches(track.affiliation) {
                    continue;
                }
                let inside = point_in_polygon(track.lat, track.lon, &rule.vertices);
                if let Some(transition) = tracker.update(rule.id, &track.uid, inside)
                    && rule.trigger_mode.matches(transition)
                {
                    pending.push((rule, transition));
                }
            }
        }
        if pending.is_empty() {
            return Ok(Vec::new());
        }

        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut db = self.connect(true).inspect_err(|_| {
            crate::audit::record("geofence_store", "unavailable", None, None);
        })?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| {
                crate::audit::record("geofence_store", "unavailable", None, None);
                StoreError::Unavailable
            })?;
        let mut triggered = Vec::with_capacity(pending.len());
        for (rule, transition) in pending {
            tx.execute(
                "INSERT INTO geofence_breaches (
                    rule_id, rule_name, channel, uid, callsign, cot_type, affiliation,
                    transition, lat, lon, occurred_at_ms, acknowledged_at_ms, acknowledged_by
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, NULL, NULL)",
                params![
                    rule.id,
                    &rule.name,
                    &rule.channel,
                    &track.uid,
                    &track.callsign,
                    &track.cot_type,
                    track.affiliation,
                    transition.as_str(),
                    track.lat,
                    track.lon,
                    now,
                ],
            )
            .map_err(|_| StoreError::Unavailable)?;
            let breach_id = tx.last_insert_rowid();
            triggered.push(TriggeredBreach {
                breach: Breach {
                    id: breach_id,
                    rule_id: rule.id,
                    rule_name: rule.name.clone(),
                    channel: rule.channel.clone(),
                    uid: track.uid.clone(),
                    callsign: track.callsign.clone(),
                    cot_type: track.cot_type.clone(),
                    affiliation: track.affiliation.to_owned(),
                    transition,
                    lat: track.lat,
                    lon: track.lon,
                    occurred_at_ms: now,
                    acknowledged_at_ms: None,
                    acknowledged_by: None,
                },
                broadcast_cot: rule.broadcast_cot,
            });
        }

        // Enforce strict oldest-first breach history cap inside the same transaction.
        let total: i64 = tx
            .query_row("SELECT COUNT(*) FROM geofence_breaches", [], |r| r.get(0))
            .map_err(|_| StoreError::Unavailable)?;
        let cap = self.max_breaches as i64;
        if total > cap {
            let excess = total - cap;
            tx.execute(
                "DELETE FROM geofence_breaches WHERE id IN (
                    SELECT id FROM geofence_breaches ORDER BY occurred_at_ms ASC, id ASC LIMIT ?1
                 )",
                [excess],
            )
            .map_err(|_| StoreError::Unavailable)?;
        }
        tx.commit().map_err(|_| StoreError::Unavailable)?;

        for item in &triggered {
            crate::audit::record(
                "geofence_breach",
                item.breach.transition.as_str(),
                Some(sender),
                session,
            );
        }
        Ok(triggered)
    }

    fn load_enabled_rules_for_channels(
        &self,
        channels: &[String],
    ) -> Result<Vec<Rule>, StoreError> {
        let db = self.connect(false)?;
        if channels.is_empty() {
            return Ok(Vec::new());
        }
        let mut sql = String::from(
            "SELECT id, name, channel, trigger_mode, affiliation, vertices_json,
                    enabled, broadcast_cot, created_at_ms, updated_at_ms
             FROM geofence_rules
             WHERE enabled = 1 AND channel IN (",
        );
        let mut args = Vec::with_capacity(channels.len());
        for (i, ch) in channels.iter().enumerate() {
            if i > 0 {
                sql.push(',');
            }
            let _ = write!(sql, "?{}", i + 1);
            args.push(SqlValue::Text(ch.clone()));
        }
        sql.push_str(") ORDER BY id ASC");
        let mut stmt = db.prepare(&sql).map_err(|_| StoreError::Unavailable)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args.iter()), map_rule_row)
            .map_err(|_| StoreError::Unavailable)?;
        let mut rules = Vec::new();
        for row in rows {
            rules.push(row.map_err(|_| StoreError::Unavailable)?);
        }
        Ok(rules)
    }
}

fn map_rule_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Rule> {
    let trigger_raw: String = row.get(3)?;
    let affiliation_raw: String = row.get(4)?;
    let vertices_json: String = row.get(5)?;
    let enabled_int: i64 = row.get(6)?;
    let broadcast_int: i64 = row.get(7)?;

    let trigger_mode = TriggerMode::parse(&trigger_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, e.into())
    })?;
    let affiliation = AffiliationFilter::parse(&affiliation_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, e.into())
    })?;
    let vertices: Vec<[f64; 2]> = serde_json::from_str(&vertices_json).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let vertices = validate_vertices(&vertices).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, e.into())
    })?;

    Ok(Rule {
        id: row.get(0)?,
        name: row.get(1)?,
        channel: row.get(2)?,
        trigger_mode,
        affiliation,
        vertices,
        enabled: enabled_int != 0,
        broadcast_cot: broadcast_int != 0,
        created_at_ms: row.get(8)?,
        updated_at_ms: row.get(9)?,
    })
}

fn map_breach_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Breach> {
    let transition_raw: String = row.get(8)?;
    let transition = Transition::parse(&transition_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(8, rusqlite::types::Type::Text, e.into())
    })?;
    Ok(Breach {
        id: row.get(0)?,
        rule_id: row.get(1)?,
        rule_name: row.get(2)?,
        channel: row.get(3)?,
        uid: row.get(4)?,
        callsign: row.get(5)?,
        cot_type: row.get(6)?,
        affiliation: row.get(7)?,
        transition,
        lat: row.get(9)?,
        lon: row.get(10)?,
        occurred_at_ms: row.get(11)?,
        acknowledged_at_ms: row.get(12)?,
        acknowledged_by: row.get(13)?,
    })
}

fn open_db(path: &Path, write: bool) -> io::Result<Connection> {
    let db = match Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE) {
        Ok(db) => db,
        Err(err) if !write => Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| io_error(err))?,
        Err(err) => return Err(io_error(err)),
    };
    db.busy_timeout(if write {
        Duration::from_secs(5)
    } else {
        Duration::from_secs(2)
    })
    .map_err(io_error)?;
    if !write {
        db.execute_batch("PRAGMA query_only = ON;")
            .map_err(io_error)?;
    }
    Ok(db)
}

fn verify_schema(db: &Connection) -> io::Result<()> {
    let version: i64 = db
        .query_row(
            "SELECT schema_version FROM geofence_meta WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .map_err(|_| io_error("unsupported or corrupted geofence store"))?;
    if version != 1 {
        return Err(io_error("unsupported geofence store schema version"));
    }
    db.prepare(
        "SELECT id, name, channel, trigger_mode, affiliation, vertices_json,
                enabled, broadcast_cot, created_at_ms, updated_at_ms
         FROM geofence_rules",
    )
    .map_err(io_error)?;
    db.prepare(
        "SELECT id, rule_id, rule_name, channel, uid, callsign, cot_type, affiliation,
                transition, lat, lon, occurred_at_ms, acknowledged_at_ms, acknowledged_by
         FROM geofence_breaches",
    )
    .map_err(io_error)?;
    Ok(())
}

fn verify_integrity_and_schema(db: &Connection) -> io::Result<()> {
    let check: String = db
        .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
        .map_err(io_error)?;
    if !check.eq_ignore_ascii_case("ok") {
        return Err(io_error("geofence store failed SQLite integrity check"));
    }
    verify_schema(db)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_in_polygon_handles_convex_concave_boundaries_and_invalid_inputs() {
        // Unit square around (35.01, -109.98)
        let square = [
            [35.00, -110.00],
            [35.00, -109.96],
            [35.04, -109.96],
            [35.04, -110.00],
        ];
        assert!(point_in_polygon(35.02, -109.98, &square));
        assert!(!point_in_polygon(34.99, -109.98, &square));
        assert!(!point_in_polygon(35.05, -109.98, &square));
        assert!(!point_in_polygon(35.02, -110.01, &square));
        assert!(!point_in_polygon(35.02, -109.95, &square));
        // On edges and vertices (inclusive)
        assert!(point_in_polygon(35.00, -109.98, &square));
        assert!(point_in_polygon(35.04, -109.98, &square));
        assert!(point_in_polygon(35.02, -110.00, &square));
        assert!(point_in_polygon(35.00, -110.00, &square));

        // Concave U-shaped polygon (pocket in the middle is outside)
        let u_shape = [
            [0.0, 0.0],
            [0.0, 4.0],
            [4.0, 4.0],
            [4.0, 3.0],
            [1.0, 3.0],
            [1.0, 1.0],
            [4.0, 1.0],
            [4.0, 0.0],
        ];
        assert!(point_in_polygon(0.5, 2.0, &u_shape));
        assert!(point_in_polygon(3.0, 0.5, &u_shape));
        assert!(point_in_polygon(3.0, 3.5, &u_shape));
        assert!(!point_in_polygon(2.5, 2.0, &u_shape));
        // Ray aligned horizontally with inner reflex vertices at lat=1.0
        assert!(point_in_polygon(1.0, 0.5, &u_shape));
        assert!(!point_in_polygon(1.0, -0.5, &u_shape));
        assert!(!point_in_polygon(1.0, 4.5, &u_shape));

        // Degenerate / non-finite inputs fail closed (false)
        assert!(!point_in_polygon(f64::NAN, 0.0, &square));
        assert!(!point_in_polygon(35.02, f64::INFINITY, &square));
        assert!(!point_in_polygon(35.02, -109.98, &square[..2]));
    }

    #[test]
    fn state_tracker_prevents_storms_and_enforces_bound() {
        let mut tracker = StateTracker::new(3);
        // Outside first -> no transition
        assert_eq!(tracker.update(1, "u1", false), None);
        // Cross inside -> Enter once
        assert_eq!(tracker.update(1, "u1", true), Some(Transition::Enter));
        // Stay inside -> no duplicate Enter
        assert_eq!(tracker.update(1, "u1", true), None);
        assert_eq!(tracker.update(1, "u1", true), None);
        // Cross outside -> Exit once
        assert_eq!(tracker.update(1, "u1", false), Some(Transition::Exit));
        // Stay outside -> no duplicate Exit
        assert_eq!(tracker.update(1, "u1", false), None);

        // First observation already inside -> Enter once, then quiet
        assert_eq!(tracker.update(1, "u2", true), Some(Transition::Enter));
        assert_eq!(tracker.update(1, "u2", true), None);

        // Bounded eviction when exceeding max_entries=3
        assert_eq!(tracker.update(1, "u3", false), None);
        assert_eq!(tracker.len(), 3);
        assert_eq!(tracker.update(1, "u4", false), None);
        assert_eq!(tracker.len(), 3);
    }

    #[test]
    fn build_alert_cot_escapes_xml_converts_to_tak_v1_and_never_self_loops() {
        let breach = Breach {
            id: 42,
            rule_id: 7,
            rule_name: "North <Gate> & \"HQ\"".into(),
            channel: "ops".into(),
            uid: "UNIT-1".into(),
            callsign: "ALPHA <1> 'Lead'".into(),
            cot_type: "a-h-G-U-C".into(),
            affiliation: "hostile".into(),
            transition: Transition::Enter,
            lat: 35.02,
            lon: -109.98,
            occurred_at_ms: 1_766_200_000_000,
            acknowledged_at_ms: None,
            acknowledged_by: None,
        };
        let xml = build_alert_cot(&breach);
        let text = std::str::from_utf8(&xml).expect("valid UTF-8");
        let doc = Document::parse(text).expect("valid XML");
        let root = doc.root_element();
        assert_eq!(root.attribute("type"), Some("b-a-g"));
        assert_eq!(root.attribute("uid"), Some("rt-geofence-7-42"));
        let detail = root.children().find(|n| n.has_tag_name("detail")).unwrap();
        let contact = detail
            .children()
            .find(|n| n.has_tag_name("contact"))
            .unwrap();
        assert_eq!(
            contact.attribute("callsign"),
            Some("GEOFENCE: North <Gate> & \"HQ\"")
        );
        let remarks = detail
            .children()
            .find(|n| n.has_tag_name("remarks"))
            .unwrap();
        assert!(
            remarks
                .text()
                .unwrap()
                .contains("ALPHA <1> 'Lead' [UNIT-1] on channel 'ops'")
        );

        // Must convert cleanly to TAK Protocol v1 protobuf
        let proto = crate::encoding::to_protobuf(&xml, crate::MAX_EVENT_BYTES)
            .expect("geofence alert XML converts cleanly to TAK v1 protobuf");
        assert!(!proto.is_empty());

        // Must NEVER be re-evaluated by parse_track (both b-a-g and rt-geofence- guard)
        assert!(parse_track(&xml).is_none());
        let spoofed_atom = text.replace(r#"type="b-a-g""#, r#"type="a-h-G-U-C""#);
        assert!(
            parse_track(spoofed_atom.as_bytes()).is_none(),
            "rt-geofence-* UID must always be ignored even if CoT type is a-*"
        );
    }

    #[test]
    fn vertex_validation_enforces_bounds_and_distinct_points() {
        assert!(validate_vertices(&[[0.0, 0.0], [1.0, 1.0]]).is_err());
        assert!(validate_vertices(&[[0.0, 0.0], [0.0, 0.0], [1.0, 1.0]]).is_err());
        assert!(validate_vertices(&[[91.0, 0.0], [0.0, 0.0], [0.0, 1.0]]).is_err());
        assert!(validate_vertices(&[[0.0, 181.0], [0.0, 0.0], [1.0, 0.0]]).is_err());
        assert!(validate_vertices(&[[f64::NAN, 0.0], [0.0, 0.0], [1.0, 0.0]]).is_err());
        let too_many = vec![[10.0, 10.0]; MAX_VERTICES + 1];
        assert!(validate_vertices(&too_many).is_err());

        let valid = [[35.0, -110.0], [35.0, -109.9], [35.1, -109.9]];
        assert_eq!(validate_vertices(&valid).unwrap().len(), 3);
    }
}
