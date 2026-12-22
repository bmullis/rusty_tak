//! Admin content & audit endpoints: missions, packages, profiles, plugins,
//! video feeds, track history, and sanitized `audit_v1` log viewing/export.
use super::{local_user_names, table_exists, video_feed_json};
use crate::{
    browser_map::{
        BrowserMap,
        gate::{AuthenticatedCtx, error_response, json_response, percent_decode},
    },
    channel, device,
    https::Response,
};
use serde_json::{Value, json};
use std::{collections::HashMap, io};

const DEFAULT_AUDIT_LIMIT: usize = 100;
const MAX_AUDIT_LIMIT: usize = 200;

fn valid_audit_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

/// RFC 4180 CSV cell encoding with spreadsheet formula-injection neutralization
/// (`=`, `+`, `-`, `@`, `\t`, `\r` prefixed with `'`).
pub(crate) fn csv_cell(raw: &str) -> String {
    let trimmed_start = raw.trim_start_matches(' ');
    let needs_formula_guard = raw
        .bytes()
        .next()
        .is_some_and(|b| matches!(b, b'=' | b'+' | b'-' | b'@' | b'\t' | b'\r'))
        || trimmed_start
            .bytes()
            .next()
            .is_some_and(|b| matches!(b, b'=' | b'+' | b'-' | b'@' | b'\t' | b'\r'));
    let safe = if needs_formula_guard {
        format!("'{raw}")
    } else {
        raw.to_owned()
    };
    if safe.contains([',', '"', '\n', '\r']) || needs_formula_guard {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

pub(super) fn admin_list_missions(map: &BrowserMap, actor: &str) -> Response {
    if map.stores.missions().is_none() {
        crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
        return json_response(200, json!({ "configured": false, "missions": [] }));
    }
    let Ok(db) = map.devices().connect(false) else {
        return error_response(503, "Device store is temporarily unavailable.");
    };
    let result = (|| -> rusqlite::Result<Vec<Value>> {
        let names = local_user_names(&db)?;

        let mut mission_uids = HashMap::<String, String>::new();
        if table_exists(&db, "mission_identities")? {
            let mut stmt = db.prepare("SELECT identity, uid FROM mission_identities")?;
            for row in
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            {
                let (id, uid) = row?;
                mission_uids.insert(id, uid);
            }
        }

        let mut mission_usernames = HashMap::<String, String>::new();
        if table_exists(&db, "mission_usernames")? {
            let mut stmt = db.prepare("SELECT identity, username FROM mission_usernames")?;
            for row in
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            {
                let (id, username) = row?;
                mission_usernames.insert(id, username);
            }
        }

        let mut subs_by_mission = HashMap::<String, Vec<(String, String)>>::new();
        {
            let mut stmt = db.prepare(
                "SELECT mission, identity, created
                 FROM mission_subscriptions
                 ORDER BY mission, created, identity",
            )?;
            for row in stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })? {
                let (mission, identity, created) = row?;
                subs_by_mission
                    .entry(mission)
                    .or_default()
                    .push((identity, created));
            }
        }

        // Never select raw CoT XML or mission bearer tokens.
        let mut items_by_mission = HashMap::<String, Vec<Value>>::new();
        {
            let mut stmt = db.prepare(
                "SELECT mission, kind, key, body
                 FROM mission_items
                 WHERE active = 1
                 ORDER BY mission, kind, key",
            )?;
            for row in stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })? {
                let (mission, kind, key, body_raw) = row?;
                let body: Value = serde_json::from_str(&body_raw).unwrap_or(Value::Null);
                let (label, mime_type, size_bytes, creator_uid, timestamp) = if kind == "hash" {
                    let data = &body["data"];
                    let label = data["name"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&key)
                        .to_owned();
                    let mime = data["mimeType"]
                        .as_str()
                        .unwrap_or("application/zip")
                        .to_owned();
                    let size = data["size"].as_i64();
                    let creator = body["creatorUid"]
                        .as_str()
                        .or_else(|| data["creator_uid"].as_str())
                        .map(str::to_owned);
                    let ts = body["timestamp"]
                        .as_str()
                        .or_else(|| data["submissionTime"].as_str())
                        .map(str::to_owned);
                    (label, Some(mime), size, creator, ts)
                } else {
                    let details = &body["details"];
                    let label = details["callsign"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&key)
                        .to_owned();
                    let cot_type = details["type"].as_str().map(str::to_owned);
                    let creator = body["creatorUid"].as_str().map(str::to_owned);
                    let ts = body["timestamp"].as_str().map(str::to_owned);
                    (label, cot_type, None, creator, ts)
                };
                items_by_mission.entry(mission).or_default().push(json!({
                    "kind": kind,
                    "key": key,
                    "label": label,
                    "creatorUid": creator_uid,
                    "timestamp": timestamp,
                    "mimeType": mime_type,
                    "sizeBytes": size_bytes,
                }));
            }
        }

        let mut change_counts = HashMap::<String, i64>::new();
        if table_exists(&db, "mission_changes")? {
            let mut stmt =
                db.prepare("SELECT mission, COUNT(*) FROM mission_changes GROUP BY mission")?;
            for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
                let (mission, count) = row?;
                change_counts.insert(mission, count);
            }
        }

        let mut stmt = db.prepare(
            "SELECT name, guid, channel, owner, metadata FROM missions ORDER BY name LIMIT 500",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut missions = Vec::with_capacity(rows.len());
        for (name, guid, channel, owner, metadata_raw) in rows {
            let meta: Value = serde_json::from_str(&metadata_raw).unwrap_or(Value::Null);
            let description = meta["description"].as_str().unwrap_or("").to_owned();
            let creator = meta["creatorUid"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(&owner)
                .to_owned();
            let created_at = meta["createTime"].as_str().unwrap_or("").to_owned();
            let tool = meta["tool"].as_str().unwrap_or("public").to_owned();
            let owner_name = names
                .get(&owner)
                .or_else(|| mission_usernames.get(&owner))
                .cloned();
            let raw_subs = subs_by_mission.remove(&name).unwrap_or_default();
            let subscriptions: Vec<Value> = raw_subs
                .into_iter()
                .map(|(identity, created)| {
                    let role = if identity == owner {
                        "owner"
                    } else {
                        "subscriber"
                    };
                    json!({
                        "identity": identity,
                        "name": names.get(&identity).cloned(),
                        "uid": mission_uids.get(&identity).cloned(),
                        "username": mission_usernames.get(&identity).cloned(),
                        "createdAt": created,
                        "role": role,
                    })
                })
                .collect();
            let contents = items_by_mission.remove(&name).unwrap_or_default();
            let change_count = change_counts.get(&name).copied().unwrap_or(0);
            missions.push(json!({
                "name": name,
                "guid": guid,
                "description": description,
                "channel": channel,
                "channels": [channel],
                "tool": tool,
                "owner": owner,
                "ownerName": owner_name,
                "creator": creator,
                "createdAt": created_at,
                "subscriptionCount": subscriptions.len(),
                "contentCount": contents.len(),
                "changeCount": change_count,
                "subscriptions": subscriptions,
                "contents": contents,
            }));
        }
        Ok(missions)
    })();

    match result {
        Ok(missions) => {
            crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
            json_response(200, json!({ "configured": true, "missions": missions }))
        }
        Err(_) => error_response(503, "Mission store is temporarily unavailable."),
    }
}

