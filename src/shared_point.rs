//! Durable named points and map objects shared by a browser coordinator on exactly one channel.
//!
//! A point is *active* from creation until the earlier of its stated expiry and
//! its creator's withdrawal. Only active points are delivered, replayed to a
//! joining or reconnecting session, or listed in the browser map. Every
//! delivery, replay and listing checks the recipient's current receive grant on
//! the point's channel. Withdrawal and expiry are durable: the stored row keeps
//! its original expiry and withdrawal time, so a restart neither extends nor
//! restores a point.
use crate::{
    device,
    relay::Hub,
    shared_geometry::{Geometry, UID_PREFIX},
};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use time::{OffsetDateTime, macros::format_description};

/// Shortest and longest expiry a coordinator may state, measured from creation.
pub const MIN_LIFETIME: Duration = Duration::from_secs(60);
pub const MAX_LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Active points per server; creation beyond this is refused.
const MAX_ACTIVE: i64 = 256;
const MAP_OBJECTS: &str = "CREATE TABLE IF NOT EXISTS map_objects(
    uid TEXT PRIMARY KEY, name TEXT NOT NULL, latitude REAL NOT NULL, longitude REAL NOT NULL,
    channel TEXT NOT NULL, creator TEXT NOT NULL, created_ms INTEGER NOT NULL,
    expires_ms INTEGER NOT NULL, withdrawn_ms INTEGER, geometry TEXT NOT NULL,
    CHECK(expires_ms > created_ms));
    CREATE INDEX IF NOT EXISTS map_objects_expiry ON map_objects(expires_ms);";
const ITEM_COLUMNS: &str =
    "uid,name,latitude,longitude,channel,creator,created_ms,expires_ms,withdrawn_ms";
/// Ended points whose removal is repeated to a session that joins later.
const REMOVAL_REPLAY: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_NAME_CHARS: usize = 64;
const RED_SPOT: i32 = -65_536;
const SPOT_COLORS: [i32; 5] = [RED_SPOT, -16_776_961, -16_711_936, -256, -1];
/// CoT type for an ATAK/WinTAK spot map marker.
pub const POINT_TYPE: &str = "b-m-p-s-m";

fn audit_kind(object: bool) -> &'static str {
    if object {
        "shared_map_object"
    } else {
        "shared_point"
    }
}

fn error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// ATAK rejects CoT times without a trailing `Z`; use millisecond Zulu time.
pub fn zulu(ms: i64) -> String {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
        .format(format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
        ))
        .unwrap_or_default()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Routing facts the session writer rechecks just before writing.
#[derive(Clone, Debug)]
pub(crate) struct Delivery {
    pub uid: String,
    pub channel: String,
    /// A removal is always allowed through; a point only while active.
    pub removal: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    pub uid: String,
    pub name: String,
    pub color: i32,
    pub latitude: f64,
    pub longitude: f64,
    pub channel: String,
    pub creator: String,
    pub created_ms: i64,
    pub expires_ms: i64,
    pub withdrawn_ms: Option<i64>,
    geometry: Option<Geometry>,
}

impl Point {
    pub fn active(&self, now: i64) -> bool {
        self.withdrawn_ms.is_none() && self.expires_ms > now
    }

    /// When the point stopped being active, if it has.
    fn ended_ms(&self) -> i64 {
        self.withdrawn_ms
            .unwrap_or(self.expires_ms)
            .min(self.expires_ms)
    }

