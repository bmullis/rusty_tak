//! Durable mission membership and ordered replay; all operations use the caller's
//! authorization transaction. Package bytes stay in the existing attached store.
use super::{bound_uid, envelope, timestamp};
use crate::https::Request;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn init(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS mission_sync_schema(version INTEGER PRIMARY KEY CHECK(version=1));
        CREATE TABLE IF NOT EXISTS mission_items(mission TEXT NOT NULL REFERENCES missions(name), kind TEXT NOT NULL CHECK(kind IN ('hash','uid')), key TEXT NOT NULL, active INTEGER NOT NULL CHECK(active IN (0,1)), body TEXT NOT NULL, xml TEXT, PRIMARY KEY(mission,kind,key));
        CREATE TABLE IF NOT EXISTS mission_events(identity TEXT NOT NULL REFERENCES devices(id), uid TEXT NOT NULL, xml TEXT NOT NULL, details TEXT NOT NULL, PRIMARY KEY(identity,uid));
        CREATE INDEX IF NOT EXISTS mission_items_package ON mission_items(kind,key);
        CREATE TABLE IF NOT EXISTS mission_changes(sequence INTEGER PRIMARY KEY AUTOINCREMENT, mission TEXT NOT NULL REFERENCES missions(name), body TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS mission_changes_replay ON mission_changes(mission,sequence);
        INSERT INTO mission_changes(mission,body) SELECT m.name,j.value FROM missions m,json_each(m.metadata,'$.missionChanges') j WHERE NOT EXISTS(SELECT 1 FROM mission_sync_schema);
        INSERT OR IGNORE INTO mission_sync_schema VALUES(1);")
}

pub(super) fn record(tx: &Transaction<'_>, name: &str, change: &Value) -> Result<(), u16> {
    tx.execute(
        "INSERT INTO mission_changes(mission,body) VALUES(?1,?2)",
        params![name, change.to_string()],
    )
    .map_err(|_| 503u16)?;
    Ok(())
}

pub(super) fn observe(
    devices: &crate::device::Store,
    leaf: &[u8],
    event: &[u8],
) -> std::io::Result<()> {
    use std::io;
    if event.len() > crate::MAX_EVENT_BYTES {
        return Err(io::Error::other("mission event exceeds limit"));
    }
    let xml = std::str::from_utf8(event).map_err(io::Error::other)?;
    let document = roxmltree::Document::parse(xml).map_err(io::Error::other)?;
    let root = document.root_element();
    let Some(uid) = root.attribute("uid") else {
        return Ok(());
    };
    if !root
        .attribute("type")
        .is_some_and(|t| t.starts_with("a-") || t.starts_with("b-"))
        || uid.is_empty()
        || uid.len() > 255
        || uid.chars().any(char::is_control)
    {
        return Ok(());
    }
    let point = root.children().find(|n| n.has_tag_name("point"));
    let detail = root.children().find(|n| n.has_tag_name("detail"));
    let attribute = |element: &str, key: &str| {
        detail
            .and_then(|d| d.children().find(|n| n.has_tag_name(element)))
            .and_then(|n| n.attribute(key))
    };
    let coordinate = |key| {
        point
            .and_then(|p| p.attribute(key))
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite())
    };
    let details = json!({"type":root.attribute("type"),"callsign":attribute("contact","callsign"),"iconsetPath":attribute("usericon","iconsetpath").or_else(||attribute("usericon","iconsetPath")),"color":attribute("color","argb").or_else(||attribute("color","value")).and_then(|v|v.parse::<i64>().ok()),"location":{"lat":coordinate("lat"),"lon":coordinate("lon")}});
    let identity = crate::device::identity(leaf);
    let mut db = devices.connect(true)?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(io::Error::other)?;
    let bound: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM mission_identities i JOIN devices d ON d.id=i.identity WHERE d.id=?1 AND d.enabled=1)", [&identity], |r|r.get(0)).map_err(io::Error::other)?;
    if !bound {
        return Ok(());
    }
    // Strip an XML declaration, if present, so the original event subtree can
    // safely be wrapped in the /cot endpoint's <events> document.
    let xml = &xml[root.range()];
    tx.execute("INSERT INTO mission_events(identity,uid,xml,details) VALUES(?1,?2,?3,?4) ON CONFLICT(identity,uid) DO UPDATE SET xml=excluded.xml,details=excluded.details",params![identity,uid,xml,details.to_string()]).map_err(io::Error::other)?;
    tx.commit().map_err(io::Error::other)
}

