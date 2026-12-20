//! Opt-in SQLite WAL CoT track history store with bounded retention and KML/GeoJSON export.
//!
//! Records authorized CoT position/track updates tagged with each authorized source
//! channel and server-receipt UTC timestamp. Enforces a persisted retention window
//! (`1..=8760` hours, default `168` = 7 days) and a strict row cap (`MAX_HISTORY_ROWS`)
//! with oldest-first eviction so disk usage stays bounded. All reads and exports fail
//! closed if the store is missing, corrupted, or unavailable.
use crate::{channel, device, shared_point::zulu};
use roxmltree::Document;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params, types::Value as SqlValue};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Default retention window when newly initializing a history store (7 days).
pub const DEFAULT_RETENTION_HOURS: u32 = 168;
/// Minimum supported retention window (1 hour).
pub const MIN_RETENTION_HOURS: u32 = 1;
/// Maximum supported retention window (365 days).
pub const MAX_RETENTION_HOURS: u32 = 8_760;
/// Maximum retained rows before oldest-first eviction kicks in.
pub const MAX_HISTORY_ROWS: usize = 100_000;
/// Default export record limit.
pub const DEFAULT_EXPORT_LIMIT: usize = 1_000;
/// Maximum export record limit per request/command.
pub const MAX_EXPORT_LIMIT: usize = 5_000;

const PRUNE_CADENCE_WRITES: u64 = 64;
const PRUNE_CADENCE_MS: i64 = 60_000;
const MS_PER_HOUR: i64 = 3_600_000;
const UNKNOWN_HAE_THRESHOLD: f64 = 9_999_990.0;
const MAX_UID_LEN: usize = 256;
const MAX_COT_TYPE_LEN: usize = 128;
const MAX_CALLSIGN_LEN: usize = 96;

const SCHEMA_SQL: &str = "
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS history_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    retention_hours INTEGER NOT NULL CHECK (retention_hours >= 1 AND retention_hours <= 8760),
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS track_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    channel TEXT NOT NULL,
    sender TEXT NOT NULL,
    uid TEXT NOT NULL,
    callsign TEXT NOT NULL,
    cot_type TEXT NOT NULL,
    lat REAL NOT NULL,
    lon REAL NOT NULL,
    hae REAL,
    recorded_at_ms INTEGER NOT NULL,
    stale_at_ms INTEGER
);
CREATE INDEX IF NOT EXISTS idx_track_history_recorded ON track_history(recorded_at_ms);
CREATE INDEX IF NOT EXISTS idx_track_history_channel_time ON track_history(channel, recorded_at_ms);
CREATE INDEX IF NOT EXISTS idx_track_history_uid_time ON track_history(uid, recorded_at_ms);
COMMIT;
";

fn error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg.into())
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Validate a retention window in hours (`1..=8760`).
pub fn validate_retention_hours(hours: u32) -> io::Result<u32> {
    if !(MIN_RETENTION_HOURS..=MAX_RETENTION_HOURS).contains(&hours) {
        return Err(invalid(format!(
            "retention hours must be between {MIN_RETENTION_HOURS} and {MAX_RETENTION_HOURS}"
        )));
    }
    Ok(hours)
}

/// Parse an RFC 3339 timestamp into UTC milliseconds since Unix epoch.
pub fn parse_rfc3339_ms(raw: &str) -> io::Result<i64> {
    let dt = OffsetDateTime::parse(raw.trim(), &Rfc3339)
        .map_err(|_| invalid("invalid RFC 3339 timestamp"))?;
    i64::try_from(dt.unix_timestamp_nanos() / 1_000_000)
        .map_err(|_| invalid("timestamp out of range"))
}

/// Sanitize a string for safe XML 1.0 text/attribute emission.
fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Strip illegal XML 1.0 control characters.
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

/// Export output format for `/map/api/history` and `rusty-tak history export`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Json,
    GeoJson,
    Kml,
}

impl ExportFormat {
    pub fn parse(raw: &str) -> io::Result<Self> {
        match raw {
            "json" => Ok(Self::Json),
            "geojson" => Ok(Self::GeoJson),
            "kml" => Ok(Self::Kml),
            _ => Err(invalid("format must be json, geojson, or kml")),
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Json => "application/json",
            Self::GeoJson => "application/geo+json",
            Self::Kml => "application/vnd.google-earth.kml+xml",
        }
    }

    pub fn filename(self) -> &'static str {
        match self {
            Self::Json => "rusty-tak-history.json",
            Self::GeoJson => "rusty-tak-history.geojson",
            Self::Kml => "rusty-tak-history.kml",
        }
    }
}

/// One persisted CoT position/track observation tagged with its authorized source channel.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub id: i64,
    pub channel: String,
    pub uid: String,
    pub callsign: String,
    pub cot_type: String,
    pub lat: f64,
    pub lon: f64,
    pub hae: Option<f64>,
    pub recorded_at_ms: i64,
    pub stale_at_ms: Option<i64>,
}

/// Summary metrics for Admin Console and operational inspection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub record_count: u64,
    pub track_count: u64,
    pub retention_hours: u32,
    pub max_rows: usize,
    pub oldest_at_ms: Option<i64>,
    pub newest_at_ms: Option<i64>,
}

/// Result of a retention prune operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PruneReport {
    pub pruned_count: u64,
    pub remaining_count: u64,
    pub retention_hours: u32,
}

