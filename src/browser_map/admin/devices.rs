//! Admin device registry, bulk operations, and directional channel grant endpoints.
use super::{expiry_status, mode_name, table_exists};
use crate::{
    browser_map::{
        BrowserMap,
        gate::{AuthenticatedCtx, error_response, json_response},
    },
    channel, device,
    https::Response,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{self, Cursor},
};
use time::OffsetDateTime;

const MAX_BULK_DEVICES: usize = 200;

fn parse_device_id_list(fields: &serde_json::Map<String, Value>) -> Result<Vec<String>, Response> {
    let Some(arr) = fields.get("deviceIds").and_then(Value::as_array) else {
        return Err(error_response(
            400,
            "Provide deviceIds as an array of 1-200 device fingerprints.",
        ));
    };
    if arr.is_empty() || arr.len() > MAX_BULK_DEVICES {
        return Err(error_response(
            400,
            "Provide between 1 and 200 device fingerprints.",
        ));
    }
    let mut ids = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(id) = item.as_str() else {
            return Err(error_response(
                400,
                "Every entry in deviceIds must be a SHA-256 fingerprint string.",
            ));
        };
        if !device::valid_id(id) {
            return Err(error_response(
                400,
                "Invalid device fingerprint in deviceIds.",
            ));
        }
        ids.push(id.to_owned());
    }
    Ok(ids)
}

pub(super) fn admin_list_devices(map: &BrowserMap, actor: &str) -> Response {
    let Ok(db) = map.devices().connect(false) else {
        return error_response(503, "Device store is temporarily unavailable.");
    };
    let result = (|| -> rusqlite::Result<Vec<Value>> {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let has_roles = table_exists(&db, "admin_roles")?;
        let has_local_users = table_exists(&db, "local_users")?;
        let has_cert_expiry = table_exists(&db, "device_certificates")?;
        let has_dir_scopes = table_exists(&db, "enrollment_directory_scopes")?
            && table_exists(&db, "enrolled_certificates")?;
        let has_dir_leases = table_exists(&db, "directory_leases")?;

        let mut names = HashMap::<String, String>::new();
        if has_local_users {
            let mut stmt = db.prepare("SELECT device, name FROM local_users")?;
            for row in
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            {
                let (device_id, name) = row?;
                names.insert(device_id, name);
            }
        }

        let mut cert_expiries = HashMap::<String, i64>::new();
        if has_cert_expiry {
            let mut stmt = db.prepare("SELECT device, not_after FROM device_certificates")?;
            for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
                let (device_id, not_after) = row?;
                cert_expiries.insert(device_id, not_after);
            }
        }

        let mut admins = HashSet::<String>::new();
        if has_roles {
            let mut stmt = db.prepare("SELECT device FROM admin_roles")?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                admins.insert(row?);
            }
        }

        let mut directory_ids = HashSet::<String>::new();
        if has_dir_scopes {
            let mut stmt = db.prepare(
                "SELECT c.id FROM enrolled_certificates c JOIN enrollment_directory_scopes s ON c.scope = s.scope",
            )?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                directory_ids.insert(row?);
            }
        }
        if has_dir_leases {
            let mut stmt = db.prepare("SELECT device FROM directory_leases")?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                directory_ids.insert(row?);
            }
        }

        let mut grants_by_device = HashMap::<String, Vec<Value>>::new();
        {
            let mut stmt = db.prepare(
                "SELECT device, channel, send, receive FROM memberships ORDER BY channel",
            )?;
            for row in stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, bool>(3)?,
                ))
            })? {
                let (device_id, ch, send, receive) = row?;
                if let Some(mode) = mode_name(send, receive) {
                    grants_by_device.entry(device_id).or_default().push(json!({
                        "channel": ch,
                        "mode": mode,
                    }));
                }
            }
        }

        let mut stmt = db.prepare("SELECT id, enabled FROM devices ORDER BY id")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut devices = Vec::with_capacity(rows.len());
        for (id, enabled) in rows {
            let name = names.get(&id).cloned();
            let admin = admins.contains(&id);
            let source = if directory_ids.contains(&id) {
                "directory"
            } else {
                "local"
            };
            let grants = grants_by_device.remove(&id).unwrap_or_default();
            let expires_at = cert_expiries.get(&id).copied();
            devices.push(json!({
                "id": id,
                "name": name,
                "enabled": enabled,
                "admin": admin,
                "source": source,
                "expiresAt": expires_at,
                "expiryStatus": expiry_status(expires_at, now),
                "grants": grants,
            }));
        }
        Ok(devices)
    })();

    match result {
        Ok(devices) => {
            crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
            json_response(200, json!({ "actor": actor, "devices": devices }))
        }
        Err(_) => error_response(503, "Device store is temporarily unavailable."),
    }
}

