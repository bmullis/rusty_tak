//! Opt-in SQLite WAL persistent active emergency alert store.
//!
//! Detects CoT emergency activation (`<detail><emergency ...>` without
//! `cancel="true"` / `cancel="1"`) and cancellation (`cancel="true"` / `cancel="1"`)
//! across mTLS streams (XML and decoded TAK Protocol v1) and loopback UDP ingest.
//! Persists active emergencies per `(uid, channel)` for each channel where the
//! sender holds a current `send` (`IN`) grant, enforcing bounded capacity,
//! bounded raw XML size (64 KiB), configurable max age, strict channel-scoped
//! cancellation, and fail-closed startup/runtime error handling.
use crate::{device, history::parse_rfc3339_ms};
use roxmltree::{Document, ParsingOptions};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params, types::Value as SqlValue};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Default maximum lifetime for persisted active emergencies (24 hours).
pub const DEFAULT_MAX_AGE_SECS: u64 = 86_400;
/// Minimum allowed `--emergency-max-age-secs` (1 minute).
pub const MIN_MAX_AGE_SECS: u64 = 60;
/// Maximum allowed `--emergency-max-age-secs` (7 days).
pub const MAX_MAX_AGE_SECS: u64 = 604_800;
/// Maximum number of active `(uid, channel)` emergency rows persisted at once.
pub const MAX_ACTIVE_EMERGENCIES: usize = 256;
/// Maximum stored raw CoT XML frame length in bytes (64 KiB).
pub const MAX_RAW_COT_BYTES: usize = 64 * 1024;

const MAX_UID_LEN: usize = 256;
const MAX_COT_TYPE_LEN: usize = 128;
const MAX_CALLSIGN_LEN: usize = 96;
const MAX_EMERGENCY_TYPE_LEN: usize = 96;

const SCHEMA_SQL: &str = "
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS emergency_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    max_age_secs INTEGER NOT NULL CHECK (max_age_secs >= 60 AND max_age_secs <= 604800),
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS active_emergencies (
    uid TEXT NOT NULL,
    channel TEXT NOT NULL,
    sender TEXT NOT NULL,
    callsign TEXT NOT NULL,
    emergency_type TEXT NOT NULL,
    cot_type TEXT NOT NULL,
    lat REAL NOT NULL,
    lon REAL NOT NULL,
    activated_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    raw_cot BLOB NOT NULL,
    PRIMARY KEY (uid, channel),
    CHECK (expires_at_ms > activated_at_ms),
    CHECK (length(raw_cot) <= 65536)
);
CREATE INDEX IF NOT EXISTS idx_active_emergencies_expires
    ON active_emergencies(expires_at_ms);
CREATE INDEX IF NOT EXISTS idx_active_emergencies_channel
    ON active_emergencies(channel, expires_at_ms);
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

/// Validate `--emergency-max-age-secs` (`60..=604800`).
pub fn validate_max_age_secs(secs: u64) -> io::Result<u64> {
    if !(MIN_MAX_AGE_SECS..=MAX_MAX_AGE_SECS).contains(&secs) {
        return Err(invalid(format!(
            "emergency max age must be between {MIN_MAX_AGE_SECS} and {MAX_MAX_AGE_SECS} seconds"
        )));
    }
    Ok(secs)
}

fn clean_text(raw: &str, max_chars: usize) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{FFFE}' | '\u{FFFF}'))
        .take(max_chars)
        .collect()
}

/// Routing metadata rechecked by the session writer right before writing a replayed emergency.
#[derive(Clone, Debug)]
pub(crate) struct Delivery {
    pub uid: String,
    pub channels: Vec<String>,
}

/// One persisted active emergency alert bound to a specific channel.
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveEmergency {
    pub uid: String,
    pub channel: String,
    pub callsign: String,
    pub emergency_type: String,
    pub cot_type: String,
    pub lat: f64,
    pub lon: f64,
    pub activated_at_ms: i64,
    pub expires_at_ms: i64,
    pub raw_cot: Vec<u8>,
}