/// Query filter for history reads and exports.
#[derive(Clone, Debug)]
pub struct Query {
    /// When `Some`, strictly restricts results to the listed channels.
    /// When `None`, returns across all channels (local CLI export only).
    pub channels: Option<Vec<String>>,
    pub uid: Option<String>,
    pub since_ms: Option<i64>,
    pub until_ms: Option<i64>,
    pub limit: usize,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            channels: None,
            uid: None,
            since_ms: None,
            until_ms: None,
            limit: DEFAULT_EXPORT_LIMIT,
        }
    }
}

/// Result of a history query including active retention policy.
#[derive(Clone, Debug)]
pub struct QueryResult {
    pub retention_hours: u32,
    pub records: Vec<Record>,
}

/// Parsed positional fields extracted from an incoming CoT XML `<event>`.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedCot {
    pub uid: String,
    pub callsign: String,
    pub cot_type: String,
    pub lat: f64,
    pub lon: f64,
    pub hae: Option<f64>,
    pub stale_at_ms: Option<i64>,
}

impl ParsedCot {
    /// Parse a positional CoT XML `<event>`, returning `None` for heartbeats (`t-x-c-t`),
    /// tasking/control frames (`t-*`), GeoChat (`b-t-f*`), or non-positional/malformed events.
    pub fn parse(event: &[u8]) -> Option<Self> {
        let xml = std::str::from_utf8(event).ok()?;
        let document = Document::parse(xml).ok()?;
        let root = document.root_element();
        if !root.has_tag_name("event") {
            return None;
        }
        let cot_type = root.attribute("type")?.trim();
        if cot_type.is_empty()
            || cot_type.len() > MAX_COT_TYPE_LEN
            || cot_type.chars().any(char::is_control)
        {
            return None;
        }
        // Skip heartbeats (t-x-c-t), tasking/delete/negotiation (t-*), and GeoChat (b-t-f*).
        let positional_type = cot_type.starts_with("a-")
            || (cot_type.starts_with("b-")
                && cot_type != "b-t-f"
                && !cot_type.starts_with("b-t-f-"));
        if !positional_type {
            return None;
        }
        let uid: String = root
            .attribute("uid")?
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        if uid.is_empty() || uid.len() > MAX_UID_LEN {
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
        let hae = point
            .attribute("hae")
            .and_then(|raw| raw.parse::<f64>().ok())
            .filter(|v| v.is_finite() && v.abs() < UNKNOWN_HAE_THRESHOLD);
        let stale_at_ms = root
            .attribute("stale")
            .and_then(|raw| parse_rfc3339_ms(raw).ok());
        let callsign: String = root
            .children()
            .find(|n| n.has_tag_name("detail"))
            .and_then(|detail| detail.children().find(|n| n.has_tag_name("contact")))
            .and_then(|contact| contact.attribute("callsign"))
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .unwrap_or(&uid)
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_CALLSIGN_LEN)
            .collect();
        let callsign = if callsign.is_empty() {
            uid.chars().take(MAX_CALLSIGN_LEN).collect()
        } else {
            callsign
        };
        Some(Self {
            uid,
            callsign,
            cot_type: cot_type.to_owned(),
            lat,
            lon,
            hae,
            stale_at_ms,
        })
    }
}

struct PruneTracker {
    writes: AtomicU64,
    last_prune_ms: AtomicI64,
    write_lock: Mutex<()>,
}

/// Durable SQLite WAL CoT track history store.
#[derive(Clone)]
pub struct Store {
    path: PathBuf,
    max_rows: usize,
    tracker: Arc<PruneTracker>,
}

