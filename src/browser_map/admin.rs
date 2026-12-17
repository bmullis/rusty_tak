//! Authenticated Operator Admin Console API under `/map/api/admin/*`.
//!
//! Every route requires mTLS client certificate authentication, an enabled device,
//! and an explicit CLI-granted SQLite `admin_roles` entry. Mutating routes enforce
//! same-origin `Origin` and `Content-Type: application/json`. Secrets and PEM
//! material are never logged.
use super::BrowserMap;
use crate::{
    channel, device, enrollment,
    https::{Request, Response},
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io,
};
use time::OffsetDateTime;

const MIN_ENROLLMENT_TTL_SECS: i64 = 60;
const MAX_ENROLLMENT_TTL_SECS: i64 = 365 * 86_400;
const DEFAULT_ENROLLMENT_TTL_SECS: i64 = 90 * 86_400;

fn json_response(status: u16, body: Value) -> Response {
    Response {
        status,
        content_type: "application/json",
        body: body.to_string().into_bytes(),
        headers: vec![],
    }
}

fn error_response(status: u16, message: &str) -> Response {
    json_response(status, json!({ "error": message }))
}

fn parse_json_object(
    body: &[u8],
    allowed: &[&str],
) -> Result<serde_json::Map<String, Value>, Response> {
    let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(body) else {
        return Err(error_response(400, "Send a JSON object."));
    };
    if fields.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err(error_response(400, "Unexpected field."));
    }
    Ok(fields)
}

fn table_exists(db: &Connection, name: &str) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |r| r.get(0),
    )
}

fn mode_name(send: bool, receive: bool) -> Option<&'static str> {
    match (send, receive) {
        (true, true) => Some("both"),
        (true, false) => Some("send"),
        (false, true) => Some("receive"),
        (false, false) => None,
    }
}

fn same_origin_json(request: &Request) -> bool {
    let same_origin = request
        .header("host")
        .zip(request.header("origin"))
        .is_some_and(|(host, origin)| origin.strip_prefix("https://") == Some(host));
    let json_body = request
        .header("content-type")
        .and_then(|t| t.split(';').next())
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"));
    same_origin && json_body
}

impl BrowserMap {
    pub(super) fn handle_admin(&self, request: &Request, target: &str, actor: &str) -> Response {
        match self.devices.is_admin(actor) {
            Ok(true) => {}
            Ok(false) => {
                crate::audit::record("operator_access", "forbidden", Some(actor), Some(actor));
                return error_response(403, "Administrator access is required.");
            }
            Err(_) => {
                crate::audit::record("operator_access", "unavailable", Some(actor), Some(actor));
                return error_response(503, "Rusty TAK authorization is temporarily unavailable.");
            }
        }
        if request.method != "GET" && !same_origin_json(request) {
            crate::audit::record("operator_request", "csrf_rejected", None, Some(actor));
            return error_response(403, "Cross-origin request refused.");
        }
        if target == "/map/api/admin/status" {
            return if request.method == "GET" {
                self.admin_status(actor)
            } else {
                Response::empty(405)
            };
        }
        if target == "/map/api/admin/devices" {
            return match request.method.as_str() {
                "GET" => self.admin_list_devices(actor),
                "POST" => self.admin_create_device(request, actor),
                _ => Response::empty(405),
            };
        }
        if let Some(id) = target
            .strip_prefix("/map/api/admin/devices/")
            .and_then(|rest| rest.strip_suffix("/status"))
            && !id.contains('/')
        {
            return if request.method == "POST" {
                self.admin_set_device_status(request, id, actor)
            } else {
                Response::empty(405)
            };
        }
        if target == "/map/api/admin/channels" {
            return match request.method.as_str() {
                "GET" => self.admin_list_channels(actor),
                "POST" => self.admin_create_channel(request, actor),
                _ => Response::empty(405),
            };
        }
        if let Some(name) = target
            .strip_prefix("/map/api/admin/channels/")
            .and_then(|rest| rest.strip_suffix("/grants"))
            && !name.contains('/')
        {
            return if request.method == "PUT" {
                self.admin_set_channel_grant(request, name, actor)
            } else {
                Response::empty(405)
            };
        }
        if target == "/map/api/admin/enrollments" {
            return match request.method.as_str() {
                "GET" => self.admin_list_enrollments(actor),
                "POST" => self.admin_create_enrollment(request, actor),
                _ => Response::empty(405),
            };
        }
        if let Some(name) = target
            .strip_prefix("/map/api/admin/enrollments/")
            .and_then(|rest| rest.strip_suffix("/disable"))
            && !name.contains('/')
        {
            return if request.method == "POST" {
                self.admin_disable_enrollment(request, name, actor)
            } else {
                Response::empty(405)
            };
        }
        error_response(404, "Not found.")
    }