impl ActiveEmergency {
    /// Render sanitized JSON fields for `/map/api/tracks` and `/map/api/emergencies`.
    pub fn json(&self) -> Value {
        json!({
            "uid": self.uid,
            "channel": self.channel,
            "callsign": self.callsign,
            "emergencyType": self.emergency_type,
            "cotType": self.cot_type,
            "latitude": self.lat,
            "longitude": self.lon,
            "activatedAt": self.activated_at_ms as f64 / 1e3,
            "expiresAt": self.expires_at_ms as f64 / 1e3,
        })
    }
}

/// Classification of an incoming CoT XML `<event>` with a `<detail><emergency ...>` element.
#[derive(Clone, Debug, PartialEq)]
pub enum ParsedEmergency {
    Activate {
        uid: String,
        callsign: String,
        emergency_type: String,
        cot_type: String,
        lat: f64,
        lon: f64,
        stale_at_ms: Option<i64>,
        raw_cot: Vec<u8>,
    },
    Cancel {
        uid: String,
    },
}

/// Result of observing an incoming CoT event against the emergency store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObserveOutcome {
    Ignored,
    Activated(usize),
    Cancelled(usize),
    CancelDenied,
    CapacityExceeded,
}

/// Parse an incoming CoT XML frame for emergency activation or cancellation.
///
/// Returns `None` for non-emergency CoT events, malformed XML, DTDs, missing
/// required attributes, or activation frames larger than `MAX_RAW_COT_BYTES`.
pub fn parse_cot(event: &[u8]) -> Option<ParsedEmergency> {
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
    let detail = root.children().find(|n| n.has_tag_name("detail"))?;
    let emergency = detail.children().find(|n| n.has_tag_name("emergency"))?;

    let uid: String = root
        .attribute("uid")?
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{FFFE}' | '\u{FFFF}'))
        .collect();
    if uid.is_empty() || uid.len() > MAX_UID_LEN {
        return None;
    }

    let cancelled = emergency
        .attribute("cancel")
        .map(str::trim)
        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");
    if cancelled {
        return Some(ParsedEmergency::Cancel { uid });
    }

    if event.len() > MAX_RAW_COT_BYTES {
        return None;
    }

    let cot_type = root.attribute("type")?.trim();
    if cot_type.is_empty()
        || cot_type.len() > MAX_COT_TYPE_LEN
        || cot_type.chars().any(char::is_control)
    {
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

    let stale_at_ms = root
        .attribute("stale")
        .and_then(|raw| parse_rfc3339_ms(raw).ok());

    let emergency_type = emergency
        .attribute("type")
        .map(|raw| clean_text(raw, MAX_EMERGENCY_TYPE_LEN))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Emergency".to_owned());

    let callsign = detail
        .children()
        .find(|n| n.has_tag_name("contact"))
        .and_then(|contact| contact.attribute("callsign"))
        .map(|raw| clean_text(raw, MAX_CALLSIGN_LEN))
        .filter(|s| !s.is_empty())
        .or_else(|| {
            emergency
                .text()
                .map(|raw| clean_text(raw, MAX_CALLSIGN_LEN))
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| uid.chars().take(MAX_CALLSIGN_LEN).collect());

    Some(ParsedEmergency::Activate {
        uid,
        callsign,
        emergency_type,
        cot_type: cot_type.to_owned(),
        lat,
        lon,
        stale_at_ms,
        raw_cot: event.to_vec(),
    })
}

/// Durable SQLite WAL store for active emergency alerts.
#[derive(Clone)]
pub struct Store {
    path: PathBuf,
    max_active: usize,
    write_lock: Arc<Mutex<()>>,
}

impl Store {
    /// Open an existing emergency store or initialize a new one at `path`.
    ///
    /// - Initializes WAL mode and schema version 1 when `path` does not exist,
    ///   using `max_age_secs.unwrap_or(DEFAULT_MAX_AGE_SECS)`.
    /// - Fails closed on startup if an existing file is not a regular file, fails
    ///   SQLite integrity checks, or has an invalid schema/metadata row.
    /// - Preserves persisted `max_age_secs` across restarts when `max_age_secs` is
    ///   `None`, or updates it when `Some(secs)` is explicitly provided.
    /// - Prunes already-expired rows on startup.
    pub fn open_or_init(path: &Path, max_age_secs: Option<u64>) -> io::Result<Self> {
        let requested_max_age = max_age_secs.map(validate_max_age_secs).transpose()?;
        let exists = match fs::symlink_metadata(path) {
            Ok(meta) => {
                if !meta.is_file() {
                    return Err(error("emergency store path must be a regular file"));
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
            let max_age = requested_max_age.unwrap_or(DEFAULT_MAX_AGE_SECS);
            db.execute(
                "INSERT INTO emergency_meta (id, schema_version, max_age_secs, updated_at_ms)
                 VALUES (1, 1, ?1, ?2)",
                params![max_age as i64, now],
            )
            .map_err(error)?;
            crate::audit::record("emergency_store", "initialized", None, None);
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
            max_active: MAX_ACTIVE_EMERGENCIES,
            write_lock: Arc::new(Mutex::new(())),
        };
        store.startup_maintain(requested_max_age, now)?;
        Ok(store)
    }

    /// Open an already-initialized emergency store without creating a new file.
    pub fn open_existing(path: &Path) -> io::Result<Self> {
        let db = open_db(path, false)?;
        verify_integrity_and_schema(&db)?;
        Ok(Self {
            path: path.to_path_buf(),
            max_active: MAX_ACTIVE_EMERGENCIES,
            write_lock: Arc::new(Mutex::new(())),
        })
    }

    /// Override the maximum active row cap (primarily for deterministic testing).
    pub fn with_max_active(mut self, max_active: usize) -> io::Result<Self> {
        if max_active == 0 || max_active > MAX_ACTIVE_EMERGENCIES {
            return Err(invalid(
                "max_active must be between 1 and MAX_ACTIVE_EMERGENCIES",
            ));
        }
        self.max_active = max_active;
        Ok(self)
    }

    fn connect(&self, write: bool) -> io::Result<Connection> {
        let db = open_db(&self.path, write)?;
        verify_schema(&db)?;
        Ok(db)
    }

    fn startup_maintain(&self, requested_max_age: Option<u64>, now: i64) -> io::Result<()> {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(error)?;
        if let Some(secs) = requested_max_age {
            tx.execute(
                "UPDATE emergency_meta SET max_age_secs = ?1, updated_at_ms = ?2 WHERE id = 1",
                params![secs as i64, now],
            )
            .map_err(error)?;
        }
        tx.execute(
            "DELETE FROM active_emergencies WHERE expires_at_ms <= ?1",
            [now],
        )
        .map_err(error)?;
        tx.commit().map_err(error)?;
        Ok(())
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Read the persisted `max_age_secs` configuration from `emergency_meta`.
    pub fn max_age_secs(&self) -> io::Result<u64> {
        let db = self.connect(false)?;
        read_max_age_secs(&db)
    }

    /// Summary of active non-expired emergencies and retention policy for Admin Health.
    pub(crate) fn status(&self) -> io::Result<(u64, u64)> {
        let db = self.connect(false)?;
        let max_age_secs = read_max_age_secs(&db)?;
        let active: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM active_emergencies WHERE expires_at_ms > ?1",
                [now_ms()],
                |r| r.get(0),
            )
            .map_err(error)?;
        Ok((u64::try_from(active).unwrap_or(0), max_age_secs))
    }

    /// Inspect an incoming CoT event attributed to `sender` (64-hex SHA-256 identity)
    /// and persist activations or apply channel-scoped cancellations.
    pub fn observe_identity(
        &self,
        devices: &device::Store,
        sender: &str,
        channel_scope: Option<&str>,
        event: &[u8],
        session: Option<&str>,
    ) -> io::Result<ObserveOutcome> {
        self.observe_identity_at(devices, sender, channel_scope, event, session, now_ms())
    }

    /// Deterministic-clock version of `observe_identity` for tests.
    pub fn observe_identity_at(
        &self,
        devices: &device::Store,
        sender: &str,
        channel_scope: Option<&str>,
        event: &[u8],
        session: Option<&str>,
        now: i64,
    ) -> io::Result<ObserveOutcome> {
        let Some(parsed) = parse_cot(event) else {
            return Ok(ObserveOutcome::Ignored);
        };
        let send_channels = match devices.publication_channels(sender) {
            Ok(channels) => channels
                .into_iter()
                .filter(|ch| channel_scope.is_none_or(|scope| scope == ch))
                .collect::<BTreeSet<_>>(),
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => BTreeSet::new(),
            Err(err) => return Err(err),
        };

        match parsed {
            ParsedEmergency::Activate {
                uid,
                callsign,
                emergency_type,
                cot_type,
                lat,
                lon,
                stale_at_ms,
                raw_cot,
            } => {
                if send_channels.is_empty() {
                    return Ok(ObserveOutcome::Ignored);
                }
                let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                let mut db = self.connect(true)?;
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(error)?;
                let max_age_secs = read_max_age_secs(&tx)?;
                let max_expires = now.saturating_add((max_age_secs as i64).saturating_mul(1_000));
                let expires_at_ms = match stale_at_ms {
                    Some(stale) if stale > now => stale.min(max_expires),
                    Some(_) => {
                        tx.commit().map_err(error)?;
                        return Ok(ObserveOutcome::Ignored);
                    }
                    None => max_expires,
                };
                tx.execute(
                    "DELETE FROM active_emergencies WHERE expires_at_ms <= ?1",
                    [now],
                )
                .map_err(error)?;
                let mut active_count: usize = tx
                    .query_row(
                        "SELECT COUNT(*) FROM active_emergencies WHERE expires_at_ms > ?1",
                        [now],
                        |r| r.get::<_, i64>(0),
                    )
                    .map_err(error)
                    .map(|c| usize::try_from(c).unwrap_or(usize::MAX))?;

                let mut stored = 0usize;
                let mut capacity_exceeded = false;
                for channel in &send_channels {
                    let exists: bool = tx
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM active_emergencies WHERE uid = ?1 AND channel = ?2)",
                            params![&uid, channel],
                            |r| r.get(0),
                        )
                        .map_err(error)?;
                    if !exists && active_count >= self.max_active {
                        capacity_exceeded = true;
                        continue;
                    }
                    tx.execute(
                        "INSERT INTO active_emergencies (
                            uid, channel, sender, callsign, emergency_type, cot_type,
                            lat, lon, activated_at_ms, expires_at_ms, raw_cot
                        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                        ON CONFLICT(uid, channel) DO UPDATE SET
                            sender = excluded.sender,
                            callsign = excluded.callsign,
                            emergency_type = excluded.emergency_type,
                            cot_type = excluded.cot_type,
                            lat = excluded.lat,
                            lon = excluded.lon,
                            activated_at_ms = excluded.activated_at_ms,
                            expires_at_ms = excluded.expires_at_ms,
                            raw_cot = excluded.raw_cot",
                        params![
                            &uid,
                            channel,
                            sender,
                            &callsign,
                            &emergency_type,
                            &cot_type,
                            lat,
                            lon,
                            now,
                            expires_at_ms,
                            &raw_cot,
                        ],
                    )
                    .map_err(error)?;
                    if !exists {
                        active_count += 1;
                    }
                    stored += 1;
                }
                tx.commit().map_err(error)?;
                if stored > 0 {
                    crate::audit::record("emergency", "activated", Some(sender), session);
                }
                if capacity_exceeded {
                    crate::audit::record("emergency", "capacity_exceeded", Some(sender), session);
                }
                if stored > 0 {
                    return Ok(ObserveOutcome::Activated(stored));
                }
                if capacity_exceeded {
                    return Ok(ObserveOutcome::CapacityExceeded);
                }
                Ok(ObserveOutcome::Ignored)
            }
            ParsedEmergency::Cancel { uid } => {
                let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                let mut db = self.connect(true)?;
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(error)?;
                tx.execute(
                    "DELETE FROM active_emergencies WHERE expires_at_ms <= ?1",
                    [now],
                )
                .map_err(error)?;

                let mut deleted = 0usize;
                if !send_channels.is_empty() {
                    let placeholders = vec!["?"; send_channels.len()].join(",");
                    let sql = format!(
                        "DELETE FROM active_emergencies WHERE uid = ?1 AND channel IN ({placeholders})"
                    );
                    let mut values = Vec::with_capacity(send_channels.len() + 1);
                    values.push(SqlValue::Text(uid.clone()));
                    for ch in &send_channels {
                        values.push(SqlValue::Text(ch.clone()));
                    }
                    deleted = tx
                        .execute(&sql, rusqlite::params_from_iter(values))
                        .map_err(error)?;
                }

                let exists_elsewhere: bool = if deleted == 0 {
                    tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM active_emergencies WHERE uid = ?1 AND expires_at_ms > ?2)",
                        params![&uid, now],
                        |r| r.get(0),
                    )
                    .map_err(error)?
                } else {
                    false
                };
                tx.commit().map_err(error)?;

                if deleted > 0 {
                    crate::audit::record("emergency", "cancelled", Some(sender), session);
                    Ok(ObserveOutcome::Cancelled(deleted))
                } else if exists_elsewhere {
                    crate::audit::record("emergency", "cancel_denied", Some(sender), session);
                    Ok(ObserveOutcome::CancelDenied)
                } else {
                    Ok(ObserveOutcome::Ignored)
                }
            }
        }
    }

    /// List active non-expired emergencies restricted strictly to `channels`.
    ///
    /// Always opens and validates the SQLite store first so missing or corrupted
    /// stores fail closed even when `channels` is empty.
    pub fn list_active_for_channels(
        &self,
        channels: &[String],
    ) -> io::Result<(u64, Vec<ActiveEmergency>)> {
        self.list_active_for_channels_at(channels, now_ms())
    }

    /// Deterministic-clock variant of `list_active_for_channels`.
    pub fn list_active_for_channels_at(
        &self,
        channels: &[String],
        now: i64,
    ) -> io::Result<(u64, Vec<ActiveEmergency>)> {
        let db = self.connect(false)?;
        let max_age_secs = read_max_age_secs(&db)?;
        if channels.is_empty() {
            return Ok((max_age_secs, Vec::new()));
        }
        let placeholders = vec!["?"; channels.len()].join(",");
        let sql = format!(
            "SELECT uid, channel, callsign, emergency_type, cot_type, lat, lon,
                    activated_at_ms, expires_at_ms, raw_cot
             FROM active_emergencies
             WHERE expires_at_ms > ?1 AND channel IN ({placeholders})
             ORDER BY activated_at_ms DESC, channel ASC, uid ASC"
        );
        let mut values = Vec::with_capacity(channels.len() + 1);
        values.push(SqlValue::Integer(now));
        for ch in channels {
            values.push(SqlValue::Text(ch.clone()));
        }
        let mut stmt = db.prepare(&sql).map_err(error)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(values), |r| {
                Ok(ActiveEmergency {
                    uid: r.get(0)?,
                    channel: r.get(1)?,
                    callsign: r.get(2)?,
                    emergency_type: r.get(3)?,
                    cot_type: r.get(4)?,
                    lat: r.get(5)?,
                    lon: r.get(6)?,
                    activated_at_ms: r.get(7)?,
                    expires_at_ms: r.get(8)?,
                    raw_cot: r.get(9)?,
                })
            })
            .map_err(error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(error)?;
        Ok((max_age_secs, rows))
    }

    /// Snapshot active emergencies for a connecting/reconnecting mTLS session,
    /// filtered strictly by the recipient's current `receive` (`OUT`) grants.
    pub(crate) fn join_events(
        &self,
        devices: &device::Store,
        federation: Option<&crate::federation::Peer>,
        recipient: &str,
    ) -> io::Result<Vec<(Delivery, Vec<u8>)>> {
        let viewer_grants = devices.viewer_grants(recipient)?;
        let mut receive_channels: Vec<String> = viewer_grants
            .grants
            .into_iter()
            .filter_map(|(ch, (_, receive))| {
                let allowed_by_fed = federation
                    .filter(|p| p.identity == recipient)
                    .is_none_or(|p| p.channel == ch);
                (receive && allowed_by_fed).then_some(ch)
            })
            .collect();
        receive_channels.sort();
        let (_, rows) = self.list_active_for_channels(&receive_channels)?;

        // Group identical (uid, raw_cot) frames fanned out across multiple authorized
        // channels so a multi-channel recipient receives one replay frame per unique
        // emergency while still verifying per-channel grants right before writing.
        let mut grouped: BTreeMap<(String, Vec<u8>), (i64, Vec<String>)> = BTreeMap::new();
        for row in rows {
            let entry = grouped
                .entry((row.uid, row.raw_cot))
                .or_insert_with(|| (row.activated_at_ms, Vec::new()));
            if row.activated_at_ms < entry.0 {
                entry.0 = row.activated_at_ms;
            }
            entry.1.push(row.channel);
        }
        let mut ordered: Vec<(i64, Delivery, Vec<u8>)> = grouped
            .into_iter()
            .map(|((uid, raw_cot), (activated_at_ms, channels))| {
                (activated_at_ms, Delivery { uid, channels }, raw_cot)
            })
            .collect();
        ordered.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.uid.cmp(&b.1.uid)));
        Ok(ordered
            .into_iter()
            .map(|(_, delivery, raw_cot)| (delivery, raw_cot))
            .collect())
    }

    /// Recheck whether a specific `(uid, channel)` emergency is still active and non-expired.
    pub(crate) fn is_active(&self, uid: &str, channel: &str) -> io::Result<bool> {
        let db = self.connect(false)?;
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM active_emergencies WHERE uid = ?1 AND channel = ?2 AND expires_at_ms > ?3)",
            params![uid, channel, now_ms()],
            |r| r.get(0),
        )
        .map_err(error)
    }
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