impl Store {
    /// Open an existing history store or initialize a new one at `path`.
    ///
    /// - When `path` does not exist, initializes the schema in WAL mode with
    ///   `retention_hours.unwrap_or(DEFAULT_RETENTION_HOURS)`.
    /// - When `path` already exists, verifies SQLite integrity and schema version 1
    ///   (failing closed if corrupted or invalid). Preserves the persisted retention
    ///   policy when `retention_hours` is `None`, or updates it when `Some(hours)`.
    /// - Prunes expired records on startup against the effective retention window.
    pub fn open_or_init(path: &Path, retention_hours: Option<u32>) -> io::Result<Self> {
        let requested_hours = retention_hours.map(validate_retention_hours).transpose()?;
        let exists = match fs::symlink_metadata(path) {
            Ok(meta) => {
                if !meta.is_file() {
                    return Err(error("history store path must be a regular file"));
                }
                true
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(err),
        };

        let now = now_ms();
        if !exists {
            let db = Connection::open(path).map_err(error)?;
            db.busy_timeout(Duration::from_secs(5)).map_err(error)?;
            let _: String = db
                .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))
                .map_err(error)?;
            db.execute_batch(SCHEMA_SQL).map_err(error)?;
            let hours = requested_hours.unwrap_or(DEFAULT_RETENTION_HOURS);
            db.execute(
                "INSERT INTO history_meta (id, schema_version, retention_hours, updated_at_ms)
                 VALUES (1, 1, ?1, ?2)",
                params![hours, now],
            )
            .map_err(error)?;
            crate::audit::record("history_store", "initialized", None, None);
        } else {
            let db = open_db(path, false)?;
            verify_integrity_and_schema(&db)?;
            let mode: String = db
                .query_row("PRAGMA journal_mode", [], |r| r.get(0))
                .map_err(error)?;
            drop(db);
            if !mode.eq_ignore_ascii_case("wal")
                && let Ok(writer) = open_db(path, true)
            {
                let _ =
                    writer.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0));
            }
        }

        let store = Self {
            path: path.to_path_buf(),
            max_rows: MAX_HISTORY_ROWS,
            tracker: Arc::new(PruneTracker {
                writes: AtomicU64::new(0),
                last_prune_ms: AtomicI64::new(now),
                write_lock: Mutex::new(()),
            }),
        };

        // Apply optional retention update and enforce expiry on startup.
        let report = store.prune_at(requested_hours, now)?;
        if report.pruned_count > 0 {
            crate::audit::record_stderr_only("history_prune", "committed", None, None);
        }
        Ok(store)
    }

    /// Open an already-initialized history store without creating a new file.
    /// Fails closed if the store does not exist, fails integrity checks, or has an invalid schema.
    pub fn open_existing(path: &Path) -> io::Result<Self> {
        let db = open_db(path, false)?;
        verify_integrity_and_schema(&db)?;
        Ok(Self {
            path: path.to_path_buf(),
            max_rows: MAX_HISTORY_ROWS,
            tracker: Arc::new(PruneTracker {
                writes: AtomicU64::new(0),
                last_prune_ms: AtomicI64::new(now_ms()),
                write_lock: Mutex::new(()),
            }),
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Configure a custom maximum row cap (primarily for deterministic testing).
    pub fn with_max_rows(mut self, max_rows: usize) -> io::Result<Self> {
        if max_rows == 0 || max_rows > MAX_HISTORY_ROWS {
            return Err(invalid("max_rows must be between 1 and MAX_HISTORY_ROWS"));
        }
        self.max_rows = max_rows;
        Ok(self)
    }

    fn connect(&self, write: bool) -> io::Result<Connection> {
        let db = open_db(&self.path, write)?;
        verify_schema(&db)?;
        Ok(db)
    }

    /// Record an incoming CoT event from an mTLS peer leaf certificate.
    pub fn observe(&self, devices: &device::Store, leaf: &[u8], event: &[u8]) -> io::Result<usize> {
        self.observe_identity(devices, &device::identity(leaf), event)
    }

    /// Record an incoming CoT event attributed to a verified 64-hex device identity.
    ///
    /// Skips heartbeats and non-positional events cleanly, checks the sender's current
    /// `send` channel grants via `devices.publication_channels`, and inserts one row
    /// per authorized source channel.
    pub fn observe_identity(
        &self,
        devices: &device::Store,
        sender: &str,
        event: &[u8],
    ) -> io::Result<usize> {
        self.observe_identity_at(devices, sender, event, now_ms())
    }

    /// Record an incoming CoT event at an explicit UTC millisecond timestamp.
    pub fn observe_identity_at(
        &self,
        devices: &device::Store,
        sender: &str,
        event: &[u8],
        recorded_at_ms: i64,
    ) -> io::Result<usize> {
        let Some(parsed) = ParsedCot::parse(event) else {
            return Ok(0);
        };
        let channels = match devices.publication_channels(sender) {
            Ok(channels) => channels,
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => return Ok(0),
            Err(err) => return Err(err),
        };
        if channels.is_empty() {
            return Ok(0);
        }
        self.record_parsed(sender, &channels, &parsed, recorded_at_ms)
            .inspect_err(|_| {
                crate::audit::record("history_store", "unavailable", Some(sender), None);
            })
    }

    fn record_parsed(
        &self,
        sender: &str,
        channels: &BTreeSet<String>,
        parsed: &ParsedCot,
        recorded_at_ms: i64,
    ) -> io::Result<usize> {
        let _guard = self
            .tracker
            .write_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(error)?;
        let retention_hours = read_retention_hours(&tx)?;
        let mut inserted = 0usize;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO track_history
                     (channel, sender, uid, callsign, cot_type, lat, lon, hae, recorded_at_ms, stale_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                )
                .map_err(error)?;
            for ch in channels {
                stmt.execute(params![
                    ch,
                    sender,
                    parsed.uid,
                    parsed.callsign,
                    parsed.cot_type,
                    parsed.lat,
                    parsed.lon,
                    parsed.hae,
                    recorded_at_ms,
                    parsed.stale_at_ms,
                ])
                .map_err(error)?;
                inserted += 1;
            }
        }

        let writes = self
            .tracker
            .writes
            .fetch_add(inserted as u64, Ordering::Relaxed)
            .saturating_add(inserted as u64);
        let last_prune = self.tracker.last_prune_ms.load(Ordering::Relaxed);
        let now = now_ms();
        if writes.is_multiple_of(PRUNE_CADENCE_WRITES)
            || now.saturating_sub(last_prune) >= PRUNE_CADENCE_MS
        {
            let cutoff_ms = retention_cutoff_ms(now, retention_hours);
            tx.execute(
                "DELETE FROM track_history WHERE recorded_at_ms < ?1",
                [cutoff_ms],
            )
            .map_err(error)?;
            self.tracker.last_prune_ms.store(now, Ordering::Relaxed);
        }

        // Enforce strict row cap with oldest-first eviction inside the same transaction.
        let total: i64 = tx
            .query_row("SELECT COUNT(*) FROM track_history", [], |r| r.get(0))
            .map_err(error)?;
        let cap = self.max_rows as i64;
        if total > cap {
            let excess = total - cap;
            tx.execute(
                "DELETE FROM track_history WHERE id IN (
                    SELECT id FROM track_history ORDER BY recorded_at_ms ASC, id ASC LIMIT ?1
                 )",
                [excess],
            )
            .map_err(error)?;
        }

        tx.commit().map_err(error)?;
        Ok(inserted)
    }

    /// Return current status counts and retention metadata for Admin Console / diagnostics.
    pub fn status(&self) -> io::Result<Status> {
        let db = self.connect(false)?;
        let retention_hours = read_retention_hours(&db)?;
        let (record_count, oldest_at_ms, newest_at_ms): (i64, Option<i64>, Option<i64>) = db
            .query_row(
                "SELECT COUNT(*), MIN(recorded_at_ms), MAX(recorded_at_ms) FROM track_history",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(error)?;
        let track_count: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM (SELECT DISTINCT channel, uid FROM track_history)",
                [],
                |r| r.get(0),
            )
            .map_err(error)?;
        Ok(Status {
            record_count: u64::try_from(record_count).unwrap_or(0),
            track_count: u64::try_from(track_count).unwrap_or(0),
            retention_hours,
            max_rows: self.max_rows,
            oldest_at_ms,
            newest_at_ms,
        })
    }

    /// Update optional retention policy and delete all records older than the retention window.
    pub fn prune(&self, new_retention_hours: Option<u32>) -> io::Result<PruneReport> {
        self.prune_at(new_retention_hours, now_ms())
    }

    /// Deterministic prune at a specified reference timestamp (UTC ms).
    pub fn prune_at(
        &self,
        new_retention_hours: Option<u32>,
        now_ms: i64,
    ) -> io::Result<PruneReport> {
        let requested = new_retention_hours
            .map(validate_retention_hours)
            .transpose()?;
        let _guard = self
            .tracker
            .write_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(error)?;
        let retention_hours = match requested {
            Some(hours) => {
                tx.execute(
                    "UPDATE history_meta SET retention_hours = ?1, updated_at_ms = ?2 WHERE id = 1",
                    params![hours, now_ms],
                )
                .map_err(error)?;
                hours
            }
            None => read_retention_hours(&tx)?,
        };
        let cutoff_ms = retention_cutoff_ms(now_ms, retention_hours);
        let pruned = tx
            .execute(
                "DELETE FROM track_history WHERE recorded_at_ms < ?1",
                [cutoff_ms],
            )
            .map_err(error)?;
        let remaining: i64 = tx
            .query_row("SELECT COUNT(*) FROM track_history", [], |r| r.get(0))
            .map_err(error)?;
        tx.commit().map_err(error)?;
        self.tracker.last_prune_ms.store(now_ms, Ordering::Relaxed);
        Ok(PruneReport {
            pruned_count: pruned as u64,
            remaining_count: u64::try_from(remaining).unwrap_or(0),
            retention_hours,
        })
    }

    /// Query non-expired history records matching `query`, returning up to `query.limit`
    /// most recent observations ordered chronologically (`recorded_at_ms ASC, id ASC`).
    pub fn query(&self, query: &Query) -> io::Result<QueryResult> {
        self.query_at(query, now_ms())
    }

    /// Deterministic query at an explicit reference timestamp (UTC ms).
    pub fn query_at(&self, query: &Query, now_ms: i64) -> io::Result<QueryResult> {
        if query.limit == 0 || query.limit > MAX_EXPORT_LIMIT {
            return Err(invalid(format!(
                "limit must be between 1 and {MAX_EXPORT_LIMIT}"
            )));
        }
        if let (Some(since), Some(until)) = (query.since_ms, query.until_ms)
            && since > until
        {
            return Err(invalid("since must not be after until"));
        }

        // Always connect and validate schema first so corrupt stores fail closed
        // even when the caller has zero authorized channels.
        let db = self.connect(false)?;
        let retention_hours = read_retention_hours(&db)?;
        if let Some(channels) = &query.channels
            && channels.is_empty()
        {
            return Ok(QueryResult {
                retention_hours,
                records: Vec::new(),
            });
        }

        let cutoff_ms = retention_cutoff_ms(now_ms, retention_hours);
        let effective_since = query
            .since_ms
            .map_or(cutoff_ms, |since| since.max(cutoff_ms));

        let mut sql = String::from(
            "SELECT id, channel, uid, callsign, cot_type, lat, lon, hae, recorded_at_ms, stale_at_ms
             FROM (
               SELECT id, channel, uid, callsign, cot_type, lat, lon, hae, recorded_at_ms, stale_at_ms
               FROM track_history
               WHERE recorded_at_ms >= ?1",
        );
        let mut args: Vec<SqlValue> = vec![SqlValue::Integer(effective_since)];

        if let Some(until_ms) = query.until_ms {
            let idx = args.len() + 1;
            let _ = write!(sql, " AND recorded_at_ms <= ?{idx}");
            args.push(SqlValue::Integer(until_ms));
        }
        if let Some(uid) = &query.uid {
            let idx = args.len() + 1;
            let _ = write!(sql, " AND uid = ?{idx}");
            args.push(SqlValue::Text(uid.clone()));
        }
        if let Some(channels) = &query.channels {
            sql.push_str(" AND channel IN (");
            for (i, ch) in channels.iter().enumerate() {
                if i > 0 {
                    sql.push(',');
                }
                let idx = args.len() + 1;
                let _ = write!(sql, "?{idx}");
                args.push(SqlValue::Text(ch.clone()));
            }
            sql.push(')');
        }
        let limit_idx = args.len() + 1;
        let _ = write!(
            sql,
            " ORDER BY recorded_at_ms DESC, id DESC LIMIT ?{limit_idx}
             ) ORDER BY recorded_at_ms ASC, id ASC"
        );
        args.push(SqlValue::Integer(query.limit as i64));

        let mut stmt = db.prepare(&sql).map_err(error)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args.iter()), |r| {
                Ok(Record {
                    id: r.get(0)?,
                    channel: r.get(1)?,
                    uid: r.get(2)?,
                    callsign: r.get(3)?,
                    cot_type: r.get(4)?,
                    lat: r.get(5)?,
                    lon: r.get(6)?,
                    hae: r.get(7)?,
                    recorded_at_ms: r.get(8)?,
                    stale_at_ms: r.get(9)?,
                })
            })
            .map_err(error)?;
        let records = rows.collect::<rusqlite::Result<Vec<_>>>().map_err(error)?;
        Ok(QueryResult {
            retention_hours,
            records,
        })
    }
}