    pub fn event(&self, now: i64) -> Vec<u8> {
        let stale = zulu(self.expires_ms);
        let mut event = format!(
            concat!(
                r#"<event version="2.0" uid="{uid}" type="{kind}" time="{time}" start="{start}" stale="{stale}" how="h-g-i-g-o">"#,
                r#"<point lat="{lat:.6}" lon="{lon:.6}" hae="9999999.0" ce="9999999.0" le="9999999.0"/>"#,
                r#"<detail><contact callsign="{name}"/>"#,
                r#"<remarks>Shared on {channel} until {stale}</remarks>"#,
            ),
            uid = escape(&self.uid),
            kind = self.cot_type(),
            stale = stale,
            time = zulu(now.min(self.expires_ms - 1).max(self.created_ms)),
            start = zulu(self.created_ms),
            lat = self.latitude,
            lon = self.longitude,
            name = escape(&self.name),
            channel = escape(&self.channel),
        );
        if let Some(geometry) = &self.geometry {
            geometry.append_cot_detail(&mut event, &self.uid);
        } else {
            use std::fmt::Write;
            // Preserve the original non-archived Spot Map marker.
            write!(event, concat!(
                r#"<usericon iconsetpath="COT_MAPPING_SPOTMAP/b-m-p-s-m/{0}"/><color argb="{0}"/>"#,
                r#"<precisionlocation altsrc="???"/>"#,
            ), self.color).expect("writing to String");
        }
        event.push_str("</detail></event>");
        event.into_bytes()
    }

    fn audit_kind(&self) -> &'static str {
        audit_kind(self.geometry.is_some())
    }

    fn cot_type(&self) -> &'static str {
        self.geometry
            .as_ref()
            .map_or(POINT_TYPE, Geometry::cot_type)
    }

    /// TAK delete request for this point, honored by ATAK and WinTAK.
    pub fn removal(&self, now: i64) -> Vec<u8> {
        format!(
            concat!(
                r#"<event version="2.0" uid="{uid}-delete" type="t-x-d-d" time="{time}" start="{time}" stale="{stale}" how="h-g-i-g-o">"#,
                r#"<point lat="0" lon="0" hae="9999999.0" ce="9999999.0" le="9999999.0"/>"#,
                r#"<detail><link uid="{uid}" relation="none" type="{kind}"/><__forcedelete/></detail></event>"#
            ),
            uid = escape(&self.uid),
            kind = self.cot_type(),
            time = zulu(now),
            stale = zulu(now + 20_000),
        )
        .into_bytes()
    }

    fn delivery(&self, removal: bool) -> Delivery {
        Delivery {
            uid: self.uid.clone(),
            channel: self.channel.clone(),
            removal,
        }
    }

    fn json(&self, viewer: &str, can_withdraw: bool) -> Value {
        let mut value = json!({
            "uid": self.uid,
            "name": self.name,
            "latitude": self.latitude,
            "longitude": self.longitude,
            "channel": self.channel,
            "createdAt": self.created_ms as f64 / 1e3,
            "expiresAt": self.expires_ms as f64 / 1e3,
            "mine": self.creator == viewer,
            "canWithdraw": can_withdraw,
        });
        if let Some(geometry) = &self.geometry {
            value["geometry"] = geometry.json();
        } else {
            value["color"] = json!(self.color);
        }
        value
    }
}

/// Refusals that the browser map reports as HTTP statuses.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Invalid(&'static str),
    Forbidden(&'static str),
    NotFound,
    Conflict(&'static str),
    Unavailable,
}

impl Refusal {
    pub fn status(&self) -> u16 {
        match self {
            Self::Invalid(_) => 400,
            Self::Forbidden(_) => 403,
            Self::NotFound => 404,
            Self::Conflict(_) => 409,
            Self::Unavailable => 503,
        }
    }
    pub fn message(&self) -> &'static str {
        match self {
            Self::Invalid(m) | Self::Forbidden(m) | Self::Conflict(m) => m,
            Self::NotFound => "No such shared point.",
            Self::Unavailable => "Shared points are temporarily unavailable.",
        }
    }
}

impl From<io::Error> for Refusal {
    fn from(_: io::Error) -> Self {
        Self::Unavailable
    }
}

pub struct Points {
    path: PathBuf,
    devices: device::Store,
    hub: OnceLock<Hub>,
}