fn read_max_age_secs(db: &Connection) -> io::Result<u64> {
    let (version, max_age): (i64, i64) = db
        .query_row(
            "SELECT schema_version, max_age_secs FROM emergency_meta WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| error("unsupported or corrupted emergency store"))?;
    if version != 1 {
        return Err(error("unsupported emergency store schema version"));
    }
    let max_age = u64::try_from(max_age).map_err(|_| error("corrupted emergency max_age_secs"))?;
    validate_max_age_secs(max_age)
}

fn verify_schema(db: &Connection) -> io::Result<()> {
    let _ = read_max_age_secs(db)?;
    db.prepare(
        "SELECT uid, channel, sender, callsign, emergency_type, cot_type, lat, lon,
                activated_at_ms, expires_at_ms, raw_cot
         FROM active_emergencies",
    )
    .map_err(error)?;
    Ok(())
}

fn verify_integrity_and_schema(db: &Connection) -> io::Result<()> {
    let check: String = db
        .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
        .map_err(error)?;
    if !check.eq_ignore_ascii_case("ok") {
        return Err(error("emergency store failed SQLite integrity check"));
    }
    verify_schema(db)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_activation_and_cancellation_variants() {
        let activate = concat!(
            r#"<event version="2.0" uid="SOS-ALPHA-1" type="b-a-o-tbl" how="m-g" "#,
            r#"time="2026-12-19T12:00:00.000Z" start="2026-12-19T12:00:00.000Z" "#,
            r#"stale="2026-12-19T12:15:00.000Z">"#,
            r#"<point lat="35.01" lon="-109.98" hae="0" ce="10" le="10"/>"#,
            r#"<detail><contact callsign="ALPHA-1"/><emergency type="911 Alert">ALPHA-1</emergency></detail>"#,
            r#"</event>"#
        );
        match parse_cot(activate.as_bytes()).unwrap() {
            ParsedEmergency::Activate {
                uid,
                callsign,
                emergency_type,
                cot_type,
                lat,
                lon,
                stale_at_ms,
                raw_cot,
            } => {
                assert_eq!(uid, "SOS-ALPHA-1");
                assert_eq!(callsign, "ALPHA-1");
                assert_eq!(emergency_type, "911 Alert");
                assert_eq!(cot_type, "b-a-o-tbl");
                assert!((lat - 35.01).abs() < 1e-6);
                assert!((lon - (-109.98)).abs() < 1e-6);
                assert!(stale_at_ms.is_some());
                assert_eq!(raw_cot, activate.as_bytes());
            }
            other => panic!("expected Activate, got {other:?}"),
        }

        // Callsign fallback to <emergency> text when <contact> is omitted.
        let no_contact = concat!(
            r#"<event version="2.0" uid="SOS-2" type="b-a-o-can" how="m-g" "#,
            r#"time="2026-12-19T12:00:00.000Z" start="2026-12-19T12:00:00.000Z" "#,
            r#"stale="2026-12-19T12:15:00.000Z">"#,
            r#"<point lat="35.0" lon="-110.0" hae="0" ce="10" le="10"/>"#,
            r#"<detail><emergency type="Troops In Contact" cancel="false">BRAVO-2</emergency></detail>"#,
            r#"</event>"#
        );
        match parse_cot(no_contact.as_bytes()).unwrap() {
            ParsedEmergency::Activate {
                callsign,
                emergency_type,
                ..
            } => {
                assert_eq!(callsign, "BRAVO-2");
                assert_eq!(emergency_type, "Troops In Contact");
            }
            other => panic!("expected Activate, got {other:?}"),
        }

        // Case-insensitive cancel="true" and cancel="1".
        for cancel_attr in [r#"cancel="true""#, r#"cancel="TRUE""#, r#"cancel="1""#] {
            let xml = format!(
                r#"<event version="2.0" uid="SOS-ALPHA-1" type="b-a-o-tbl"><point lat="0" lon="0" hae="0" ce="0" le="0"/><detail><emergency {cancel_attr}/></detail></event>"#
            );
            assert_eq!(
                parse_cot(xml.as_bytes()),
                Some(ParsedEmergency::Cancel {
                    uid: "SOS-ALPHA-1".into()
                }),
                "{cancel_attr}"
            );
        }

        // Ordinary CoT without <emergency> returns None.
        let normal = r#"<event version="2.0" uid="U1" type="a-f-G" how="m-g" time="2026-12-19T12:00:00Z" start="2026-12-19T12:00:00Z" stale="2026-12-19T12:05:00Z"><point lat="35.0" lon="-110.0" hae="0" ce="10" le="10"/><detail><contact callsign="U1"/></detail></event>"#;
        assert_eq!(parse_cot(normal.as_bytes()), None);

        // Oversized (> 64 KiB) activation is rejected.
        let prefix = concat!(
            r#"<event version="2.0" uid="BIG" type="b-a-o-tbl" how="m-g">"#,
            r#"<point lat="35.0" lon="-110.0" hae="0" ce="10" le="10"/>"#,
            r#"<detail><emergency type="911 Alert">BIG</emergency><pad>"#
        );
        let suffix = "</pad></detail></event>";
        let mut oversized = prefix.as_bytes().to_vec();
        oversized.resize(MAX_RAW_COT_BYTES + 1 - suffix.len(), b'x');
        oversized.extend_from_slice(suffix.as_bytes());
        assert_eq!(parse_cot(&oversized), None);
    }

    #[test]
    fn validate_max_age_enforces_bounds() {
        assert!(validate_max_age_secs(59).is_err());
        assert_eq!(validate_max_age_secs(60).unwrap(), 60);
        assert_eq!(validate_max_age_secs(86_400).unwrap(), 86_400);
        assert_eq!(validate_max_age_secs(604_800).unwrap(), 604_800);
        assert!(validate_max_age_secs(604_801).is_err());
    }

    #[test]
    fn persists_max_age_and_rejects_corrupt_store_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("emergencies.sqlite");
        let store = Store::open_or_init(&path, Some(300)).unwrap();
        assert_eq!(store.max_age_secs().unwrap(), 300);

        // Reopen without explicit flag preserves persisted max_age_secs.
        let reopened = Store::open_or_init(&path, None).unwrap();
        assert_eq!(reopened.max_age_secs().unwrap(), 300);

        // Explicit flag updates persisted max_age_secs.
        let updated = Store::open_or_init(&path, Some(600)).unwrap();
        assert_eq!(updated.max_age_secs().unwrap(), 600);

        // Corrupt file fails closed on startup.
        let bad = dir.path().join("corrupt.sqlite");
        fs::write(&bad, b"not a sqlite database").unwrap();
        assert!(Store::open_or_init(&bad, None).is_err());
    }
}