fn retention_cutoff_ms(now_ms: i64, retention_hours: u32) -> i64 {
    now_ms.saturating_sub(i64::from(retention_hours).saturating_mul(MS_PER_HOUR))
}

fn open_db(path: &Path, write: bool) -> io::Result<Connection> {
    let db = match Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE) {
        Ok(db) => db,
        Err(err) if !write => Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| error(err))?,
        Err(err) => return Err(error(err)),
    };
    db.busy_timeout(if write {
        Duration::from_secs(5)
    } else {
        Duration::from_secs(2)
    })
    .map_err(error)?;
    if !write {
        db.execute_batch("PRAGMA query_only = ON;").map_err(error)?;
    }
    Ok(db)
}

fn read_retention_hours(db: &Connection) -> io::Result<u32> {
    let (version, hours): (i64, i64) = db
        .query_row(
            "SELECT schema_version, retention_hours FROM history_meta WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| error("unsupported or corrupted history store"))?;
    if version != 1 {
        return Err(error("unsupported history store schema version"));
    }
    let hours = u32::try_from(hours).map_err(|_| error("corrupted history retention policy"))?;
    validate_retention_hours(hours)
}

fn verify_schema(db: &Connection) -> io::Result<()> {
    let _ = read_retention_hours(db)?;
    db.prepare(
        "SELECT id, channel, sender, uid, callsign, cot_type, lat, lon, hae, recorded_at_ms, stale_at_ms FROM track_history",
    )
    .map_err(error)?;
    Ok(())
}

fn verify_integrity_and_schema(db: &Connection) -> io::Result<()> {
    let check: String = db
        .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
        .map_err(error)?;
    if !check.eq_ignore_ascii_case("ok") {
        return Err(error("history store failed SQLite integrity check"));
    }
    verify_schema(db)
}

/// Render a JSON response body for `/map/api/history?format=json`.
pub fn render_json(result: &QueryResult) -> Value {
    let records: Vec<Value> = result
        .records
        .iter()
        .map(|r| {
            json!({
                "channel": r.channel,
                "uid": r.uid,
                "callsign": r.callsign,
                "cotType": r.cot_type,
                "lat": r.lat,
                "lon": r.lon,
                "hae": r.hae,
                "recordedAt": zulu(r.recorded_at_ms),
                "staleAt": r.stale_at_ms.map(zulu),
            })
        })
        .collect();
    json!({
        "configured": true,
        "retentionHours": result.retention_hours,
        "count": records.len(),
        "records": records,
    })
}

/// Group records chronologically by `(channel, uid)` so UIDs reused across isolated
/// channels never merge into a single polyline.
fn group_tracks(records: &[Record]) -> BTreeMap<(&str, &str), Vec<&Record>> {
    let mut grouped = BTreeMap::<(&str, &str), Vec<&Record>>::new();
    for record in records {
        grouped
            .entry((record.channel.as_str(), record.uid.as_str()))
            .or_default()
            .push(record);
    }
    grouped
}

fn geojson_coord(record: &Record) -> Value {
    match record.hae {
        Some(hae) => json!([record.lon, record.lat, hae]),
        None => json!([record.lon, record.lat]),
    }
}

/// Render valid RFC 7946 GeoJSON (`FeatureCollection` with track `LineString` + latest `Point` features).
pub fn render_geojson(records: &[Record]) -> Value {
    let grouped = group_tracks(records);
    let mut features = Vec::new();
    for ((channel, uid), points) in grouped {
        let Some(first) = points.first() else {
            continue;
        };
        let Some(last) = points.last() else {
            continue;
        };
        if points.len() >= 2 {
            let coordinates: Vec<Value> = points.iter().map(|r| geojson_coord(r)).collect();
            let timestamps: Vec<String> = points.iter().map(|r| zulu(r.recorded_at_ms)).collect();
            features.push(json!({
                "type": "Feature",
                "geometry": {
                    "type": "LineString",
                    "coordinates": coordinates,
                },
                "properties": {
                    "kind": "track",
                    "channel": channel,
                    "uid": uid,
                    "callsign": last.callsign,
                    "cotType": last.cot_type,
                    "pointCount": points.len(),
                    "firstRecordedAt": zulu(first.recorded_at_ms),
                    "lastRecordedAt": zulu(last.recorded_at_ms),
                    "timestamps": timestamps,
                }
            }));
        }
        features.push(json!({
            "type": "Feature",
            "geometry": {
                "type": "Point",
                "coordinates": geojson_coord(last),
            },
            "properties": {
                "kind": "latest",
                "channel": channel,
                "uid": uid,
                "callsign": last.callsign,
                "cotType": last.cot_type,
                "recordedAt": zulu(last.recorded_at_ms),
                "staleAt": last.stale_at_ms.map(zulu),
            }
        }));
    }
    json!({
        "type": "FeatureCollection",
        "features": features,
    })
}

fn kml_coord(record: &Record) -> String {
    match record.hae {
        Some(hae) => format!("{:.6},{:.6},{:.2}", record.lon, record.lat, hae),
        None => format!("{:.6},{:.6}", record.lon, record.lat),
    }
}

/// Render valid KML 2.2 XML with strict XML escaping of all dynamic text and attributes.
pub fn render_kml(records: &[Record]) -> String {
    let mut by_channel = BTreeMap::<&str, BTreeMap<&str, Vec<&Record>>>::new();
    for record in records {
        by_channel
            .entry(record.channel.as_str())
            .or_default()
            .entry(record.uid.as_str())
            .or_default()
            .push(record);
    }

    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <kml xmlns=\"http://www.opengis.net/kml/2.2\">\n\
           <Document>\n\
             <name>Rusty TAK Track History</name>\n",
    );

    for (channel, tracks) in by_channel {
        let ch_xml = escape_xml(channel);
        let _ = writeln!(out, "    <Folder>\n      <name>{ch_xml}</name>");
        for (uid, points) in tracks {
            let Some(first) = points.first() else {
                continue;
            };
            let Some(last) = points.last() else {
                continue;
            };
            let uid_xml = escape_xml(uid);
            let callsign_xml = escape_xml(&last.callsign);
            let cot_type_xml = escape_xml(&last.cot_type);
            let first_z = zulu(first.recorded_at_ms);
            let last_z = zulu(last.recorded_at_ms);

            if points.len() >= 2 {
                let coords: Vec<String> = points.iter().map(|r| kml_coord(r)).collect();
                let desc = escape_xml(&format!(
                    "Channel: {} | UID: {} | Type: {} | Points: {} | {} to {}",
                    channel,
                    uid,
                    last.cot_type,
                    points.len(),
                    first_z,
                    last_z
                ));
                let _ = writeln!(
                    out,
                    "      <Placemark>\n\
                       <name>{callsign_xml} Track</name>\n\
                       <description>{desc}</description>\n\
                       <ExtendedData>\n\
                         <Data name=\"uid\"><value>{uid_xml}</value></Data>\n\
                         <Data name=\"channel\"><value>{ch_xml}</value></Data>\n\
                         <Data name=\"cot_type\"><value>{cot_type_xml}</value></Data>\n\
                         <Data name=\"first_recorded_at\"><value>{first_z}</value></Data>\n\
                         <Data name=\"last_recorded_at\"><value>{last_z}</value></Data>\n\
                       </ExtendedData>\n\
                       <LineString>\n\
                         <tessellate>1</tessellate>\n\
                         <coordinates>{}</coordinates>\n\
                       </LineString>\n\
                     </Placemark>",
                    coords.join(" ")
                );
            }

            let latest_coord = kml_coord(last);
            let _ = writeln!(
                out,
                "      <Placemark>\n\
                   <name>{callsign_xml}</name>\n\
                   <TimeStamp><when>{last_z}</when></TimeStamp>\n\
                   <ExtendedData>\n\
                     <Data name=\"uid\"><value>{uid_xml}</value></Data>\n\
                     <Data name=\"channel\"><value>{ch_xml}</value></Data>\n\
                     <Data name=\"cot_type\"><value>{cot_type_xml}</value></Data>\n\
                   </ExtendedData>\n\
                   <Point>\n\
                     <coordinates>{latest_coord}</coordinates>\n\
                   </Point>\n\
                 </Placemark>"
            );
        }
        out.push_str("    </Folder>\n");
    }

    out.push_str("  </Document>\n</kml>\n");
    out
}

