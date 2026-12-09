//! Certificate-bound mission workflow for the shared HTTPS dispatcher.
//! All channel checks and mutations share the device database transaction.
use crate::{
    device,
    https::{Request, Response},
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io};

#[derive(Clone)]
pub struct Missions {
    devices: device::Store,
}

impl Missions {
    /// Explicit operator initialization; opening the server never invents policy.
    pub fn init(devices: device::Store) -> io::Result<Self> {
        devices.connect(true)?.execute_batch("CREATE TABLE IF NOT EXISTS mission_identities(identity TEXT PRIMARY KEY REFERENCES devices(id), uid TEXT NOT NULL UNIQUE);
          CREATE TABLE IF NOT EXISTS missions(name TEXT PRIMARY KEY, guid TEXT NOT NULL UNIQUE, channel TEXT NOT NULL REFERENCES channels(name), owner TEXT NOT NULL REFERENCES devices(id), metadata TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS mission_subscriptions(mission TEXT NOT NULL REFERENCES missions(name), identity TEXT NOT NULL REFERENCES devices(id), created TEXT NOT NULL, PRIMARY KEY(mission,identity));").map_err(io::Error::other)?;
        Ok(Self { devices })
    }
    pub fn open(devices: device::Store) -> io::Result<Self> {
        devices
            .connect(false)?
            .prepare("SELECT mission,identity,created FROM mission_subscriptions")
            .map_err(io::Error::other)?;
        Ok(Self { devices })
    }
    /// Local operator binding, never sourced from an HTTP UID claim.
    pub fn bind_uid(&self, identity: &str, uid: &str) -> io::Result<()> {
        self.devices.authorize(identity)?;
        if uid.is_empty() || uid.len() > 255 || uid.chars().any(char::is_control) {
            return Err(io::Error::other("invalid UID"));
        }
        self.devices
            .connect(true)?
            .execute(
                "INSERT INTO mission_identities VALUES(?1,?2)",
                params![identity, uid],
            )
            .map_err(io::Error::other)?;
        Ok(())
    }
    pub fn handle(&self, request: Request) -> Response {
        match self.execute(&request) {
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
        let identity = request.authorized_device(&self.devices).map_err(|e| {
            if e.kind() == io::ErrorKind::PermissionDenied {
                403u16
            } else {
                503
            }
        })?;
        let (path, query) = request
            .target
            .split_once('?')
            .unwrap_or((&request.target, ""));
        let path = decode(path)?;
        let mut args = BTreeMap::new();
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (key, value) = pair.split_once('=').ok_or(400u16)?;
            if args.insert(decode(key)?, decode(value)?).is_some() {
                return Err(400);
            }
        }
        if !request.body.is_empty() {
            return Err(400);
        }
        let get = |key: &str| args.get(key).map(String::as_str).unwrap_or("");
        let mut db = self.devices.connect(true).map_err(|_| 503u16)?;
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
                data.push(
                    serde_json::from_str::<Value>(&row.map_err(|_| 503u16)?).map_err(|_| 503u16)?,
                );
            }
            return Ok((
                200,
                json!({"version":3,"type":"Mission","data":data,"nodeId":"rusty-tak"}),
            ));
        }
        let rest = path.strip_prefix("/Marti/api/missions/").ok_or(404u16)?;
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
        if request.method == "PUT" && !subscription && !by_guid {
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
            let metadata = json!({"name":key,"guid":guid,"creatorUid":uid,"description":get("description"),"groups":[{"name":channel}],"tool":if get("tool").is_empty(){"public"}else{get("tool")},"createTime":created,"passwordProtected":false,"inviteOnly":false,"contents":[],"uids":[],"defaultRole":{"type":"MISSION_SUBSCRIBER","permissions":["MISSION_READ"]}});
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
            tx.commit().map_err(|_| 503u16)?;
            return Ok((201, envelope(metadata)));
        }
        let (name, channel, _, metadata) = found.ok_or(404u16)?;
        if !access(&channel, false)? {
            return Err(404);
        }
        let metadata: Value = serde_json::from_str(&metadata).map_err(|_| 503u16)?;
        if request.method == "GET" && !subscription {
            return Ok((200, envelope(metadata)));
        }
        if request.method == "PUT" && subscription {
            if args.keys().any(|k| k != "uid") {
                return Err(400);
            }
            let uid = bound_uid(&tx, &identity)?;
            if uid != get("uid") {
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
            tx.commit().map_err(|_| 503u16)?;
            return Ok((
                201,
                json!({"version":"3","type":"com.bbn.marti.sync.model.MissionSubscription","nodeId":"rusty-tak","data":{"clientUid":uid,"createTime":created,"mission":metadata,"role":{"type":"MISSION_SUBSCRIBER","permissions":["MISSION_READ"]}}}),
            ));
        }
        Err(405)
    }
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
fn decode(value: &str) -> Result<String, u16> {
    let mut result = Vec::new();
    let mut bytes = value.bytes();
    while let Some(b) = bytes.next() {
        result.push(match b {
            b'%' => {
                let a = bytes.next().ok_or(400u16)?;
                let b = bytes.next().ok_or(400u16)?;
                u8::from_str_radix(std::str::from_utf8(&[a, b]).map_err(|_| 400u16)?, 16)
                    .map_err(|_| 400u16)?
            }
            b'+' => b' ',
            other => other,
        });
    }
    String::from_utf8(result).map_err(|_| 400)
}