    fn admin_status(&self, actor: &str) -> Response {
        let Ok(mut db) = self.devices.connect(false) else {
            return error_response(503, "Device store is temporarily unavailable.");
        };
        let counts = (|| -> rusqlite::Result<Value> {
            let tx = db.transaction()?;
            let total_devices: i64 =
                tx.query_row("SELECT COUNT(*) FROM devices", [], |r| r.get(0))?;
            let enabled_devices: i64 =
                tx.query_row("SELECT COUNT(*) FROM devices WHERE enabled = 1", [], |r| {
                    r.get(0)
                })?;
            let admin_count: i64 = if table_exists(&tx, "admin_roles")? {
                tx.query_row(
                    "SELECT COUNT(*) FROM admin_roles a JOIN devices d ON d.id = a.device WHERE d.enabled = 1",
                    [],
                    |r| r.get(0),
                )?
            } else {
                0
            };
            let total_channels: i64 =
                tx.query_row("SELECT COUNT(*) FROM channels", [], |r| r.get(0))?;
            let total_memberships: i64 =
                tx.query_row("SELECT COUNT(*) FROM memberships", [], |r| r.get(0))?;
            let (total_enrollments, active_enrollments, disabled_enrollments, expired_enrollments) =
                if table_exists(&tx, "enrollment_scopes")? {
                    let now = OffsetDateTime::now_utc().unix_timestamp();
                    let total: i64 =
                        tx.query_row("SELECT COUNT(*) FROM enrollment_scopes", [], |r| r.get(0))?;
                    let active: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM enrollment_scopes WHERE enabled = 1 AND expires > ?1",
                        [now],
                        |r| r.get(0),
                    )?;
                    let disabled: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM enrollment_scopes WHERE enabled = 0",
                        [],
                        |r| r.get(0),
                    )?;
                    let expired: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM enrollment_scopes WHERE enabled = 1 AND expires <= ?1",
                        [now],
                        |r| r.get(0),
                    )?;
                    (total, active, disabled, expired)
                } else {
                    (0, 0, 0, 0)
                };
            Ok(json!({
                "devices": {
                    "total": total_devices,
                    "enabled": enabled_devices,
                    "disabled": total_devices - enabled_devices,
                    "admins": admin_count,
                },
                "channels": {
                    "total": total_channels,
                    "memberships": total_memberships,
                },
                "enrollments": {
                    "total": total_enrollments,
                    "active": active_enrollments,
                    "disabled": disabled_enrollments,
                    "expired": expired_enrollments,
                }
            }))
        })();
        let Ok(counts) = counts else {
            return error_response(503, "Device store is temporarily unavailable.");
        };
        let snap = self.monitor.snapshot();
        crate::audit::record("operator_read", "allowed", None, Some(actor));
        json_response(
            200,
            json!({
                "ready": snap.ready,
                "connectionLimit": snap.connection_limit,
                "connections": snap.connections,
                "sessions": snap.sessions,
                "accepted": snap.accepted,
                "closed": snap.closed,
                "capacityRejected": snap.capacity_rejected,
                "authenticationRejected": snap.authentication_rejected,
                "authorizationRejected": snap.authorization_rejected,
                "deliveries": snap.deliveries,
                "delivered": snap.delivered,
                "dropped": snap.dropped,
                "pending": snap.pending,
                "actor": actor,
                "counts": counts,
            }),
        )
    }

    fn admin_list_devices(&self, actor: &str) -> Response {
        let Ok(db) = self.devices.connect(false) else {
            return error_response(503, "Device store is temporarily unavailable.");
        };
        let result = (|| -> rusqlite::Result<Vec<Value>> {
            let has_roles = table_exists(&db, "admin_roles")?;
            let has_local_users = table_exists(&db, "local_users")?;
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
                devices.push(json!({
                    "id": id,
                    "name": name,
                    "enabled": enabled,
                    "admin": admin,
                    "source": source,
                    "grants": grants,
                }));
            }
            Ok(devices)
        })();

        match result {
            Ok(devices) => {
                crate::audit::record("operator_read", "allowed", None, Some(actor));
                json_response(200, json!({ "actor": actor, "devices": devices }))
            }
            Err(_) => error_response(503, "Device store is temporarily unavailable."),
        }
    }

    fn admin_create_device(&self, request: &Request, actor: &str) -> Response {
        let fields = match parse_json_object(&request.body, &["name", "certificate"]) {
            Ok(fields) => fields,
            Err(resp) => return resp,
        };
        let Some(name) = fields.get("name").and_then(Value::as_str).map(str::trim) else {
            return error_response(400, "Provide a local user name.");
        };
        let Some(certificate) = fields.get("certificate").and_then(Value::as_str) else {
            return error_response(400, "Provide a PEM certificate.");
        };
        match self.devices.register_local_user(name, certificate) {
            Ok(id) => {
                crate::audit::record("operator_device_create", "enabled", Some(&id), Some(actor));
                json_response(
                    201,
                    json!({
                        "id": id,
                        "name": name,
                        "enabled": true,
                        "admin": false,
                        "source": "local",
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

    fn admin_set_device_status(&self, request: &Request, id: &str, actor: &str) -> Response {
        if !device::valid_id(id) {
            return error_response(400, "Invalid device fingerprint.");
        }
        let fields = match parse_json_object(&request.body, &["enabled"]) {
            Ok(fields) => fields,
            Err(resp) => return resp,
        };
        let Some(enabled) = fields.get("enabled").and_then(Value::as_bool) else {
            return error_response(400, "Provide boolean enabled.");
        };
        match self.devices.set_enabled_guarded(id, enabled, Some(actor)) {
            Ok(()) => {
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

    fn admin_list_channels(&self, actor: &str) -> Response {
        let Ok(db) = self.devices.connect(false) else {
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
                    if let (Some(entry), Some(mode)) =
                        (channels.get_mut(&ch), mode_name(send, receive))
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
                crate::audit::record("operator_read", "allowed", None, Some(actor));
                json_response(200, json!({ "channels": channels }))
            }
            Err(_) => error_response(503, "Device store is temporarily unavailable."),
        }
    }

    fn admin_create_channel(&self, request: &Request, actor: &str) -> Response {
        let fields = match parse_json_object(&request.body, &["name"]) {
            Ok(fields) => fields,
            Err(resp) => return resp,
        };
        let Some(name) = fields.get("name").and_then(Value::as_str).map(str::trim) else {
            return error_response(400, "Provide a channel name.");
        };
        match channel::create(&self.devices, name) {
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

    fn admin_set_channel_grant(&self, request: &Request, name: &str, actor: &str) -> Response {
        if let Err(err) = channel::validate_name(name) {
            return error_response(400, &err.to_string());
        }
        let fields = match parse_json_object(&request.body, &["id", "mode"]) {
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
        match channel::set(&self.devices, name, id, mode) {
            Ok(outcome) => {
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

    fn admin_list_enrollments(&self, actor: &str) -> Response {
        let Ok(db) = self.devices.connect(false) else {
            return error_response(503, "Device store is temporarily unavailable.");
        };
        let result = (|| -> rusqlite::Result<Vec<Value>> {
            if !table_exists(&db, "enrollment_scopes")? {
                return Ok(Vec::new());
            }
            let has_dir = table_exists(&db, "enrollment_directory_scopes")?;
            let has_certs = table_exists(&db, "enrolled_certificates")?;
            let mut dir_scopes = HashSet::<String>::new();
            if has_dir {
                let mut stmt = db.prepare("SELECT scope FROM enrollment_directory_scopes")?;
                for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                    dir_scopes.insert(row?);
                }
            }
            let mut issued_counts = HashMap::<String, i64>::new();
            let mut scope_channels = HashMap::<String, Vec<String>>::new();
            if has_certs {
                let mut stmt =
                    db.prepare("SELECT scope, COUNT(*) FROM enrolled_certificates GROUP BY scope")?;
                for row in
                    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                {
                    let (scope, count) = row?;
                    issued_counts.insert(scope, count);
                }
                let mut stmt = db.prepare(
                    "SELECT DISTINCT c.scope, m.channel
                     FROM enrolled_certificates c
                     JOIN memberships m ON m.device = c.id
                     ORDER BY c.scope, m.channel",
                )?;
                for row in
                    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                {
                    let (scope, ch) = row?;
                    scope_channels.entry(scope).or_default().push(ch);
                }
            }
            let now = OffsetDateTime::now_utc().unix_timestamp();
            let mut stmt = db.prepare(
                "SELECT name, uid, expires, enabled FROM enrollment_scopes ORDER BY name",
            )?;
            let mut enrollments = Vec::new();
            for row in stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, bool>(3)?,
                ))
            })? {
                let (name, uid, expires, enabled) = row?;
                let directory = dir_scopes.contains(&name);
                let issued_count = issued_counts.get(&name).copied().unwrap_or(0);
                let channels = scope_channels.remove(&name).unwrap_or_default();
                enrollments.push(json!({
                    "name": name,
                    "uid": uid,
                    "expiresAt": expires,
                    "enabled": enabled,
                    "expired": expires <= now,
                    "directory": directory,
                    "issuedCount": issued_count,
                    "channels": channels,
                }));
            }
            Ok(enrollments)
        })();

        match result {
            Ok(enrollments) => {
                crate::audit::record("operator_read", "allowed", None, Some(actor));
                json_response(200, json!({ "enrollments": enrollments }))
            }
            Err(_) => error_response(503, "Device store is temporarily unavailable."),
        }
    }

    fn admin_create_enrollment(&self, request: &Request, actor: &str) -> Response {
        let fields =
            match parse_json_object(&request.body, &["name", "uid", "ttlSeconds", "expiresAt"]) {
                Ok(fields) => fields,
                Err(resp) => return resp,
            };
        let Some(name) = fields.get("name").and_then(Value::as_str).map(str::trim) else {
            return error_response(400, "Provide an enrollment grant name.");
        };
        if !enrollment::valid(name) {
            return error_response(
                400,
                "Grant name must be 1-128 ASCII letters, digits, dots, underscores or hyphens.",
            );
        }
        let uid = match fields.get("uid") {
            None | Some(Value::Null) => name,
            Some(Value::String(raw)) if raw.trim().is_empty() => name,
            Some(Value::String(raw)) => raw.trim(),
            _ => return error_response(400, "Client UID must be a string."),
        };
        if !enrollment::valid(uid) {
            return error_response(
                400,
                "Client UID must be 1-128 ASCII letters, digits, dots, underscores or hyphens.",
            );
        }
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let has_ttl = fields.get("ttlSeconds").is_some_and(|v| !v.is_null());
        let has_expires = fields.get("expiresAt").is_some_and(|v| !v.is_null());
        if has_ttl && has_expires {
            return error_response(400, "Provide either ttlSeconds or expiresAt, not both.");
        }
        let expires = if has_ttl {
            let Some(ttl) = fields.get("ttlSeconds").and_then(Value::as_i64) else {
                return error_response(400, "ttlSeconds must be an integer.");
            };
            if !(MIN_ENROLLMENT_TTL_SECS..=MAX_ENROLLMENT_TTL_SECS).contains(&ttl) {
                return error_response(
                    400,
                    "Enrollment lifetime must be between 60 seconds and 365 days.",
                );
            }
            now.saturating_add(ttl)
        } else if has_expires {
            let Some(exp) = fields.get("expiresAt").and_then(Value::as_i64) else {
                return error_response(400, "expiresAt must be a unix timestamp in seconds.");
            };
            let ttl = exp.saturating_sub(now);
            if !(MIN_ENROLLMENT_TTL_SECS..=MAX_ENROLLMENT_TTL_SECS).contains(&ttl) {
                return error_response(
                    400,
                    "Enrollment expiry must be between 60 seconds and 365 days from now.",
                );
            }
            exp
        } else {
            now.saturating_add(DEFAULT_ENROLLMENT_TTL_SECS)
        };
        let Ok(secret) = enrollment::generate_secret() else {
            return error_response(500, "Could not generate enrollment secret.");
        };
        match enrollment::create_local_grant(&self.devices, name, uid, &secret, expires) {
            Ok(()) => {
                crate::audit::record(
                    "operator_enrollment_grant",
                    "granted",
                    Some(&device::identity(name.as_bytes())),
                    Some(actor),
                );
                // The one-time secret is returned ONLY here in the 201 response,
                // never persisted in plaintext, never returned in GET responses,
                // and never written to logs.
                json_response(
                    201,
                    json!({
                        "name": name,
                        "uid": uid,
                        "expiresAt": expires,
                        "enabled": true,
                        "expired": false,
                        "directory": false,
                        "issuedCount": 0,
                        "channels": [],
                        "secret": secret,
                    }),
                )
            }
            Err(err) => {
                crate::audit::record("operator_enrollment_grant", "rejected", None, Some(actor));
                match err.kind() {
                    io::ErrorKind::InvalidInput => error_response(400, &err.to_string()),
                    io::ErrorKind::AlreadyExists => error_response(409, &err.to_string()),
                    _ => error_response(503, "Device store is temporarily unavailable."),
                }
            }
        }
    }

    fn admin_disable_enrollment(&self, request: &Request, name: &str, actor: &str) -> Response {
        if !enrollment::valid(name) {
            return error_response(400, "Invalid enrollment grant name.");
        }
        if !request.body.is_empty()
            && let Err(resp) = parse_json_object(&request.body, &[])
        {
            return resp;
        }
        match enrollment::disable_scope(&self.devices, name, Some(actor)) {
            Ok(()) => {
                crate::audit::record(
                    "operator_enrollment_disable",
                    "disabled",
                    Some(&device::identity(name.as_bytes())),
                    Some(actor),
                );
                json_response(200, json!({ "name": name, "enabled": false }))
            }
            Err(err) => {
                crate::audit::record(
                    "operator_enrollment_disable",
                    "rejected",
                    Some(&device::identity(name.as_bytes())),
                    Some(actor),
                );
                match err.kind() {
                    io::ErrorKind::InvalidInput => error_response(400, &err.to_string()),
                    io::ErrorKind::NotFound => error_response(404, "Unknown enrollment grant."),
                    io::ErrorKind::PermissionDenied => error_response(409, &err.to_string()),
                    _ => error_response(503, "Device store is temporarily unavailable."),
                }
            }
        }
    }
}
