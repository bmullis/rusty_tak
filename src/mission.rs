//! Certificate-bound mission workflow for the shared HTTPS dispatcher.
//! All channel checks and mutations share the device database transaction.
use crate::{
    device,
    https::{Request, Response},
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io};
mod sync;

#[derive(Clone)]
pub struct Missions {
    devices: device::Store,
    packages: Option<crate::package::Store>,
}

impl Missions {
    /// Explicit operator initialization; opening the server never invents policy.
    pub fn init(devices: device::Store) -> io::Result<Self> {
        let mut db = devices.connect(true)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(io::Error::other)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS mission_identities(identity TEXT PRIMARY KEY REFERENCES devices(id), uid TEXT NOT NULL UNIQUE);
          CREATE TABLE IF NOT EXISTS missions(name TEXT PRIMARY KEY, guid TEXT NOT NULL UNIQUE, channel TEXT NOT NULL REFERENCES channels(name), owner TEXT NOT NULL REFERENCES devices(id), metadata TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS mission_subscriptions(mission TEXT NOT NULL REFERENCES missions(name), identity TEXT NOT NULL REFERENCES devices(id), created TEXT NOT NULL, PRIMARY KEY(mission,identity));
          CREATE TABLE IF NOT EXISTS mission_tokens(mission TEXT NOT NULL, identity TEXT NOT NULL, token TEXT NOT NULL UNIQUE, PRIMARY KEY(mission,identity), FOREIGN KEY(mission,identity) REFERENCES mission_subscriptions(mission,identity));
          CREATE TABLE IF NOT EXISTS mission_usernames(identity TEXT PRIMARY KEY REFERENCES mission_identities(identity), username TEXT NOT NULL);
          INSERT OR IGNORE INTO mission_usernames SELECT identity,uid FROM mission_identities;").map_err(io::Error::other)?;
        sync::init(&tx).map_err(io::Error::other)?;
        tx.commit().map_err(io::Error::other)?;
        Ok(Self {
            devices,
            packages: None,
        })
    }
    pub fn open(devices: device::Store) -> io::Result<Self> {
        devices
            .connect(false)?
            .prepare("SELECT s.mission,s.identity,s.created,t.token,u.username FROM mission_subscriptions s LEFT JOIN mission_tokens t ON t.mission=s.mission AND t.identity=s.identity LEFT JOIN mission_usernames u ON u.identity=s.identity")
            .map_err(io::Error::other)?;
        devices
            .connect(false)?
            .prepare("SELECT sequence,mission,body FROM mission_changes")
            .map_err(io::Error::other)?;
        devices.connect(false)?.prepare("SELECT i.xml,e.details FROM mission_items i LEFT JOIN mission_events e ON e.uid=i.key").map_err(io::Error::other)?;
        Ok(Self {
            devices,
            packages: None,
        })
    }
    pub fn with_packages(mut self, packages: Option<crate::package::Store>) -> Self {
        self.packages = packages;
        self
    }
    /// Count configured missions in the shared device store.
    pub(crate) fn count(&self) -> io::Result<i64> {
        let db = self.devices.connect(false)?;
        db.query_row("SELECT COUNT(*) FROM missions", [], |r| r.get(0))
            .map_err(io::Error::other)
    }
    /// Atomically rebind an existing mission to another configured channel.
    pub(crate) fn set_channel(&self, name: &str, channel: &str) -> io::Result<()> {
        if name.is_empty()
            || name.len() > 255
            || name.contains('/')
            || name.chars().any(char::is_control)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid mission name",
            ));
        }
        crate::channel::validate_name(channel)?;
        let mut db = self.devices.connect(true)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(io::Error::other)?;
        let Some(metadata_raw): Option<String> = tx
            .query_row("SELECT metadata FROM missions WHERE name=?1", [name], |r| {
                r.get(0)
            })
            .optional()
            .map_err(io::Error::other)?
        else {
            return Err(io::Error::new(io::ErrorKind::NotFound, "unknown mission"));
        };
        let Some(group_id): Option<i64> = tx
            .query_row("SELECT rowid FROM channels WHERE name=?1", [channel], |r| {
                r.get(0)
            })
            .optional()
            .map_err(io::Error::other)?
        else {
            return Err(io::Error::new(io::ErrorKind::NotFound, "unknown channel"));
        };
        let mut metadata: Value = serde_json::from_str(&metadata_raw).map_err(io::Error::other)?;
        metadata["groups"] = json!([{"id": group_id, "name": channel}]);
        tx.execute(
            "UPDATE missions SET channel=?1, metadata=?2 WHERE name=?3",
            params![channel, metadata.to_string(), name],
        )
        .map_err(io::Error::other)?;
        tx.commit().map_err(io::Error::other)?;
        crate::audit::record(
            "mission_channel",
            "committed",
            Some(&device::identity(name.as_bytes())),
            None,
        );
        Ok(())
    }
    /// Snapshot accepted marker frames under the authenticated author. HTTPS
    /// authorization, not the event's UID, controls mission attachment.
    pub fn observe(&self, leaf: &[u8], event: &[u8]) -> io::Result<()> {
        self.observe_identity(&device::identity(leaf), event)
    }

    /// Snapshot accepted marker frames attributed to a verified 64-hex device identity.
    pub fn observe_identity(&self, identity: &str, event: &[u8]) -> io::Result<()> {
        sync::observe_identity(&self.devices, identity, event)
    }
    /// Local operator binding, never sourced from an HTTP UID claim.
    pub fn bind_uid(&self, identity: &str, uid: &str) -> io::Result<()> {
        self.bind_identity(identity, uid, uid)
    }
    pub fn bind_identity(&self, identity: &str, uid: &str, username: &str) -> io::Result<()> {
        self.devices.authorize(identity)?;
        if [uid, username]
            .iter()
            .any(|s| s.is_empty() || s.len() > 255 || s.chars().any(char::is_control))
        {
            return Err(io::Error::other("invalid UID"));
        }
        let mut db = self.devices.connect(true)?;
        let tx = db.transaction().map_err(io::Error::other)?;
        tx.execute(
            "INSERT INTO mission_identities VALUES(?1,?2)",
            params![identity, uid],
        )
        .map_err(io::Error::other)?;
        tx.execute(
            "INSERT INTO mission_usernames VALUES(?1,?2)",
            params![identity, username],
        )
        .map_err(io::Error::other)?;
        tx.commit().map_err(io::Error::other)?;
        Ok(())
    }
    pub fn handle(&self, request: Request) -> Response {
        match self.execute(&request) {
            Ok((status, Value::String(xml))) => Response {
                status,
                content_type: "application/xml",
                body: xml.into_bytes(),
                headers: vec![],
            },
            Ok((status, body)) => Response {
                status,
                content_type: "application/json",
                body: body.to_string().into_bytes(),
                headers: vec![],
            },
            Err(status) => Response::empty(status),
        }
    }
    fn execute(&self, request: &Request) -> Result<(u16, Value), u16> {
        if request.verified_client_leaf.is_none() {
            return Err(401);
        }
        let identity = request.authorized_device(&self.devices).map_err(|e| {
            if e.kind() == io::ErrorKind::PermissionDenied {
                403u16
            } else {
                503
            }
        })?;
        let (raw_path, query) = request
            .target
            .split_once('?')
            .unwrap_or((&request.target, ""));
        let native_segment = raw_path.strip_prefix("/Marti/api/cot/xml/");
        let mission_path = native_segment
            .is_none()
            .then(|| decode(raw_path, true))
            .transpose()?;
        let mut args = BTreeMap::new();
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (key, value) = pair.split_once('=').ok_or(400u16)?;
            if args
                .insert(decode(key, true)?, decode(value, true)?)
                .is_some()
            {
                return Err(400);
            }
        }
        if !(request.body.is_empty()
            || request.method == "PUT"
                && mission_path
                    .as_ref()
                    .is_some_and(|p| p.ends_with("/contents")))
        {
            return Err(400);
        }
        let get = |key: &str| args.get(key).map(String::as_str).unwrap_or("");
        let mut db = match &self.packages {
            Some(packages) => packages.connect(&self.devices),
            None => self.devices.connect(true),
        }
        .map_err(|_| 503u16)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| 503u16)?;
        // Recheck enabled in the same snapshot as channel access and writes.
        let enabled: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM devices WHERE id=?1 AND enabled=1)",
                [&identity],
                |r| r.get(0),
            )
            .map_err(|_| 503u16)?;
        if !enabled {
            return Err(403);
        }
        let Some(path) = mission_path else {
            if request.method != "GET" {
                return Err(405);
            }
            let segment = native_segment.ok_or(404u16)?;
            if !args.is_empty() || segment.contains('/') {
                return Err(400);
            }
            let uid = decode(segment, false)?;
            if uid.is_empty() || uid.len() > 255 || uid.chars().any(char::is_control) {
                return Err(400);
            }
            return sync::item_xml(&tx, &identity, &uid, request.header("Authorization"))
                .map(|xml| (200, Value::String(xml)));
        };
        let access = |channel: &str, write: bool| -> Result<bool, u16> {
            tx.query_row("SELECT EXISTS(SELECT 1 FROM memberships WHERE device=?1 AND channel=?2 AND receive=1 AND (?3=0 OR send=1))",params![identity,channel,write],|r|r.get(0)).map_err(|_|503)
        };
        let root = "/Marti/api/missions";
        if path == root && request.method == "GET" {
            let mut stmt=tx.prepare("SELECT metadata FROM missions JOIN memberships ON memberships.channel=missions.channel WHERE device=?1 AND receive=1 ORDER BY name").map_err(|_|503u16)?;
            let rows = stmt
                .query_map([&identity], |r| r.get::<_, String>(0))
                .map_err(|_| 503u16)?;
            let mut data = Vec::new();
            for row in rows {
                let mut metadata =
                    serde_json::from_str::<Value>(&row.map_err(|_| 503u16)?).map_err(|_| 503u16)?;
                sync::project(&tx, &mut metadata, &identity)?;
                metadata["groups"] = json!(
                    metadata["groups"]
                        .as_array()
                        .ok_or(503u16)?
                        .iter()
                        .map(|g| g["name"].clone())
                        .collect::<Vec<_>>()
                );
                if get("tool").is_empty()
                    || get("tool") == "public"
                    || metadata["tool"] == get("tool")
                {
                    data.push(metadata);
                }
            }
            return Ok((
                200,
                json!({"version":3,"type":"Mission","data":data,"nodeId":"rusty-tak"}),
            ));
        }
        let rest = path.strip_prefix("/Marti/api/missions/").ok_or(404u16)?;
        let (rest, operation) = ["/contents", "/changes", "/cot"]
            .iter()
            .find_map(|suffix| rest.strip_suffix(suffix).map(|rest| (rest, *suffix)))
            .unwrap_or((rest, ""));
        let (key, subscription) = rest
            .strip_suffix("/subscription")
            .map(|v| (v, true))
            .unwrap_or((rest, false));
        let (key, by_guid) = key
            .strip_prefix("guid/")
            .map(|v| (v, true))
            .unwrap_or((key, false));
        if key.is_empty()
            || key.len() > 255
            || key.contains('/')
            || key.chars().any(char::is_control)
        {
            return Err(400);
        }
        let found: Option<(String, String, String, String)> = tx
            .query_row(
                if by_guid {
                    "SELECT name,channel,owner,metadata FROM missions WHERE guid=?1"
                } else {
                    "SELECT name,channel,owner,metadata FROM missions WHERE name=?1"
                },
                [key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|_| 503u16)?;
        if request.method == "PUT" && !subscription && !by_guid && operation.is_empty() {
            // RT-12 creates only; updates belong to the sync workflow.
            if let Some((_, channel, _, _)) = &found {
                return Err(if access(channel, false)? { 409 } else { 404 });
            }
            if args
                .keys()
                .any(|k| !["creatorUid", "description", "group", "tool"].contains(&k.as_str()))
            {
                return Err(400);
            }
            let channel = if get("group").is_empty() {
                "__ANON__"
            } else {
                get("group")
            };
            if !access(channel, true)? {
                return Err(403);
            }
            let uid = bound_uid(&tx, &identity)?;
            if uid != get("creatorUid") {
                return Err(403);
            }
            let mut random = [0u8; 16];
            ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut random)
                .map_err(|_| 503u16)?;
            random[6] = (random[6] & 0x0f) | 0x40;
            random[8] = (random[8] & 0x3f) | 0x80;
            let hex: String = random.iter().map(|b| format!("{b:02x}")).collect();
            let guid = format!(
                "{}-{}-{}-{}-{}",
                &hex[..8],
                &hex[8..12],
                &hex[12..16],
                &hex[16..20],
                &hex[20..]
            );
            let created = timestamp()?;
            let username = username(&tx, &identity)?;
            let group_id: i64 = tx
                .query_row("SELECT rowid FROM channels WHERE name=?1", [channel], |r| {
                    r.get(0)
                })
                .map_err(|_| 503u16)?;
            let mut metadata = json!({"name":key,"guid":guid,"creatorUid":uid,"description":get("description"),"groups":[{"id":group_id,"name":channel}],"tool":if get("tool").is_empty(){"public"}else{get("tool")},"createTime":created,"passwordProtected":false,"inviteOnly":false,"contents":[],"uids":[],"defaultRole":role(false)});
            for field in [
                "baseLayer",
                "bbox",
                "chatRoom",
                "classification",
                "path",
                "qr_code",
            ] {
                metadata[field] = json!("");
            }
            for field in ["externalData", "feeds", "keywords", "mapLayers"] {
                metadata[field] = json!([]);
            }
            metadata["expiration"] = json!(-1);
            metadata["missionChanges"] = json!([{"contentUid":null,"creatorUid":uid,"isFederatedChange":false,"missionGuid":null,"missionName":key,"serverTime":created,"timestamp":created,"type":"CREATE_MISSION"}]);
            let mut owner = json!({"uid":uid,"username":username});
            for field in [
                "callsign",
                "config_hash",
                "data_packages",
                "device",
                "last_event_time",
                "last_point",
                "last_status",
                "os",
                "phone_number",
                "platform",
                "team",
                "team_color",
                "team_role",
                "version",
            ] {
                owner[field] = Value::Null;
            }
            metadata["owner"] = owner;
            tx.execute(
                "INSERT INTO missions VALUES(?1,?2,?3,?4,?5)",
                params![key, guid, channel, identity, metadata.to_string()],
            )
            .map_err(|_| 503u16)?;
            tx.execute(
                "INSERT INTO mission_subscriptions VALUES(?1,?2,?3)",
                params![key, identity, created],
            )
            .map_err(|_| 503u16)?;
            sync::record(&tx, key, &metadata["missionChanges"][0])?;
            metadata["token"] = json!(token(&tx, key, &identity)?);
            metadata["ownerRole"] = role(true);
            tx.commit().map_err(|_| 503u16)?;
            return Ok((201, envelope(metadata)));
        }
        let (name, channel, owner, metadata) = found.ok_or(404u16)?;
        if !access(&channel, false)? {
            return Err(404);
        }
        let mut metadata: Value = serde_json::from_str(&metadata).map_err(|_| 503u16)?;
        if let Some(authorization) = request.header("Authorization") {
            let supplied = authorization.strip_prefix("Bearer ").ok_or(401u16)?;
            let valid:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM mission_tokens WHERE mission=?1 AND identity=?2 AND token=?3)",params![name,identity,supplied],|r|r.get(0)).map_err(|_|503u16)?;
            if !valid {
                return Err(401);
            }
        }
        if !operation.is_empty() {
            let result = sync::execute(
                &tx,
                sync::Context {
                    request,
                    args: &args,
                    identity: &identity,
                    name: &name,
                    channel: &channel,
                    can_write: access(&channel, true)?,
                    packages: self.packages.is_some(),
                },
                &mut metadata,
                operation,
            )?;
            tx.commit().map_err(|_| 503u16)?;
            return Ok(result);
        }
        if request.method == "DELETE" && subscription {
            if !get("uid").is_empty() && bound_uid(&tx, &identity)? != get("uid") {
                return Err(403);
            }
            tx.execute(
                "DELETE FROM mission_tokens WHERE mission=?1 AND identity=?2",
                params![name, identity],
            )
            .map_err(|_| 503u16)?;
            tx.execute(
                "DELETE FROM mission_subscriptions WHERE mission=?1 AND identity=?2",
                params![name, identity],
            )
            .map_err(|_| 503u16)?;
            tx.commit().map_err(|_| 503u16)?;
            return Ok((200, Value::Null));
        }
        sync::project(&tx, &mut metadata, &identity)?;
        if request.method == "GET" && !subscription {
            return Ok((200, envelope(metadata)));
        }
        if request.method == "PUT" && subscription {
            if args.keys().any(|k| k != "uid") {
                return Err(400);
            }
            let uid = bound_uid(&tx, &identity)?;
            if uid != get("uid")
                && !(get("uid").is_empty() && request.header("Authorization").is_some())
            {
                return Err(403);
            }
            tx.execute(
                "INSERT INTO mission_subscriptions VALUES(?1,?2,?3) ON CONFLICT DO NOTHING",
                params![name, identity, timestamp()?],
            )
            .map_err(|_| 503u16)?;
            let created: String = tx
                .query_row(
                    "SELECT created FROM mission_subscriptions WHERE mission=?1 AND identity=?2",
                    params![name, identity],
                    |r| r.get(0),
                )
                .map_err(|_| 503u16)?;
            let token = token(&tx, &name, &identity)?;
            let username = username(&tx, &identity)?;
            sync::project(&tx, &mut metadata, &identity)?;
            let created=time::OffsetDateTime::parse(&created,&time::format_description::well_known::Rfc3339).map_err(|_|503u16)?.format(&time::format_description::parse_borrowed::<2>("[weekday repr:short], [day] [month repr:short] [year] [hour]:[minute]:[second] GMT").map_err(|_|503u16)?).map_err(|_|503u16)?;
            tx.commit().map_err(|_| 503u16)?;
            return Ok((
                201,
                json!({"version":"3","type":"com.bbn.marti.sync.model.MissionSubscription","nodeId":"rusty-tak","data":{"clientUid":uid,"createTime":created,"mission":metadata,"role":role(owner==identity),"username":username,"token":token}}),
            ));
        }
        Err(405)
    }
}
fn role(owner: bool) -> Value {
    if owner {
        json!({"type":"MISSION_OWNER","permissions":["MISSION_MANAGE_FEEDS","MISSION_SET_PASSWORD","MISSION_WRITE","MISSION_MANAGE_LAYERS","MISSION_UPDATE_GROUPS","MISSION_DELETE","MISSION_SET_ROLE","MISSION_READ"]})
    } else {
        json!({"type":"MISSION_SUBSCRIBER","permissions":["MISSION_READ","MISSION_WRITE"]})
    }
}
fn username(tx: &rusqlite::Transaction<'_>, identity: &str) -> Result<String, u16> {
    tx.query_row(
        "SELECT username FROM mission_usernames WHERE identity=?1",
        [identity],
        |r| r.get(0),
    )
    .map_err(|_| 503)
}
// Opaque, high-entropy handles are bound to both the TLS identity and mission.
// Persisting them permits client re-subscription after a server restart.
fn token(tx: &rusqlite::Transaction<'_>, mission: &str, identity: &str) -> Result<String, u16> {
    if let Some(value) = tx
        .query_row(
            "SELECT token FROM mission_tokens WHERE mission=?1 AND identity=?2",
            params![mission, identity],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| 503u16)?
    {
        return Ok(value);
    }
    let mut random = [0u8; 32];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut random)
        .map_err(|_| 503u16)?;
    let value = device::identity(&random);
    tx.execute(
        "INSERT INTO mission_tokens VALUES(?1,?2,?3)",
        params![mission, identity, value],
    )
    .map_err(|_| 503u16)?;
    Ok(value)
}