pub(super) fn admin_set_mission_channel(
    map: &BrowserMap,
    ctx: &AuthenticatedCtx<'_>,
    raw_name: &str,
) -> Response {
    let actor = ctx.actor();
    let name = match percent_decode(raw_name, false) {
        Ok(name) => name,
        Err(resp) => return resp,
    };
    if name.is_empty()
        || name.len() > 255
        || name.contains('/')
        || name.chars().any(char::is_control)
    {
        return error_response(400, "Invalid mission name.");
    }
    let fields = match ctx.json_object(&["channel"]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let Some(channel) = fields.get("channel").and_then(Value::as_str).map(str::trim) else {
        return error_response(400, "Provide a channel name.");
    };
    if let Err(err) = channel::validate_name(channel) {
        return error_response(400, &err.to_string());
    }
    let Some(missions) = map.stores.missions() else {
        return error_response(409, "Missions are not configured on this server.");
    };
    match missions.set_channel(&name, channel) {
        Ok(()) => {
            crate::audit::record(
                "operator_mission_channel",
                "committed",
                Some(&device::identity(name.as_bytes())),
                Some(actor),
            );
            json_response(
                200,
                json!({
                    "name": name,
                    "channel": channel,
                    "channels": [channel],
                }),
            )
        }
        Err(err) => {
            crate::audit::record(
                "operator_mission_channel",
                "rejected",
                Some(&device::identity(name.as_bytes())),
                Some(actor),
            );
            match err.kind() {
                io::ErrorKind::InvalidInput => error_response(400, &err.to_string()),
                io::ErrorKind::NotFound => error_response(404, &err.to_string()),
                _ => error_response(503, "Mission store is temporarily unavailable."),
            }
        }
    }
}

pub(super) fn admin_list_packages(map: &BrowserMap, actor: &str) -> Response {
    let Some(store) = map.stores.packages() else {
        crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
        return json_response(200, json!({ "configured": false, "packages": [] }));
    };
    let Ok(list) = store.list() else {
        return error_response(503, "Data package store is temporarily unavailable.");
    };
    let names = map
        .devices()
        .connect(false)
        .ok()
        .and_then(|db| local_user_names(&db).ok())
        .unwrap_or_default();
    let packages: Vec<Value> = list
        .into_iter()
        .map(|p| {
            let owner_name = names.get(&p.owner).cloned();
            json!({
                "hash": p.hash,
                "name": p.filename,
                "filename": p.filename,
                "mimeType": "application/zip",
                "sizeBytes": p.size_bytes,
                "owner": p.owner,
                "ownerName": owner_name,
                "creator": p.creator,
                "channel": p.channel,
                "createdAt": p.submitted,
                "keywords": p.keywords,
            })
        })
        .collect();
    crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
    json_response(200, json!({ "configured": true, "packages": packages }))
}

pub(super) fn admin_list_profiles(map: &BrowserMap, actor: &str) -> Response {
    let Some(store) = map.stores.profiles() else {
        crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
        return json_response(200, json!({ "configured": false, "profiles": [] }));
    };
    let Ok(list) = store.list() else {
        return error_response(503, "Device profile store is temporarily unavailable.");
    };
    let Ok(db) = map.devices().connect(false) else {
        return error_response(503, "Device store is temporarily unavailable.");
    };
    struct ProfileDeviceMeta {
        names: HashMap<String, String>,
        enabled: HashMap<String, bool>,
        channels: HashMap<String, Vec<String>>,
    }
    let device_meta = (|| -> rusqlite::Result<ProfileDeviceMeta> {
        let names = local_user_names(&db)?;
        let mut enabled = HashMap::new();
        {
            let mut stmt = db.prepare("SELECT id, enabled FROM devices")?;
            for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))? {
                let (id, is_enabled) = row?;
                enabled.insert(id, is_enabled);
            }
        }
        let mut channels = HashMap::<String, Vec<String>>::new();
        {
            let mut stmt =
                db.prepare("SELECT device, channel FROM memberships ORDER BY device, channel")?;
            for row in
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            {
                let (device_id, ch) = row?;
                channels.entry(device_id).or_default().push(ch);
            }
        }
        Ok(ProfileDeviceMeta {
            names,
            enabled,
            channels,
        })
    })();
    let Ok(mut meta) = device_meta else {
        return error_response(503, "Device store is temporarily unavailable.");
    };
    let profiles: Vec<Value> = list
        .into_iter()
        .map(|p| {
            let device_name = meta.names.get(&p.identity).cloned();
            let device_enabled = meta.enabled.get(&p.identity).copied().unwrap_or(false);
            let channels = meta.channels.remove(&p.identity).unwrap_or_default();
            let channel = channels.first().cloned();
            json!({
                "identity": p.identity,
                "name": p.name,
                "deviceName": device_name,
                "deviceEnabled": device_enabled,
                "channel": channel,
                "channels": channels,
                "sha256": p.sha256,
                "sizeBytes": p.size_bytes,
                "fileCount": p.file_count,
                "files": p.files,
            })
        })
        .collect();
    crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
    json_response(200, json!({ "configured": true, "profiles": profiles }))
}