pub(super) fn admin_create_device(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let actor = ctx.actor();
    let fields = match ctx.json_object(&["name", "certificate"]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let Some(name) = fields.get("name").and_then(Value::as_str).map(str::trim) else {
        return error_response(400, "Provide a local user name.");
    };
    let Some(certificate) = fields.get("certificate").and_then(Value::as_str) else {
        return error_response(400, "Provide a PEM certificate.");
    };
    match map.devices().register_local_user(name, certificate) {
        Ok(id) => {
            let now = OffsetDateTime::now_utc().unix_timestamp();
            let expires_at = rustls_pemfile::certs(&mut Cursor::new(certificate))
                .next()
                .and_then(Result::ok)
                .and_then(|c| device::certificate_not_after(c.as_ref()));
            crate::audit::record("operator_device_create", "enabled", Some(&id), Some(actor));
            json_response(
                201,
                json!({
                    "id": id,
                    "name": name,
                    "enabled": true,
                    "admin": false,
                    "source": "local",
                    "expiresAt": expires_at,
                    "expiryStatus": expiry_status(expires_at, now),
                    "grants": [],
                }),
            )
        }
        Err(err) => {
            crate::audit::record("operator_device_create", "rejected", None, Some(actor));
            match err.kind() {
                io::ErrorKind::InvalidInput => error_response(400, &err.to_string()),
                io::ErrorKind::AlreadyExists => error_response(409, &err.to_string()),
                _ => error_response(503, "Device store is temporarily unavailable."),
            }
        }
    }
}

pub(super) fn admin_set_device_status(
    map: &BrowserMap,
    ctx: &AuthenticatedCtx<'_>,
    id: &str,
) -> Response {
    let actor = ctx.actor();
    if !device::valid_id(id) {
        return error_response(400, "Invalid device fingerprint.");
    }
    let fields = match ctx.json_object(&["enabled"]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let Some(enabled) = fields.get("enabled").and_then(Value::as_bool) else {
        return error_response(400, "Provide boolean enabled.");
    };
    match map.devices().set_enabled_guarded(id, enabled, Some(actor)) {
        Ok(()) => {
            map.notify_change();
            crate::audit::record(
                "operator_device_status",
                if enabled { "enabled" } else { "disabled" },
                Some(id),
                Some(actor),
            );
            json_response(200, json!({ "id": id, "enabled": enabled }))
        }
        Err(err) => {
            let outcome = if err.kind() == io::ErrorKind::PermissionDenied {
                "self_disable_refused"
            } else {
                "rejected"
            };
            crate::audit::record("operator_device_status", outcome, Some(id), Some(actor));
            match err.kind() {
                io::ErrorKind::InvalidInput => error_response(400, "Invalid device identity."),
                io::ErrorKind::NotFound => error_response(404, "Unknown device identity."),
                io::ErrorKind::PermissionDenied => error_response(409, &err.to_string()),
                _ => error_response(503, "Device store is temporarily unavailable."),
            }
        }
    }
}

pub(super) fn admin_bulk_device_grants(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let actor = ctx.actor();
    let fields = match ctx.json_object(&["deviceIds", "channel", "access"]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let device_ids = match parse_device_id_list(&fields) {
        Ok(ids) => ids,
        Err(resp) => return resp,
    };
    let Some(channel_name) = fields.get("channel").and_then(Value::as_str).map(str::trim) else {
        return error_response(400, "Provide a channel name.");
    };
    if let Err(err) = channel::validate_name(channel_name) {
        return error_response(400, &err.to_string());
    }
    let Some(access) = fields.get("access").and_then(Value::as_str).map(str::trim) else {
        return error_response(400, "Provide access (send, receive, both, or none).");
    };
    if !matches!(access, "send" | "receive" | "both" | "none") {
        return error_response(400, "access must be send, receive, both, or none.");
    }
    let channel_hash = device::identity(channel_name.as_bytes());
    match channel::bulk_set(map.devices(), channel_name, &device_ids, access) {
        Ok((outcome, updated)) => {
            map.notify_change();
            crate::audit::record(
                "operator_bulk_grants",
                outcome,
                Some(&channel_hash),
                Some(actor),
            );
            json_response(
                200,
                json!({
                    "channel": channel_name,
                    "access": access,
                    "updatedCount": updated.len(),
                    "deviceIds": updated,
                }),
            )
        }
        Err(err) => {
            crate::audit::record(
                "operator_bulk_grants",
                "rejected",
                Some(&channel_hash),
                Some(actor),
            );
            match err.kind() {
                io::ErrorKind::InvalidInput => error_response(400, &err.to_string()),
                io::ErrorKind::NotFound => error_response(404, &err.to_string()),
                io::ErrorKind::PermissionDenied => error_response(409, &err.to_string()),
                _ => error_response(503, "Device store is temporarily unavailable."),
            }
        }
    }
}

pub(super) fn admin_bulk_device_status(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let actor = ctx.actor();
    let fields = match ctx.json_object(&["deviceIds", "enabled"]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let device_ids = match parse_device_id_list(&fields) {
        Ok(ids) => ids,
        Err(resp) => return resp,
    };
    let Some(enabled) = fields.get("enabled").and_then(Value::as_bool) else {
        return error_response(400, "Provide boolean enabled.");
    };
    match map
        .devices()
        .bulk_set_enabled_guarded(&device_ids, enabled, Some(actor))
    {
        Ok(updated) => {
            map.notify_change();
            crate::audit::record(
                "operator_bulk_status",
                if enabled { "enabled" } else { "disabled" },
                None,
                Some(actor),
            );
            json_response(
                200,
                json!({
                    "enabled": enabled,
                    "updatedCount": updated.len(),
                    "deviceIds": updated,
                }),
            )
        }
        Err(err) => {
            let outcome = if err.kind() == io::ErrorKind::PermissionDenied {
                "self_disable_refused"
            } else {
                "rejected"
            };
            crate::audit::record("operator_bulk_status", outcome, None, Some(actor));
            match err.kind() {
                io::ErrorKind::InvalidInput => error_response(400, &err.to_string()),
                io::ErrorKind::NotFound => error_response(404, &err.to_string()),
                io::ErrorKind::PermissionDenied => error_response(409, &err.to_string()),
                _ => error_response(503, "Device store is temporarily unavailable."),
            }
        }
    }
}

pub(super) fn admin_list_channels(map: &BrowserMap, actor: &str) -> Response {
    let Ok(db) = map.devices().connect(false) else {
        return error_response(503, "Device store is temporarily unavailable.");
    };
    let result = (|| -> rusqlite::Result<Vec<Value>> {
        let has_local_users = table_exists(&db, "local_users")?;
        let mut names = HashMap::<String, String>::new();
        if has_local_users {
            let mut stmt = db.prepare("SELECT device, name FROM local_users")?;
            for row in
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            {
                let (device_id, name) = row?;
                names.insert(device_id, name);
            }
        }

        let mut channels = BTreeMap::<String, (usize, usize, Vec<Value>)>::new();
        {
            let mut stmt = db.prepare("SELECT name FROM channels ORDER BY name")?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                channels.insert(row?, (0, 0, Vec::new()));
            }
        }
        {
            let mut stmt = db.prepare(
                "SELECT m.channel, m.device, d.enabled, m.send, m.receive
                 FROM memberships m
                 JOIN devices d ON d.id = m.device
                 ORDER BY m.channel, m.device",
            )?;
            for row in stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, bool>(3)?,
                    r.get::<_, bool>(4)?,
                ))
            })? {
                let (ch, device_id, enabled, send, receive) = row?;
                if let (Some(entry), Some(mode)) = (channels.get_mut(&ch), mode_name(send, receive))
                {
                    if send {
                        entry.0 += 1;
                    }
                    if receive {
                        entry.1 += 1;
                    }
                    let name = names.get(&device_id).cloned();
                    entry.2.push(json!({
                        "id": device_id,
                        "name": name,
                        "enabled": enabled,
                        "mode": mode,
                    }));
                }
            }
        }
        Ok(channels
            .into_iter()
            .map(|(name, (senders, receivers, members))| {
                json!({
                    "name": name,
                    "memberCount": members.len(),
                    "senderCount": senders,
                    "receiverCount": receivers,
                    "members": members,
                })
            })
            .collect())
    })();

    match result {
        Ok(channels) => {
            crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
            json_response(200, json!({ "channels": channels }))
        }
        Err(_) => error_response(503, "Device store is temporarily unavailable."),
    }
}