/// Mission setup is local operator authority; HTTP cannot bind a claimed UID.
pub fn command(args: &[String]) -> io::Result<()> {
    let usage = "mission init --store PATH; mission bind --store PATH --id SHA256 --uid UID --username NAME";
    if args.len() < 3 || args[1] != "--store" {
        return Err(io::Error::other(usage));
    }
    let devices = device::Store::open(std::path::Path::new(&args[2]))?;
    match (args[0].as_str(), args.len()) {
        ("init", 3) => {
            Missions::init(devices)?;
        }
        ("bind", 9) if args[3] == "--id" && args[5] == "--uid" && args[7] == "--username" => {
            Missions::open(devices)?.bind_identity(&args[4], &args[6], &args[8])?
        }
        _ => return Err(io::Error::other(usage)),
    }
    Ok(())
}
fn timestamp() -> Result<String, u16> {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|_| 503)
}
fn bound_uid(tx: &rusqlite::Transaction<'_>, identity: &str) -> Result<String, u16> {
    tx.query_row(
        "SELECT uid FROM mission_identities WHERE identity=?1",
        [identity],
        |r| r.get(0),
    )
    .optional()
    .map_err(|_| 503u16)?
    .ok_or(403)
}
fn envelope(metadata: Value) -> Value {
    json!({"version":"3","type":"Mission","data":[metadata],"nodeId":"rusty-tak"})
}
fn decode(value: &str, form: bool) -> Result<String, u16> {
    let mut result = Vec::new();
    let mut bytes = value.bytes();
    while let Some(b) = bytes.next() {
        result.push(match b {
            b'%' => {
                let a = bytes.next().ok_or(400u16)?;
                let b = bytes.next().ok_or(400u16)?;
                if !a.is_ascii_hexdigit() || !b.is_ascii_hexdigit() {
                    return Err(400);
                }
                u8::from_str_radix(std::str::from_utf8(&[a, b]).map_err(|_| 400u16)?, 16)
                    .map_err(|_| 400u16)?
            }
            b'+' if form => b' ',
            other => other,
        });
    }
    String::from_utf8(result).map_err(|_| 400)
}