/// Render a `QueryResult` into wire bytes for the requested format.
pub fn render_export(result: &QueryResult, format: ExportFormat) -> Vec<u8> {
    match format {
        ExportFormat::Json => render_json(result).to_string().into_bytes(),
        ExportFormat::GeoJson => render_geojson(&result.records).to_string().into_bytes(),
        ExportFormat::Kml => render_kml(&result.records).into_bytes(),
    }
}

/// Local operator CLI for `rusty-tak history export|prune ...`.
pub fn command(args: &[String]) -> io::Result<()> {
    let usage = "Usage: rusty-tak history export --store PATH --format kml|geojson [--channel CH] [--uid UID] [--since RFC3339] [--until RFC3339] [--limit N] [--output FILE]; history prune --store PATH [--retention-hours N]";
    let Some((action, rest)) = args.split_first() else {
        return Err(invalid(usage));
    };
    let mut opts = BTreeMap::<String, String>::new();
    let mut i = 0;
    while i < rest.len() {
        let flag = &rest[i];
        if !flag.starts_with("--") || i + 1 >= rest.len() {
            return Err(invalid(usage));
        }
        let value = &rest[i + 1];
        if opts.insert(flag.clone(), value.clone()).is_some() {
            return Err(invalid(format!("duplicate option {flag}")));
        }
        i += 2;
    }
    let store_path = opts.get("--store").ok_or_else(|| invalid(usage))?;

    match action.as_str() {
        "export" => {
            for key in opts.keys() {
                if !matches!(
                    key.as_str(),
                    "--store"
                        | "--format"
                        | "--channel"
                        | "--uid"
                        | "--since"
                        | "--until"
                        | "--limit"
                        | "--output"
                ) {
                    return Err(invalid(format!("unknown option {key}\n{usage}")));
                }
            }
            let format = ExportFormat::parse(opts.get("--format").ok_or_else(|| invalid(usage))?)?;
            let channels = match opts.get("--channel") {
                Some(ch) => {
                    channel::validate_name(ch)?;
                    Some(vec![ch.clone()])
                }
                None => None,
            };
            let uid = match opts.get("--uid") {
                Some(u)
                    if !u.is_empty()
                        && u.len() <= MAX_UID_LEN
                        && !u.chars().any(char::is_control) =>
                {
                    Some(u.clone())
                }
                Some(_) => return Err(invalid("invalid --uid")),
                None => None,
            };
            let since_ms = opts
                .get("--since")
                .map(|raw| parse_rfc3339_ms(raw))
                .transpose()?;
            let until_ms = opts
                .get("--until")
                .map(|raw| parse_rfc3339_ms(raw))
                .transpose()?;
            let limit = match opts.get("--limit") {
                Some(raw) => raw
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| (1..=MAX_EXPORT_LIMIT).contains(&n))
                    .ok_or_else(|| {
                        invalid(format!(
                            "--limit must be an integer between 1 and {MAX_EXPORT_LIMIT}"
                        ))
                    })?,
                None => DEFAULT_EXPORT_LIMIT,
            };

            let store = Store::open_existing(Path::new(store_path))?;
            let result = store.query(&Query {
                channels,
                uid,
                since_ms,
                until_ms,
                limit,
            })?;
            let bytes = render_export(&result, format);
            if let Some(output_path) = opts.get("--output") {
                fs::write(output_path, &bytes)?;
            } else {
                let mut stdout = io::stdout().lock();
                stdout.write_all(&bytes)?;
                if !bytes.ends_with(b"\n") {
                    stdout.write_all(b"\n")?;
                }
                stdout.flush()?;
            }
            crate::audit::record("history_export", "allowed", None, None);
            Ok(())
        }
        "prune" => {
            for key in opts.keys() {
                if !matches!(key.as_str(), "--store" | "--retention-hours") {
                    return Err(invalid(format!("unknown option {key}\n{usage}")));
                }
            }
            let retention_hours = opts
                .get("--retention-hours")
                .map(|raw| {
                    raw.parse::<u32>()
                        .map_err(|_| {
                            invalid(format!(
                                "--retention-hours must be an integer between {MIN_RETENTION_HOURS} and {MAX_RETENTION_HOURS}"
                            ))
                        })
                        .and_then(validate_retention_hours)
                })
                .transpose()?;
            let store = Store::open_existing(Path::new(store_path))?;
            let report = store.prune(retention_hours)?;
            crate::audit::record("history_prune", "committed", None, None);
            println!(
                "pruned={} remaining={} retention_hours={}",
                report.pruned_count, report.remaining_count, report.retention_hours
            );
            Ok(())
        }
        _ => Err(invalid(usage)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsed_cot_skips_heartbeats_chat_and_non_positional_events() {
        let heartbeat = br#"<event version="2.0" uid="hb-1" type="t-x-c-t" time="2026-12-19T00:00:00Z" start="2026-12-19T00:00:00Z" stale="2026-12-19T00:01:00Z" how="m-g"><point lat="35.0" lon="-110.0" hae="0" ce="10" le="10"/></event>"#;
        assert!(ParsedCot::parse(heartbeat).is_none());

        let chat = br#"<event version="2.0" uid="chat-1" type="b-t-f" time="2026-12-19T00:00:00Z" start="2026-12-19T00:00:00Z" stale="2026-12-19T00:01:00Z" how="h-g-i-g-o"><point lat="0" lon="0" hae="9999999.0" ce="9999999.0" le="9999999.0"/></event>"#;
        assert!(ParsedCot::parse(chat).is_none());

        let no_point = br#"<event version="2.0" uid="u1" type="a-f-G" time="2026-12-19T00:00:00Z" start="2026-12-19T00:00:00Z" stale="2026-12-19T00:01:00Z" how="m-g"/>"#;
        assert!(ParsedCot::parse(no_point).is_none());

        let out_of_range = br#"<event version="2.0" uid="u1" type="a-f-G" time="2026-12-19T00:00:00Z" start="2026-12-19T00:00:00Z" stale="2026-12-19T00:01:00Z" how="m-g"><point lat="91.0" lon="-110.0" hae="100" ce="10" le="10"/></event>"#;
        assert!(ParsedCot::parse(out_of_range).is_none());

        let valid = br#"<event version="2.0" uid="u-1" type="a-f-G-U-C" time="2026-12-19T00:00:00Z" start="2026-12-19T00:00:00Z" stale="2026-12-19T00:05:00Z" how="m-g"><point lat="35.123" lon="-109.456" hae="1250.5" ce="10" le="10"/><detail><contact callsign="ALPHA &lt;1&gt;"/></detail></event>"#;
        let parsed = ParsedCot::parse(valid).unwrap();
        assert_eq!(parsed.uid, "u-1");
        assert_eq!(parsed.callsign, "ALPHA <1>");
        assert_eq!(parsed.cot_type, "a-f-G-U-C");
        assert_eq!(parsed.lat, 35.123);
        assert_eq!(parsed.lon, -109.456);
        assert_eq!(parsed.hae, Some(1250.5));
        assert!(parsed.stale_at_ms.is_some());

        let unknown_hae = br#"<event version="2.0" uid="u-2" type="a-f-G" time="2026-12-19T00:00:00Z" start="2026-12-19T00:00:00Z" stale="2026-12-19T00:05:00Z" how="m-g"><point lat="35.0" lon="-110.0" hae="9999999.0" ce="10" le="10"/></event>"#;
        let parsed = ParsedCot::parse(unknown_hae).unwrap();
        assert_eq!(parsed.hae, None);
        assert_eq!(parsed.callsign, "u-2");
    }

    #[test]
    fn kml_escapes_special_xml_characters_and_parses_cleanly() {
        let records = vec![
            Record {
                id: 1,
                channel: "ops".into(),
                uid: "uid-<1>&\"'".into(),
                callsign: "ALPHA <1> & \"BRAVO\" 'C'".into(),
                cot_type: "a-f-G".into(),
                lat: 35.001,
                lon: -109.991,
                hae: Some(1200.5),
                recorded_at_ms: 1_766_120_000_000,
                stale_at_ms: None,
            },
            Record {
                id: 2,
                channel: "ops".into(),
                uid: "uid-<1>&\"'".into(),
                callsign: "ALPHA <1> & \"BRAVO\" 'C'".into(),
                cot_type: "a-f-G".into(),
                lat: 35.005,
                lon: -109.985,
                hae: None,
                recorded_at_ms: 1_766_120_060_000,
                stale_at_ms: None,
            },
        ];
        let kml = render_kml(&records);
        let doc = Document::parse(&kml).expect("valid KML XML");
        assert_eq!(doc.root_element().tag_name().name(), "kml");
        assert!(doc.descendants().any(|n| n.has_tag_name("LineString")));
        assert!(doc.descendants().any(|n| n.has_tag_name("Point")));
        let name = doc
            .descendants()
            .find(|n| n.has_tag_name("Placemark"))
            .unwrap()
            .children()
            .find(|n| n.has_tag_name("name"))
            .unwrap()
            .text()
            .unwrap();
        assert_eq!(name, "ALPHA <1> & \"BRAVO\" 'C' Track");
    }

    #[test]
    fn geojson_produces_valid_feature_collection_with_lon_lat_order() {
        let records = vec![
            Record {
                id: 1,
                channel: "ops".into(),
                uid: "u1".into(),
                callsign: "ALPHA".into(),
                cot_type: "a-f-G".into(),
                lat: 35.0,
                lon: -110.0,
                hae: Some(500.0),
                recorded_at_ms: 1_766_120_000_000,
                stale_at_ms: None,
            },
            Record {
                id: 2,
                channel: "ops".into(),
                uid: "u1".into(),
                callsign: "ALPHA".into(),
                cot_type: "a-f-G".into(),
                lat: 35.1,
                lon: -109.9,
                hae: None,
                recorded_at_ms: 1_766_120_060_000,
                stale_at_ms: None,
            },
            Record {
                id: 3,
                channel: "recon".into(),
                uid: "u1".into(),
                callsign: "ALPHA-RECON".into(),
                cot_type: "a-f-G".into(),
                lat: 36.0,
                lon: -111.0,
                hae: None,
                recorded_at_ms: 1_766_120_070_000,
                stale_at_ms: None,
            },
        ];
        let gj = render_geojson(&records);
        assert_eq!(gj["type"], "FeatureCollection");
        let features = gj["features"].as_array().unwrap();
        // ops:u1 -> LineString + Point; recon:u1 (1 point) -> Point only
        assert_eq!(features.len(), 3);
        assert_eq!(features[0]["geometry"]["type"], "LineString");
        assert_eq!(
            features[0]["geometry"]["coordinates"],
            json!([[-110.0, 35.0, 500.0], [-109.9, 35.1]])
        );
        assert_eq!(features[1]["geometry"]["type"], "Point");
        assert_eq!(
            features[1]["geometry"]["coordinates"],
            json!([-109.9, 35.1])
        );
        assert_eq!(features[2]["geometry"]["type"], "Point");
        assert_eq!(features[2]["properties"]["channel"], "recon");
    }

    #[test]
    fn row_cap_evicts_oldest_first() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_or_init(&dir.path().join("history.sqlite"), Some(24))
            .unwrap()
            .with_max_rows(3)
            .unwrap();
        let channels = BTreeSet::from([String::from("ops")]);
        let base = now_ms() - 10_000;
        for i in 0..5 {
            let parsed = ParsedCot {
                uid: format!("u-{i}"),
                callsign: format!("CALL-{i}"),
                cot_type: "a-f-G".into(),
                lat: 35.0 + i as f64 * 0.01,
                lon: -110.0,
                hae: None,
                stale_at_ms: None,
            };
            store
                .record_parsed("sender", &channels, &parsed, base + i * 1_000)
                .unwrap();
        }
        let status = store.status().unwrap();
        assert_eq!(status.record_count, 3);
        let result = store.query(&Query::default()).unwrap();
        let uids: Vec<&str> = result.records.iter().map(|r| r.uid.as_str()).collect();
        assert_eq!(uids, vec!["u-2", "u-3", "u-4"]);
    }
}