pub(super) fn admin_list_plugins(map: &BrowserMap, actor: &str) -> Response {
    let Some(store) = map.stores.plugins() else {
        crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
        return json_response(200, json!({ "configured": false, "plugins": [] }));
    };
    let Ok(list) = store.list() else {
        return error_response(503, "Plugin store is temporarily unavailable.");
    };
    let plugins: Vec<Value> = list
        .into_iter()
        .map(|p| {
            json!({
                "filename": p.filename,
                "package": p.package,
                "name": p.name,
                "version": p.version,
                "revision": p.revision,
                "channel": p.channel,
                "repository": p.repository,
                "description": p.description,
                "takPrerequisite": p.tak_prerequisite,
                "minSdk": p.min_sdk,
                "hash": p.hash,
                "sizeBytes": p.size_bytes,
                "iconBytes": p.icon_bytes,
                "enabled": true,
            })
        })
        .collect();
    crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
    json_response(200, json!({ "configured": true, "plugins": plugins }))
}

pub(super) fn admin_list_videos(map: &BrowserMap, actor: &str) -> Response {
    let Some(store) = map.stores.videos() else {
        crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
        return json_response(200, json!({ "configured": false, "feeds": [] }));
    };
    match store.list_all() {
        Ok(feeds) => {
            let items: Vec<Value> = feeds.into_iter().map(video_feed_json).collect();
            crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
            json_response(200, json!({ "configured": true, "feeds": items }))
        }
        Err(_) => {
            crate::audit::record("video_store", "unavailable", None, Some(actor));
            error_response(503, "Video feed store is temporarily unavailable.")
        }
    }
}