fn subscribed(tx: &Transaction<'_>, name: &str, identity: &str) -> Result<bool, u16> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM mission_subscriptions WHERE mission=?1 AND identity=?2)",
        params![name, identity],
        |r| r.get(0),
    )
    .map_err(|_| 503)
}

/// Native Data Sync downloads by UID without a mission name. Resolve only
/// attached snapshots visible through a current subscription and channel grant,
/// never the author-scoped staging table. Removal revokes this download grant.
pub(super) fn item_xml(
    tx: &Transaction<'_>,
    identity: &str,
    uid: &str,
    authorization: Option<&str>,
) -> Result<String, u16> {
    let token = authorization
        .map(|value| value.strip_prefix("Bearer ").ok_or(401u16))
        .transpose()?;
    let mut statement = tx
        .prepare(
            "SELECT i.xml,t.token FROM mission_items i
         JOIN missions m ON m.name=i.mission
         JOIN mission_subscriptions s ON s.mission=m.name AND s.identity=?1
         JOIN memberships g ON g.channel=m.channel AND g.device=s.identity AND g.receive=1
         LEFT JOIN mission_tokens t ON t.mission=s.mission AND t.identity=s.identity
         WHERE i.kind='uid' AND i.key=?2 AND i.active=1 AND i.xml IS NOT NULL",
        )
        .map_err(|_| 503u16)?;
    let rows = statement
        .query_map(params![identity, uid], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(|_| 503u16)?;
    let mut visible = false;
    let mut snapshot = None;
    for row in rows {
        let (xml, stored_token) = row.map_err(|_| 503u16)?;
        visible = true;
        if let Some(token) = token {
            if Some(token) == stored_token.as_deref() {
                return Ok(xml);
            }
        } else if let Some(previous) = &snapshot {
            if previous != &xml {
                return Err(409);
            }
        } else {
            snapshot = Some(xml);
        }
    }
    snapshot.ok_or(if visible { 401 } else { 404 })
}

/// Discovery remains available to channel peers. Protected contents and history
/// are included only for a currently subscribed identity.
pub(super) fn project(
    tx: &Transaction<'_>,
    metadata: &mut Value,
    identity: &str,
) -> Result<(), u16> {
    let name = metadata["name"].as_str().ok_or(503u16)?.to_owned();
    let member = subscribed(tx, &name, identity)?;
    let mut contents = Vec::new();
    let mut uids = Vec::new();
    if member {
        let mut stmt = tx.prepare("SELECT kind,body FROM mission_items WHERE mission=?1 AND active=1 ORDER BY kind,key").map_err(|_|503u16)?;
        let rows = stmt
            .query_map([&name], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|_| 503u16)?;
        for row in rows {
            let (kind, body) = row.map_err(|_| 503u16)?;
            let body: Value = serde_json::from_str(&body).map_err(|_| 503u16)?;
            if kind == "hash" {
                contents.push(body);
            } else {
                uids.push(body);
            }
        }
    }
    metadata["contents"] = json!(contents);
    metadata["uids"] = json!(uids);
    let mut stmt = tx
        .prepare("SELECT body FROM mission_changes WHERE mission=?1 ORDER BY sequence")
        .map_err(|_| 503u16)?;
    let rows = stmt
        .query_map([name], |r| r.get::<_, String>(0))
        .map_err(|_| 503u16)?;
    let mut changes = Vec::new();
    for row in rows {
        let change: Value = serde_json::from_str(&row.map_err(|_| 503u16)?).map_err(|_| 503u16)?;
        if member || change["type"] == "CREATE_MISSION" {
            changes.push(change);
        }
    }
    metadata["missionChanges"] = json!(changes);
    Ok(())
}

pub(super) struct Context<'a> {
    pub request: &'a Request,
    pub args: &'a BTreeMap<String, String>,
    pub identity: &'a str,
    pub name: &'a str,
    pub channel: &'a str,
    pub can_write: bool,
    pub packages: bool,
}