impl Points {
    /// Explicit initialization; server startup never creates an empty store.
    pub fn init(path: &Path) -> io::Result<()> {
        let db = Connection::open(path).map_err(error)?;
        db.execute_batch(
            "BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS point_schema(version INTEGER PRIMARY KEY CHECK(version=1));
             INSERT OR IGNORE INTO point_schema VALUES(1);
             CREATE TABLE IF NOT EXISTS points(uid TEXT PRIMARY KEY, name TEXT NOT NULL,
                 latitude REAL NOT NULL, longitude REAL NOT NULL, channel TEXT NOT NULL,
                 creator TEXT NOT NULL, created_ms INTEGER NOT NULL, expires_ms INTEGER NOT NULL,
                 withdrawn_ms INTEGER, color INTEGER NOT NULL DEFAULT -65536, CHECK(expires_ms > created_ms));
             CREATE INDEX IF NOT EXISTS points_expiry ON points(expires_ms);
             COMMIT;",
        )
        .map_err(error)?;
        crate::audit::record("point_store", "initialized", None, None);
        Ok(())
    }

    pub fn open(path: &Path, devices: device::Store) -> io::Result<Self> {
        let points = Self {
            path: path.canonicalize()?,
            devices,
            hub: OnceLock::new(),
        };
        let db = points.connect(false)?;
        let version: i64 = db
            .query_row("SELECT version FROM point_schema", [], |r| r.get(0))
            .map_err(|_| error("unsupported point store; run point init"))?;
        if version != 1 {
            return Err(error("unsupported point store version"));
        }
        let has_color = |db: &Connection| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('points') WHERE name='color')",
                [],
                |row| row.get::<_, bool>(0),
            )
        };
        let has_objects: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='map_objects')",
            [],
            |row| row.get(0),
        ).map_err(error)?;
        if !has_color(&db).map_err(error)? || !has_objects {
            let mut writer = points.connect(true)?;
            let tx = writer
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(error)?;
            if !has_color(&tx).map_err(error)? {
                tx.execute(
                    "ALTER TABLE points ADD COLUMN color INTEGER NOT NULL DEFAULT -65536",
                    [],
                )
                .map_err(error)?;
            }
            // Keep object rows out of the point table. Older point-only
            // binaries and the point CLI still see exactly the installed points.
            tx.execute_batch(MAP_OBJECTS).map_err(error)?;
            tx.commit().map_err(error)?;
        }
        db.prepare(&format!("SELECT {ITEM_COLUMNS},color FROM points"))
            .map_err(error)?;
        db.prepare(&format!("SELECT {ITEM_COLUMNS},geometry FROM map_objects"))
            .map_err(error)?;
        Ok(points)
    }

    fn connect(&self, write: bool) -> io::Result<Connection> {
        let flags = if write {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let db = Connection::open_with_flags(&self.path, flags).map_err(error)?;
        db.busy_timeout(Duration::from_secs(5)).map_err(error)?;
        Ok(db)
    }

    fn select(&self, filter: &str, args: impl rusqlite::Params) -> io::Result<Vec<Point>> {
        let db = self.connect(false)?;
        let mut query = db
            .prepare(&format!(
                "SELECT {ITEM_COLUMNS},color,NULL AS geometry FROM points WHERE {filter}
                 UNION ALL
                 SELECT {ITEM_COLUMNS},{RED_SPOT} AS color,geometry FROM map_objects WHERE {filter}
                 ORDER BY created_ms, uid"
            ))
            .map_err(error)?;
        query
            .query_map(args, |r| {
                Ok(Point {
                    uid: r.get(0)?,
                    name: r.get(1)?,
                    latitude: r.get(2)?,
                    longitude: r.get(3)?,
                    channel: r.get(4)?,
                    creator: r.get(5)?,
                    created_ms: r.get(6)?,
                    expires_ms: r.get(7)?,
                    withdrawn_ms: r.get(8)?,
                    color: r.get(9)?,
                    geometry: r
                        .get::<_, Option<String>>(10)?
                        .map(|value| {
                            let value = serde_json::from_str(&value).map_err(error)?;
                            Geometry::parse(&value).map_err(|err| error(err.message()))
                        })
                        .transpose()
                        .map_err(|err| {
                            rusqlite::Error::FromSqlConversionFailure(
                                10,
                                rusqlite::types::Type::Text,
                                Box::new(err),
                            )
                        })?,
                })
            })
            .map_err(error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(error)
    }

    pub fn get(&self, uid: &str) -> io::Result<Option<Point>> {
        Ok(self.select("uid = ?1", [uid])?.into_iter().next())
    }

    pub(crate) fn is_active(&self, uid: &str) -> io::Result<bool> {
        let table = if uid.starts_with(UID_PREFIX) {
            "map_objects"
        } else {
            "points"
        };
        self.connect(false)?.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE uid=?1 AND withdrawn_ms IS NULL AND expires_ms>?2)"),
            params![uid, now_ms()],
            |row| row.get(0),
        ).map_err(error)
    }

    pub fn active(&self, now: i64) -> io::Result<Vec<Point>> {
        self.select("withdrawn_ms IS NULL AND expires_ms > ?1", [now])
    }

    /// Connect the live relay and announce expiries as they happen.
    pub(crate) fn attach(self: &Arc<Self>, hub: Hub) {
        if self.hub.set(hub).is_err() {
            return;
        }
        let started = now_ms();
        let weak = Arc::downgrade(self);
        thread::spawn(move || {
            let mut since = started;
            while let Some(points) = weak.upgrade() {
                let now = now_ms();
                if let Ok(ended) = points.select(
                    "withdrawn_ms IS NULL AND expires_ms > ?1 AND expires_ms <= ?2",
                    params![since, now],
                ) {
                    // The window advances monotonically, so each expiry is
                    // announced once by this process. Expiries while the
                    // server was down are repeated to sessions as they join.
                    for point in ended {
                        crate::audit::record(point.audit_kind(), "expired", None, None);
                        points.broadcast(&point, true, point.removal(now));
                    }
                    since = now;
                }
                drop(points);
                thread::sleep(Duration::from_millis(250));
            }
        });
    }

    fn broadcast(&self, point: &Point, removal: bool, event: Vec<u8>) {
        if let Some(hub) = self.hub.get() {
            hub.publish(&self.devices, point.delivery(removal), Arc::new(event));
        }
    }

    /// Events for a session that has just joined: each active point on a
    /// channel it can currently receive, then removals of points that ended
    /// recently on those channels so a returning client drops its copy.
    pub(crate) fn join_events(&self, recipient: &str) -> Vec<(Delivery, Vec<u8>)> {
        let now = now_ms();
        let Ok(points) = self.select(
            "expires_ms > ?1 AND COALESCE(withdrawn_ms, expires_ms) > ?1",
            [now - REMOVAL_REPLAY.as_millis() as i64],
        ) else {
            return Vec::new();
        };
        let (active, ended): (Vec<_>, Vec<_>) = self
            .receivable(recipient, points)
            .partition(|p| p.active(now));
        active
            .iter()
            .map(|p| (p.delivery(false), p.event(now)))
            .chain(
                ended
                    .iter()
                    .filter(|p| now - p.ended_ms() < REMOVAL_REPLAY.as_millis() as i64)
                    .map(|p| (p.delivery(true), p.removal(now))),
            )
            .collect()
    }

    /// Retry recently ended objects once after native map restoration has had
    /// time to load its local archive. Spot Map replay stays on the join path.
    pub(crate) fn retry_object_removals(&self, recipient: &str) -> Vec<(Delivery, Vec<u8>)> {
        let now = now_ms();
        let Ok(ended) = self.select(
            "uid LIKE ?2 AND COALESCE(withdrawn_ms, expires_ms) > ?1
             AND COALESCE(withdrawn_ms, expires_ms) <= ?3",
            params![
                now - REMOVAL_REPLAY.as_millis() as i64,
                format!("{UID_PREFIX}%"),
                now
            ],
        ) else {
            return Vec::new();
        };
        self.receivable(recipient, ended)
            .map(|point| (point.delivery(true), point.removal(now)))
            .collect()
    }

    fn receivable<'a>(
        &'a self,
        recipient: &'a str,
        points: Vec<Point>,
    ) -> impl Iterator<Item = Point> + 'a {
        let mut grants = std::collections::HashMap::new();
        points.into_iter().filter(move |point| {
            *grants.entry(point.channel.clone()).or_insert_with(|| {
                self.devices
                    .channel_grant(recipient, &point.channel)
                    .map(|(_, receive)| receive)
                    .unwrap_or(false)
            })
        })
    }

    /// Active points this viewer can currently receive, plus the viewer's own
    /// active points, and the channels the viewer may share to.
    pub fn view(&self, viewer: &str) -> Result<Value, Refusal> {
        let now = now_ms();
        let mut grants = std::collections::HashMap::new();
        let mut points = Vec::new();
        let mut objects = Vec::new();
        for point in self.active(now)? {
            let (send, receive) = match grants.get(&point.channel) {
                Some(grant) => *grant,
                None => {
                    let grant = self.devices.channel_grant(viewer, &point.channel)?;
                    grants.insert(point.channel.clone(), grant);
                    grant
                }
            };
            let mine = point.creator == viewer;
            if receive || mine {
                let list = if point.geometry.is_some() {
                    &mut objects
                } else {
                    &mut points
                };
                list.push(point.json(viewer, mine && send));
            }
        }
        Ok(json!({
            "points": points,
            "objects": objects,
            "shareChannels": self.devices.send_channels(viewer)?,
            "minLifetime": MIN_LIFETIME.as_secs(),
            "maxLifetime": MAX_LIFETIME.as_secs(),
        }))
    }

    /// Validate and store one point, then deliver it to current receivers.
    pub fn create(&self, creator: &str, request: &Value) -> Result<Point, Refusal> {
        self.create_item(creator, request, false)
    }

    pub(crate) fn create_object(&self, creator: &str, request: &Value) -> Result<Point, Refusal> {
        self.create_item(creator, request, true)
    }

    fn create_item(&self, creator: &str, request: &Value, object: bool) -> Result<Point, Refusal> {
        let fields = request
            .as_object()
            .ok_or(Refusal::Invalid("Send a JSON object."))?;
        if fields.keys().any(|k| match k.as_str() {
            "name" | "channel" | "expiresAt" => false,
            "kind" | "vertices" => !object,
            "latitude" | "longitude" | "color" => object,
            _ => true,
        }) {
            return Err(Refusal::Invalid("Unexpected field."));
        }
        let name = fields
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty() && n.chars().count() <= MAX_NAME_CHARS)
            .filter(|n| !n.chars().any(char::is_control))
            .filter(|n| !object || !n.contains(['\u{fffe}', '\u{ffff}']))
            .ok_or(Refusal::Invalid(if object {
                "Name the map item in 1 to 64 characters."
            } else {
                "Name the point in 1 to 64 characters."
            }))?;
        let color = match fields.get("color") {
            None => RED_SPOT,
            Some(value) => value
                .as_i64()
                .and_then(|color| i32::try_from(color).ok())
                .filter(|color| SPOT_COLORS.contains(color))
                .ok_or(Refusal::Invalid("Choose a Spot Map color."))?,
        };
        let geometry = object.then(|| Geometry::parse(request)).transpose()?;
        let (latitude, longitude) = if let Some(geometry) = &geometry {
            geometry.anchor()
        } else {
            let coordinate = |key: &str, limit: f64| {
                request
                    .get(key)
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && v.abs() <= limit)
                    .ok_or(Refusal::Invalid("Give a valid latitude and longitude."))
            };
            (
                coordinate("latitude", 90.0)?,
                coordinate("longitude", 180.0)?,
            )
        };
        // Exactly one channel: a single string, never a list or "all".
        let channel = request
            .get("channel")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty() && c.len() <= 64)
            .ok_or(Refusal::Invalid("Choose exactly one channel."))?;
        let now = now_ms();
        let expires_ms = request
            .get("expiresAt")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
            .map(|seconds| (seconds * 1e3).round() as i64)
            .filter(|ms| {
                *ms >= now + MIN_LIFETIME.as_millis() as i64 - 5_000
                    && *ms <= now + MAX_LIFETIME.as_millis() as i64
            })
            .ok_or(Refusal::Invalid(
                "Choose an expiry between one minute and seven days from now.",
            ))?;
        if !self.devices.channel_grant(creator, channel)?.0 {
            crate::audit::record(audit_kind(object), "create_denied", Some(creator), None);
            return Err(Refusal::Forbidden(
                "You do not have send access to that channel.",
            ));
        }
        let mut random = [0u8; 16];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut random)
            .map_err(|_| Refusal::Unavailable)?;
        let point = Point {
            uid: format!(
                "{}{}",
                if object { UID_PREFIX } else { "rt-point-" },
                random
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            ),
            name: name.into(),
            color,
            latitude,
            longitude,
            channel: channel.into(),
            creator: creator.into(),
            created_ms: now,
            expires_ms,
            withdrawn_ms: None,
            geometry,
        };
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(error)?;
        let (table, extra, value) = match &point.geometry {
            Some(geometry) => (
                "map_objects",
                "geometry",
                rusqlite::types::Value::Text(geometry.json().to_string()),
            ),
            None => (
                "points",
                "color",
                rusqlite::types::Value::Integer(i64::from(color)),
            ),
        };
        let active: i64 = tx
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM {table} WHERE withdrawn_ms IS NULL AND expires_ms > ?1"
                ),
                [now],
                |r| r.get(0),
            )
            .map_err(error)?;
        if active >= MAX_ACTIVE {
            return Err(Refusal::Conflict(if object {
                "Too many active shared map items."
            } else {
                "Too many active shared points."
            }));
        }
        tx.execute(
            &format!("INSERT INTO {table}({ITEM_COLUMNS},{extra}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,NULL,?9)"),
            params![point.uid, point.name, latitude, longitude, point.channel, creator, now, expires_ms, value],
        )
        .map_err(error)?;
        tx.commit().map_err(error)?;
        crate::audit::record(audit_kind(object), "created", Some(creator), None);
        self.broadcast(&point, false, point.event(now));
        Ok(point)
    }

    /// Only the creator, while still holding send access to the point's
    /// channel, can withdraw an active point.
    pub fn withdraw(&self, uid: &str, requester: &str) -> Result<Point, Refusal> {
        self.withdraw_item(uid, requester, false)
    }

    pub(crate) fn withdraw_object(&self, uid: &str, requester: &str) -> Result<Point, Refusal> {
        self.withdraw_item(uid, requester, true)
    }

    fn withdraw_item(&self, uid: &str, requester: &str, object: bool) -> Result<Point, Refusal> {
        let now = now_ms();
        let point = self
            .get(uid)?
            .filter(|point| point.geometry.is_some() == object)
            .ok_or(Refusal::NotFound)?;
        let (send, receive) = self.devices.channel_grant(requester, &point.channel)?;
        if point.creator != requester {
            crate::audit::record(audit_kind(object), "withdraw_denied", Some(requester), None);
            // Do not confirm a point exists to someone outside its channel.
            return Err(if send || receive {
                Refusal::Forbidden(if object {
                    "Only the map item's creator can withdraw it."
                } else {
                    "Only the point's creator can withdraw it."
                })
            } else {
                Refusal::NotFound
            });
        }
        if !point.active(now) {
            return Err(Refusal::Conflict(if object {
                "The map item is no longer active."
            } else {
                "The point is no longer active."
            }));
        }
        if !send {
            crate::audit::record(audit_kind(object), "withdraw_denied", Some(requester), None);
            return Err(Refusal::Forbidden(if object {
                "You no longer have send access to the map item's channel."
            } else {
                "You no longer have send access to the point's channel."
            }));
        }
        let table = if object { "map_objects" } else { "points" };
        let changed = self
            .connect(true)?
            .execute(
                &format!("UPDATE {table} SET withdrawn_ms=?2 WHERE uid=?1 AND withdrawn_ms IS NULL AND expires_ms > ?2"),
                params![uid, now],
            )
            .map_err(error)?;
        if changed == 0 {
            return Err(Refusal::Conflict(if object {
                "The map item is no longer active."
            } else {
                "The point is no longer active."
            }));
        }
        crate::audit::record(audit_kind(object), "withdrawn", Some(requester), None);
        let point = Point {
            withdrawn_ms: Some(now),
            ..point
        };
        self.broadcast(&point, true, point.removal(now));
        Ok(point)
    }
}