pub(super) fn admin_upsert_video(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let actor = ctx.actor();
    let fields = match ctx.json_object(&["uid", "alias", "url", "channel", "active"]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let Some(uid) = fields.get("uid").and_then(Value::as_str).map(str::trim) else {
        return error_response(400, "Provide a feed UID.");
    };
    let Some(alias) = fields.get("alias").and_then(Value::as_str).map(str::trim) else {
        return error_response(400, "Provide a feed alias.");
    };
    let Some(url) = fields.get("url").and_then(Value::as_str) else {
        return error_response(400, "Provide a stream URL.");
    };
    let Some(channel) = fields.get("channel").and_then(Value::as_str).map(str::trim) else {
        return error_response(400, "Provide a channel name.");
    };
    let active = match fields.get("active") {
        None => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return error_response(400, "active must be a boolean."),
    };
    let Some(store) = map.stores.videos() else {
        crate::audit::record("operator_video_upsert", "rejected", None, Some(actor));
        return error_response(409, "Video feed catalog is not configured on this server.");
    };
    let input = crate::video::FeedInput {
        uid: uid.to_owned(),
        alias: alias.to_owned(),
        url: url.to_owned(),
        channel: channel.to_owned(),
        active,
    };
    match store.upsert(&input) {
        Ok((feed, created)) => {
            crate::audit::record(
                "operator_video_upsert",
                "committed",
                Some(&device::identity(feed.uid.as_bytes())),
                Some(actor),
            );
            json_response(if created { 201 } else { 200 }, video_feed_json(feed))
        }
        Err(err) => {
            let outcome = match err {
                crate::video::StoreError::Unavailable => "unavailable",
                _ => "rejected",
            };
            crate::audit::record("operator_video_upsert", outcome, None, Some(actor));
            error_response(err.status(), err.message())
        }
    }
}

pub(super) fn admin_set_video_active(
    map: &BrowserMap,
    ctx: &AuthenticatedCtx<'_>,
    raw_uid: &str,
) -> Response {
    let actor = ctx.actor();
    let uid = match percent_decode(raw_uid, false) {
        Ok(uid) => uid,
        Err(resp) => return resp,
    };
    if let Err(msg) = crate::video::validate_uid(&uid) {
        return error_response(400, &msg);
    }
    let fields = match ctx.json_object(&["active"]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let Some(active) = fields.get("active").and_then(Value::as_bool) else {
        return error_response(400, "Provide boolean active.");
    };
    let Some(store) = map.stores.videos() else {
        crate::audit::record("operator_video_active", "rejected", None, Some(actor));
        return error_response(409, "Video feed catalog is not configured on this server.");
    };
    let uid_hash = device::identity(uid.as_bytes());
    match store.set_active(&uid, active) {
        Ok(feed) => {
            crate::audit::record(
                "operator_video_active",
                if active { "enabled" } else { "disabled" },
                Some(&uid_hash),
                Some(actor),
            );
            json_response(200, video_feed_json(feed))
        }
        Err(err) => {
            let outcome = match err {
                crate::video::StoreError::Unavailable => "unavailable",
                _ => "rejected",
            };
            crate::audit::record(
                "operator_video_active",
                outcome,
                Some(&uid_hash),
                Some(actor),
            );
            error_response(err.status(), err.message())
        }
    }
}

pub(super) fn admin_delete_video(
    map: &BrowserMap,
    ctx: &AuthenticatedCtx<'_>,
    raw_uid: &str,
) -> Response {
    let actor = ctx.actor();
    let uid = match percent_decode(raw_uid, false) {
        Ok(uid) => uid,
        Err(resp) => return resp,
    };
    if let Err(msg) = crate::video::validate_uid(&uid) {
        return error_response(400, &msg);
    }
    if let Err(resp) = ctx.optional_empty_json_object() {
        return resp;
    }
    let Some(store) = map.stores.videos() else {
        crate::audit::record("operator_video_delete", "rejected", None, Some(actor));
        return error_response(409, "Video feed catalog is not configured on this server.");
    };
    let uid_hash = device::identity(uid.as_bytes());
    match store.delete(&uid) {
        Ok(true) => {
            crate::audit::record(
                "operator_video_delete",
                "removed",
                Some(&uid_hash),
                Some(actor),
            );
            json_response(200, json!({ "uid": uid, "deleted": true }))
        }
        Ok(false) => {
            crate::audit::record(
                "operator_video_delete",
                "rejected",
                Some(&uid_hash),
                Some(actor),
            );
            error_response(404, "Unknown video feed.")
        }
        Err(err) => {
            crate::audit::record(
                "operator_video_delete",
                "unavailable",
                Some(&uid_hash),
                Some(actor),
            );
            error_response(err.status(), err.message())
        }
    }
}

pub(super) fn admin_history(map: &BrowserMap, actor: &str) -> Response {
    let Some(store) = map.stores.history() else {
        crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
        return json_response(
            200,
            json!({
                "configured": false,
                "recordCount": 0,
                "trackCount": 0,
                "retentionHours": Value::Null,
                "maxRows": crate::history::MAX_HISTORY_ROWS,
                "oldestAt": Value::Null,
                "newestAt": Value::Null,
            }),
        );
    };
    match store.status() {
        Ok(summary) => {
            crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
            json_response(
                200,
                json!({
                    "configured": true,
                    "recordCount": summary.record_count,
                    "trackCount": summary.track_count,
                    "retentionHours": summary.retention_hours,
                    "maxRows": summary.max_rows,
                    "oldestAt": summary.oldest_at_ms.map(crate::shared_point::zulu),
                    "newestAt": summary.newest_at_ms.map(crate::shared_point::zulu),
                }),
            )
        }
        Err(_) => {
            crate::audit::record("history_store", "unavailable", None, Some(actor));
            error_response(503, "Track history store is temporarily unavailable.")
        }
    }
}

pub(super) fn admin_prune_history(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let actor = ctx.actor();
    let fields = if ctx.body().is_empty() {
        serde_json::Map::new()
    } else {
        match ctx.json_object(&["retentionHours"]) {
            Ok(fields) => fields,
            Err(resp) => return resp,
        }
    };
    let retention_hours = match fields.get("retentionHours") {
        None | Some(Value::Null) => None,
        Some(value) => match value
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .and_then(|h| crate::history::validate_retention_hours(h).ok())
        {
            Some(hours) => Some(hours),
            None => {
                crate::audit::record("operator_history_prune", "rejected", None, Some(actor));
                return error_response(
                    400,
                    "retentionHours must be an integer between 1 and 8760.",
                );
            }
        },
    };
    let Some(store) = map.stores.history() else {
        crate::audit::record("operator_history_prune", "rejected", None, Some(actor));
        return error_response(409, "Track history is not configured on this server.");
    };
    match store.prune(retention_hours) {
        Ok(report) => {
            crate::audit::record("operator_history_prune", "committed", None, Some(actor));
            json_response(
                200,
                json!({
                    "prunedCount": report.pruned_count,
                    "remainingCount": report.remaining_count,
                    "retentionHours": report.retention_hours,
                }),
            )
        }
        Err(_) => {
            crate::audit::record("operator_history_prune", "unavailable", None, Some(actor));
            error_response(503, "Track history store is temporarily unavailable.")
        }
    }
}

pub(super) fn admin_list_audit(ctx: &AuthenticatedCtx<'_>) -> Response {
    let actor = ctx.actor();
    let params = match ctx.query_params(&["event", "outcome", "actor", "limit"]) {
        Ok(params) => params,
        Err(resp) => return resp,
    };
    let filter_token = |key: &str| -> Result<Option<&str>, Response> {
        match params.get(key).map(String::as_str) {
            None | Some("") => Ok(None),
            Some(value) if valid_audit_token(value) => Ok(Some(value)),
            Some(_) => Err(error_response(400, "Invalid audit filter value.")),
        }
    };
    let event = match filter_token("event") {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let outcome = match filter_token("outcome") {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let actor_filter = match filter_token("actor") {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let limit = match params.get("limit").map(String::as_str) {
        None | Some("") => DEFAULT_AUDIT_LIMIT,
        Some(raw) => match raw.parse::<usize>() {
            Ok(n) if (1..=MAX_AUDIT_LIMIT).contains(&n) => n,
            _ => {
                return error_response(400, "limit must be an integer between 1 and 200.");
            }
        },
    };
    let snapshot = crate::audit::recent(crate::audit::Filter {
        event,
        outcome,
        actor: actor_filter,
        limit,
    });
    // Emit to stderr for external collectors without pushing into the ring buffer,
    // preventing a self-poll feedback flood while viewing the Audit Log.
    crate::audit::record_stderr_only("operator_audit_read", "allowed", None, Some(actor));
    let entries: Vec<Value> = snapshot
        .entries
        .into_iter()
        .map(|entry| {
            json!({
                "seq": entry.seq,
                "timestampMs": entry.timestamp_ms,
                "event": entry.event,
                "outcome": entry.outcome,
                "actor": entry.actor,
                "identity": entry.identity,
                "session": entry.session,
            })
        })
        .collect();
    json_response(
        200,
        json!({
            "entries": entries,
            "totalBuffered": snapshot.total_buffered,
            "capacity": snapshot.capacity,
        }),
    )
}

pub(super) fn admin_export_audit(ctx: &AuthenticatedCtx<'_>) -> Response {
    let actor = ctx.actor();
    let params = match ctx.query_params(&["format", "event", "outcome", "actor", "limit"]) {
        Ok(params) => params,
        Err(resp) => return resp,
    };
    let format = match params.get("format").map(String::as_str) {
        Some("jsonl") => "jsonl",
        Some("csv") => "csv",
        _ => return error_response(400, "format must be jsonl or csv."),
    };
    let filter_token = |key: &str| -> Result<Option<&str>, Response> {
        match params.get(key).map(String::as_str) {
            None | Some("") => Ok(None),
            Some(value) if valid_audit_token(value) => Ok(Some(value)),
            Some(_) => Err(error_response(400, "Invalid audit filter value.")),
        }
    };
    let event = match filter_token("event") {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let outcome = match filter_token("outcome") {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let actor_filter = match filter_token("actor") {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let limit = match params.get("limit").map(String::as_str) {
        None | Some("") => crate::audit::MAX_RING_ENTRIES,
        Some(raw) => match raw.parse::<usize>() {
            Ok(n) if (1..=crate::audit::MAX_RING_ENTRIES).contains(&n) => n,
            _ => {
                return error_response(400, "limit must be an integer between 1 and 500.");
            }
        },
    };
    let snapshot = crate::audit::recent(crate::audit::Filter {
        event,
        outcome,
        actor: actor_filter,
        limit,
    });
    crate::audit::record_stderr_only("operator_audit_export", "allowed", None, Some(actor));
    if format == "jsonl" {
        let mut body = String::new();
        for entry in &snapshot.entries {
            let ts_ms = i64::try_from(entry.timestamp_ms).unwrap_or(0);
            let line = json!({
                "seq": entry.seq,
                "timestampMs": entry.timestamp_ms,
                "timestamp": crate::shared_point::zulu(ts_ms),
                "event": entry.event,
                "outcome": entry.outcome,
                "actor": entry.actor,
                "identity": entry.identity,
                "session": entry.session,
            });
            body.push_str(&line.to_string());
            body.push('\n');
        }
        Response {
            status: 200,
            content_type: "application/x-ndjson; charset=utf-8",
            body: body.into_bytes(),
            headers: vec![(
                "Content-Disposition",
                "attachment; filename=\"rusty-tak-audit.jsonl\"".into(),
            )],
        }
    } else {
        let mut body =
            String::from("seq,timestamp_ms,timestamp,event,outcome,actor,identity,session\r\n");
        for entry in &snapshot.entries {
            let ts_ms = i64::try_from(entry.timestamp_ms).unwrap_or(0);
            let ts = crate::shared_point::zulu(ts_ms);
            body.push_str(&format!(
                "{},{},{},{},{},{},{},{}\r\n",
                entry.seq,
                entry.timestamp_ms,
                csv_cell(&ts),
                csv_cell(entry.event),
                csv_cell(entry.outcome),
                csv_cell(entry.actor),
                csv_cell(&entry.identity),
                csv_cell(&entry.session),
            ));
        }
        Response {
            status: 200,
            content_type: "text/csv; charset=utf-8",
            body: body.into_bytes(),
            headers: vec![(
                "Content-Disposition",
                "attachment; filename=\"rusty-tak-audit.csv\"".into(),
            )],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_cell_neutralizes_formula_injection_and_escapes_quotes() {
        assert_eq!(csv_cell("plain"), "plain");
        assert_eq!(csv_cell("=cmd|' /C calc'!A0"), "\"'=cmd|' /C calc'!A0\"");
        assert_eq!(csv_cell("+1+1"), "\"'+1+1\"");
        assert_eq!(csv_cell("-1+1"), "\"'-1+1\"");
        assert_eq!(csv_cell("@SUM(1+1)"), "\"'@SUM(1+1)\"");
        assert_eq!(csv_cell("\t=1"), "\"'\t=1\"");
        assert_eq!(csv_cell("\r=1"), "\"'\r=1\"");
        assert_eq!(
            csv_cell("  =HYPERLINK(\"x\")"),
            "\"'  =HYPERLINK(\"\"x\"\")\""
        );
        assert_eq!(csv_cell("a,b\"c"), "\"a,b\"\"c\"");
    }
}