pub(super) fn admin_create_channel(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let actor = ctx.actor();
    let fields = match ctx.json_object(&["name"]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let Some(name) = fields.get("name").and_then(Value::as_str).map(str::trim) else {
        return error_response(400, "Provide a channel name.");
    };
    match channel::create(map.devices(), name) {
        Ok(true) => {
            crate::audit::record(
                "operator_channel_create",
                "committed",
                Some(&device::identity(name.as_bytes())),
                Some(actor),
            );
            json_response(
                201,
                json!({
                    "name": name,
                    "memberCount": 0,
                    "senderCount": 0,
                    "receiverCount": 0,
                    "members": [],
                }),
            )
        }
        Ok(false) => {
            crate::audit::record("operator_channel_create", "duplicate", None, Some(actor));
            error_response(409, "Channel already exists.")
        }
        Err(err) => {
            crate::audit::record("operator_channel_create", "rejected", None, Some(actor));
            match err.kind() {
                io::ErrorKind::InvalidInput => error_response(400, &err.to_string()),
                _ => error_response(503, "Device store is temporarily unavailable."),
            }
        }
    }
}

pub(super) fn admin_set_channel_grant(
    map: &BrowserMap,
    ctx: &AuthenticatedCtx<'_>,
    name: &str,
) -> Response {
    let actor = ctx.actor();
    if let Err(err) = channel::validate_name(name) {
        return error_response(400, &err.to_string());
    }
    let fields = match ctx.json_object(&["id", "mode"]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let Some(id) = fields.get("id").and_then(Value::as_str) else {
        return error_response(400, "Provide a device fingerprint.");
    };
    if !device::valid_id(id) {
        return error_response(400, "Invalid device fingerprint.");
    }
    let Some(mode) = fields.get("mode").and_then(Value::as_str) else {
        return error_response(
            400,
            "Provide a channel mode (send, receive, both, or none).",
        );
    };
    match channel::set(map.devices(), name, id, mode) {
        Ok(outcome) => {
            map.notify_change();
            crate::audit::record("operator_channel_grant", outcome, Some(id), Some(actor));
            json_response(200, json!({ "channel": name, "id": id, "mode": mode }))
        }
        Err(err) => {
            crate::audit::record("operator_channel_grant", "rejected", Some(id), Some(actor));
            match err.kind() {
                io::ErrorKind::InvalidInput => error_response(400, &err.to_string()),
                io::ErrorKind::NotFound => error_response(404, &err.to_string()),
                io::ErrorKind::PermissionDenied => error_response(409, &err.to_string()),
                _ => error_response(503, "Device store is temporarily unavailable."),
            }
        }
    }
}