/// `point init --store PATH`, and a read-only `point list --store PATH`.
pub fn command(args: &[String]) -> io::Result<()> {
    let usage = "Usage: rusty-tak point init|list --store PATH";
    match args {
        [action, flag, path] if action == "init" && flag == "--store" => {
            Points::init(Path::new(path))
        }
        [action, flag, path] if action == "list" && flag == "--store" => {
            let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(error)?;
            let mut query = db
                .prepare(
                    "SELECT uid,channel,expires_ms,withdrawn_ms FROM points ORDER BY created_ms",
                )
                .map_err(error)?;
            let now = now_ms();
            let rows = query
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                    ))
                })
                .map_err(error)?;
            for row in rows {
                let (uid, channel, expires, withdrawn) = row.map_err(error)?;
                let state = match withdrawn {
                    Some(_) => "withdrawn",
                    None if expires <= now => "expired",
                    None => "active",
                };
                println!("{uid} {channel} expires={} {state}", zulu(expires));
            }
            Ok(())
        }
        _ => Err(error(usage)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point() -> Point {
        Point {
            uid: "rt-point-1".into(),
            name: "Rally <A> & \"B\"".into(),
            color: RED_SPOT,
            latitude: 34.9895,
            longitude: -109.985,
            channel: "team".into(),
            creator: "c".into(),
            created_ms: 1_800_000_000_000,
            expires_ms: 1_800_000_600_000,
            withdrawn_ms: None,
            geometry: None,
        }
    }

    #[test]
    fn point_event_uses_zulu_expiry_and_escapes_name() {
        let xml = String::from_utf8(point().event(1_800_000_001_234)).unwrap();
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let event = doc.root_element();
        assert_eq!(event.attribute("type"), Some("b-m-p-s-m"));
        assert_eq!(event.attribute("time"), Some("2027-01-15T08:00:01.234Z"));
        assert_eq!(event.attribute("stale"), Some("2027-01-15T08:10:00.000Z"));
        let contact = event
            .descendants()
            .find(|n| n.has_tag_name("contact"))
            .unwrap();
        assert_eq!(contact.attribute("callsign"), Some("Rally <A> & \"B\""));
        assert!(!xml.contains("<archive"));
    }

    #[test]
    fn removal_links_point_uid() {
        let xml = String::from_utf8(point().removal(1_800_000_100_000)).unwrap();
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let link = doc.descendants().find(|n| n.has_tag_name("link")).unwrap();
        assert_eq!(doc.root_element().attribute("type"), Some("t-x-d-d"));
        assert_eq!(link.attribute("uid"), Some("rt-point-1"));
        assert!(doc.descendants().any(|n| n.has_tag_name("__forcedelete")));
    }

    #[test]
    fn active_ends_at_expiry_or_withdrawal() {
        let p = point();
        assert!(p.active(p.expires_ms - 1));
        assert!(!p.active(p.expires_ms));
        let withdrawn = Point {
            withdrawn_ms: Some(p.created_ms + 5),
            ..p.clone()
        };
        assert!(!withdrawn.active(p.created_ms + 10));
        assert_eq!(withdrawn.ended_ms(), p.created_ms + 5);
    }
}