pub(super) fn execute(
    tx: &Transaction<'_>,
    ctx: Context<'_>,
    metadata: &mut Value,
    operation: &str,
) -> Result<(u16, Value), u16> {
    let Context {
        request,
        args,
        identity,
        name,
        channel,
        can_write,
        packages,
    } = ctx;
    if !subscribed(tx, name, identity)? {
        return Err(404);
    }
    if operation == "/cot" {
        if request.method != "GET" {
            return Err(405);
        }
        if !args.is_empty() {
            return Err(400);
        }
        let mut stmt = tx.prepare("SELECT xml FROM mission_items WHERE mission=?1 AND kind='uid' AND active=1 AND xml IS NOT NULL ORDER BY key").map_err(|_|503u16)?;
        let rows = stmt
            .query_map([name], |r| r.get::<_, String>(0))
            .map_err(|_| 503u16)?;
        let mut xml = String::from("<events>");
        for row in rows {
            xml.push_str(&row.map_err(|_| 503u16)?);
        }
        xml.push_str("</events>");
        return Ok((200, Value::String(xml)));
    }
    if operation == "/changes" {
        if request.method != "GET" {
            return Err(405);
        }
        if args
            .keys()
            .any(|k| !["after", "start", "squashed", "secago"].contains(&k.as_str()))
        {
            return Err(400);
        }
        // OTS ignores the client's time hints and returns full history. Rust's
        // `after` parameter remains an exclusive durable sequence cursor.
        let after = args
            .get("after")
            .map(|s| s.parse::<i64>().map_err(|_| 400u16))
            .transpose()?
            .unwrap_or(0);
        let cursor: i64 = tx
            .query_row(
                "SELECT coalesce(max(sequence),0) FROM mission_changes WHERE mission=?1",
                [name],
                |r| r.get(0),
            )
            .map_err(|_| 503u16)?;
        if after < 0 || after > cursor {
            return Err(400);
        }
        let mut stmt = tx.prepare("SELECT body FROM mission_changes WHERE mission=?1 AND sequence>?2 ORDER BY sequence").map_err(|_|503u16)?;
        let rows = stmt
            .query_map(params![name, after], |r| r.get::<_, String>(0))
            .map_err(|_| 503u16)?;
        let mut changes = Vec::new();
        for row in rows {
            changes.push(
                serde_json::from_str::<Value>(&row.map_err(|_| 503u16)?).map_err(|_| 503u16)?,
            );
        }
        return Ok((
            200,
            json!({"version":"3","type":"MissionChange","data":changes,"nodeId":"rusty-tak","cursor":cursor}),
        ));
    }
    if !matches!(request.method.as_str(), "PUT" | "DELETE") {
        return Err(405);
    }
    if !can_write {
        return Err(403);
    }
    let creator = bound_uid(tx, identity)?;
    if args.get("creatorUid").is_some_and(|uid| uid != &creator) {
        return Err(403);
    }
    let adding = request.method == "PUT";
    let mut items = Vec::new();
    if adding {
        if args.keys().any(|k| k != "creatorUid") {
            return Err(400);
        }
        if request.body.len() > 65536 {
            return Err(413);
        }
        if request
            .header("Content-Type")
            .and_then(|v| v.split(';').next())
            != Some("application/json")
        {
            return Err(400);
        }
        let body: Value = serde_json::from_slice(&request.body).map_err(|_| 400u16)?;
        let object = body.as_object().ok_or(400u16)?;
        if object.is_empty()
            || object
                .keys()
                .any(|k| !matches!(k.as_str(), "hashes" | "uids"))
        {
            return Err(400);
        }
        for (field, kind) in [("hashes", "hash"), ("uids", "uid")] {
            if let Some(values) = object.get(field) {
                for value in values.as_array().ok_or(400u16)? {
                    items.push((kind, value.as_str().ok_or(400u16)?.to_owned()));
                }
            }
        }
    } else {
        if args
            .keys()
            .any(|k| !["creatorUid", "hash", "uid"].contains(&k.as_str()))
        {
            return Err(400);
        }
        for kind in ["hash", "uid"] {
            if let Some(key) = args.get(kind) {
                items.push((kind, key.clone()));
            }
        }
        if items.len() != 1 {
            return Err(400);
        }
    }
    if items.is_empty() || items.len() > 100 {
        return Err(400);
    }
    for (kind, key) in items {
        if key.is_empty()
            || key.len() > 255
            || key.chars().any(char::is_control)
            || (kind == "hash"
                && (key.len() != 64
                    || !key
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))))
        {
            return Err(400);
        }
        let previous: Option<(bool, String, Option<String>)> = tx
            .query_row(
                "SELECT active,body,xml FROM mission_items WHERE mission=?1 AND kind=?2 AND key=?3",
                params![name, kind, key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|_| 503u16)?;
        let event: Option<(String, String)> = if adding && kind == "uid" {
            tx.query_row(
                "SELECT xml,details FROM mission_events WHERE identity=?1 AND uid=?2",
                params![identity, key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| 503u16)?
        } else {
            None
        };
        let event_xml = event
            .as_ref()
            .map(|(xml, _)| xml.clone())
            .or_else(|| previous.as_ref().and_then(|(_, _, xml)| xml.clone()));
        // A retry of the current state is a no-op, including absent removal.
        if previous.as_ref().is_some_and(|(active, _, xml)| {
            *active == adding && (kind != "uid" || !adding || xml == &event_xml)
        }) || (!adding && previous.is_none())
        {
            continue;
        }
        let now = timestamp()?;
        let body = if adding && kind == "hash" {
            if !packages {
                return Err(503);
            }
            // A mission cannot turn a package from another channel into a grant.
            let resource: Option<Value> = tx.query_row("SELECT filename,submitted,creator,owner,length(archive),keywords FROM package.packages WHERE hash=?1 AND channel=?2",params![key,channel],|r| {
                let keywords: String = r.get(5)?;
                Ok(json!({"data":{"keywords":keywords.split(',').filter(|s|!s.is_empty()).collect::<Vec<_>>(),"mimeType":"application/zip","name":r.get::<_,String>(0)?,"submissionTime":r.get::<_,String>(1)?,"submitter":r.get::<_,String>(3)?,"uid":key,"creator_uid":r.get::<_,Option<String>>(2)?,"hash":key,"size":r.get::<_,i64>(4)?,"expiration":-1},"timestamp":now,"creatorUid":creator}))
            }).optional().map_err(|_|503u16)?;
            resource.ok_or(404u16)?
        } else if adding {
            let details = if let Some((_, details)) = event {
                serde_json::from_str::<Value>(&details).map_err(|_| 503u16)?
            } else if let Some((_, body, _)) = &previous {
                serde_json::from_str::<Value>(body).map_err(|_| 503u16)?["details"].clone()
            } else {
                json!({"type":null,"callsign":null,"iconsetPath":null,"color":null,"location":{"lat":null,"lon":null}})
            };
            json!({"data":key,"timestamp":now,"creatorUid":creator,"details":details})
        } else {
            serde_json::from_str(&previous.ok_or(503u16)?.1).map_err(|_| 503u16)?
        };
        let mut change = json!({"contentUid":if kind=="hash"{json!(key)}else{Value::Null},"creatorUid":creator,"isFederatedChange":false,"missionGuid":if kind=="uid"{json!(key)}else{Value::Null},"missionName":name,"serverTime":now,"timestamp":now,"type":if adding{"ADD_CONTENT"}else{"REMOVE_CONTENT"}});
        if kind == "hash" {
            change["contentResource"] = body["data"].clone();
        } else {
            change["details"] = body["details"].clone();
        }
        tx.execute("INSERT INTO mission_items(mission,kind,key,active,body,xml) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(mission,kind,key) DO UPDATE SET active=excluded.active,body=excluded.body,xml=excluded.xml", params![name,kind,key,adding,body.to_string(),event_xml]).map_err(|_|503u16)?;
        record(tx, name, &change)?;
    }
    project(tx, metadata, identity)?;
    Ok((200, envelope(metadata.clone())))
}
