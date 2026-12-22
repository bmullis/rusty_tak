//! Admin enrollment grants, channel templates, batch onboarding, and ATAK onboarding ZIP packages.
use super::{expiry_status, table_exists};
use crate::{
    browser_map::{
        BrowserMap,
        gate::{AuthenticatedCtx, error_response, json_response, percent_decode},
    },
    channel, device, enrollment,
    https::Response,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    io::{self, Cursor, Write},
};
use time::OffsetDateTime;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const MIN_ENROLLMENT_TTL_SECS: i64 = 60;
const MAX_ENROLLMENT_TTL_SECS: i64 = 365 * 86_400;
const DEFAULT_ENROLLMENT_TTL_SECS: i64 = 90 * 86_400;
const MAX_BATCH_ENROLLMENTS: usize = 50;

fn valid_onboarding_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    if host.starts_with('[') && host.ends_with(']') {
        let inner = &host[1..host.len() - 1];
        return !inner.is_empty() && inner.bytes().all(|b| b.is_ascii_hexdigit() || b == b':');
    }
    host.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        && !host.starts_with('.')
        && !host.ends_with('.')
        && !host.contains("..")
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn parse_channel_specs(value: &Value) -> Result<Vec<enrollment::ChannelGrantSpec>, Response> {
    let Some(arr) = value.as_array() else {
        return Err(error_response(
            400,
            "channels must be an array of { channel, access } objects.",
        ));
    };
    let mut specs = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(obj) = entry.as_object() else {
            return Err(error_response(
                400,
                "Each channel entry must be a JSON object.",
            ));
        };
        if obj
            .keys()
            .any(|k| !matches!(k.as_str(), "channel" | "access"))
        {
            return Err(error_response(400, "Unexpected field in channel entry."));
        }
        let Some(ch) = obj.get("channel").and_then(Value::as_str).map(str::trim) else {
            return Err(error_response(
                400,
                "Provide a channel name for each channel entry.",
            ));
        };
        let Some(access) = obj.get("access").and_then(Value::as_str).map(str::trim) else {
            return Err(error_response(
                400,
                "Provide access (send, receive, or both) for each channel entry.",
            ));
        };
        specs.push(enrollment::ChannelGrantSpec {
            channel: ch.to_owned(),
            access: access.to_owned(),
        });
    }
    Ok(specs)
}

fn parse_enrollment_expiry(
    fields: &serde_json::Map<String, Value>,
    now: i64,
) -> Result<i64, Response> {
    let has_ttl = fields.get("ttlSeconds").is_some_and(|v| !v.is_null());
    let has_expires = fields.get("expiresAt").is_some_and(|v| !v.is_null());
    if has_ttl && has_expires {
        return Err(error_response(
            400,
            "Provide either ttlSeconds or expiresAt, not both.",
        ));
    }
    if has_ttl {
        let Some(ttl) = fields.get("ttlSeconds").and_then(Value::as_i64) else {
            return Err(error_response(400, "ttlSeconds must be an integer."));
        };
        if !(MIN_ENROLLMENT_TTL_SECS..=MAX_ENROLLMENT_TTL_SECS).contains(&ttl) {
            return Err(error_response(
                400,
                "Enrollment lifetime must be between 60 seconds and 365 days.",
            ));
        }
        Ok(now.saturating_add(ttl))
    } else if has_expires {
        let Some(exp) = fields.get("expiresAt").and_then(Value::as_i64) else {
            return Err(error_response(
                400,
                "expiresAt must be a unix timestamp in seconds.",
            ));
        };
        let ttl = exp.saturating_sub(now);
        if !(MIN_ENROLLMENT_TTL_SECS..=MAX_ENROLLMENT_TTL_SECS).contains(&ttl) {
            return Err(error_response(
                400,
                "Enrollment expiry must be between 60 seconds and 365 days from now.",
            ));
        }
        Ok(exp)
    } else {
        Ok(now.saturating_add(DEFAULT_ENROLLMENT_TTL_SECS))
    }
}

fn build_onboarding_zip(
    name: &str,
    host: &str,
    port: u16,
    enrollment_port: u16,
    ca_pem: &[u8],
) -> io::Result<Vec<u8>> {
    let escaped_name = xml_escape(name);
    let escaped_host = xml_escape(host);
    let uid = format!("rusty-tak-onboarding-{}", device::identity(name.as_bytes()));
    let manifest = format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<MissionPackageManifest version=\"2\">\n",
            "  <Configuration>\n",
            "    <Parameter name=\"uid\" value=\"{uid}\"/>\n",
            "    <Parameter name=\"name\" value=\"Rusty TAK Onboarding ({name})\"/>\n",
            "    <Parameter name=\"onReceiveDelete\" value=\"true\"/>\n",
            "  </Configuration>\n",
            "  <Contents>\n",
            "    <Content ignore=\"false\" zipEntry=\"certs/truststore-ca.pem\"/>\n",
            "    <Content ignore=\"false\" zipEntry=\"prefs/rusty-tak.pref\"/>\n",
            "  </Contents>\n",
            "</MissionPackageManifest>\n"
        ),
        uid = uid,
        name = escaped_name
    );
    let pref = format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<preferences>\n",
            "  <preference version=\"1\" name=\"cot_streams\">\n",
            "    <entry key=\"count\" class=\"class java.lang.Integer\">1</entry>\n",
            "    <entry key=\"description0\" class=\"class java.lang.String\">Rusty TAK ({name})</entry>\n",
            "    <entry key=\"enabled0\" class=\"class java.lang.Boolean\">true</entry>\n",
            "    <entry key=\"connectString0\" class=\"class java.lang.String\">{host}:{port}:ssl</entry>\n",
            "    <entry key=\"caLocation0\" class=\"class java.lang.String\">cert/truststore-ca.pem</entry>\n",
            "    <entry key=\"enrollForCertificateWithTrust0\" class=\"class java.lang.Boolean\">true</entry>\n",
            "    <entry key=\"useAuth0\" class=\"class java.lang.Boolean\">true</entry>\n",
            "  </preference>\n",
            "  <preference version=\"1\" name=\"com.atakmap.app_preferences\">\n",
            "    <entry key=\"displayServerConnectionWidget\" class=\"class java.lang.Boolean\">true</entry>\n",
            "    <entry key=\"caLocation\" class=\"class java.lang.String\">cert/truststore-ca.pem</entry>\n",
            "    <entry key=\"enrollmentPort\" class=\"class java.lang.Integer\">{enrollment_port}</entry>\n",
            "  </preference>\n",
            "</preferences>\n"
        ),
        name = escaped_name,
        host = escaped_host,
        port = port,
        enrollment_port = enrollment_port
    );

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        writer
            .start_file("MANIFEST/manifest.xml", options)
            .map_err(io::Error::other)?;
        writer.write_all(manifest.as_bytes())?;
        writer
            .start_file("certs/truststore-ca.pem", options)
            .map_err(io::Error::other)?;
        writer.write_all(ca_pem)?;
        writer
            .start_file("prefs/rusty-tak.pref", options)
            .map_err(io::Error::other)?;
        writer.write_all(pref.as_bytes())?;
        writer.finish().map_err(io::Error::other)?;
    }
    Ok(cursor.into_inner())
}

pub(super) fn admin_list_enrollments(map: &BrowserMap, actor: &str) -> Response {
    let Ok(db) = map.devices().connect(false) else {
        return error_response(503, "Device store is temporarily unavailable.");
    };
    let result = (|| -> rusqlite::Result<Vec<Value>> {
        if !table_exists(&db, "enrollment_scopes")? {
            return Ok(Vec::new());
        }
        let has_dir = table_exists(&db, "enrollment_directory_scopes")?;
        let has_certs = table_exists(&db, "enrolled_certificates")?;
        let has_scope_channels = table_exists(&db, "enrollment_scope_channels")?;
        let mut dir_scopes = HashSet::<String>::new();
        if has_dir {
            let mut stmt = db.prepare("SELECT scope FROM enrollment_directory_scopes")?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                dir_scopes.insert(row?);
            }
        }
        let mut issued_counts = HashMap::<String, i64>::new();
        let mut scope_channels = HashMap::<String, BTreeSet<String>>::new();
        if has_scope_channels {
            let mut stmt = db.prepare(
                "SELECT scope, channel FROM enrollment_scope_channels ORDER BY scope, channel",
            )?;
            for row in
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            {
                let (scope, ch) = row?;
                scope_channels.entry(scope).or_default().insert(ch);
            }
        }
        if has_certs {
            let mut stmt =
                db.prepare("SELECT scope, COUNT(*) FROM enrolled_certificates GROUP BY scope")?;
            for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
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
                scope_channels.entry(scope).or_default().insert(ch);
            }
        }
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let mut stmt =
            db.prepare("SELECT name, uid, expires, enabled FROM enrollment_scopes ORDER BY name")?;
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
            let channels: Vec<String> = scope_channels
                .remove(&name)
                .map(|set| set.into_iter().collect())
                .unwrap_or_default();
            enrollments.push(json!({
                "name": name,
                "uid": uid,
                "expiresAt": expires,
                "expiryStatus": expiry_status(Some(expires), now),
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
            crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
            json_response(200, json!({ "enrollments": enrollments }))
        }
        Err(_) => error_response(503, "Device store is temporarily unavailable."),
    }
}

pub(super) fn admin_create_enrollment(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let actor = ctx.actor();
    let fields = match ctx.json_object(&["name", "uid", "ttlSeconds", "expiresAt"]) {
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
    let expires = match parse_enrollment_expiry(&fields, now) {
        Ok(exp) => exp,
        Err(resp) => return resp,
    };
    let Ok(secret) = enrollment::generate_secret() else {
        return error_response(500, "Could not generate enrollment secret.");
    };
    match enrollment::create_local_grant(map.devices(), name, uid, &secret, expires) {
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
                    "expiryStatus": expiry_status(Some(expires), now),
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

pub(super) fn admin_list_enrollment_templates(map: &BrowserMap, actor: &str) -> Response {
    match enrollment::list_templates(map.devices()) {
        Ok(templates) => {
            let items: Vec<Value> = templates
                .into_iter()
                .map(|tpl| {
                    let channels: Vec<Value> = tpl
                        .channels
                        .into_iter()
                        .map(|c| json!({ "channel": c.channel, "access": c.access }))
                        .collect();
                    json!({
                        "name": tpl.name,
                        "createdAt": tpl.created_at,
                        "channels": channels,
                    })
                })
                .collect();
            crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
            json_response(200, json!({ "templates": items }))
        }
        Err(_) => error_response(503, "Device store is temporarily unavailable."),
    }
}

pub(super) fn admin_create_enrollment_template(
    map: &BrowserMap,
    ctx: &AuthenticatedCtx<'_>,
) -> Response {
    let actor = ctx.actor();
    let fields = match ctx.json_object(&["name", "channels"]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let Some(name) = fields.get("name").and_then(Value::as_str).map(str::trim) else {
        return error_response(400, "Provide a template name.");
    };
    if let Err(err) = channel::validate_name(name) {
        return error_response(400, &err.to_string());
    }
    let Some(channels_val) = fields.get("channels") else {
        return error_response(400, "Provide a non-empty channels array.");
    };
    let channels = match parse_channel_specs(channels_val) {
        Ok(specs) => specs,
        Err(resp) => return resp,
    };
    match enrollment::create_template(map.devices(), name, &channels) {
        Ok(tpl) => {
            crate::audit::record(
                "operator_enrollment_template",
                "created",
                Some(&device::identity(tpl.name.as_bytes())),
                Some(actor),
            );
            let out_channels: Vec<Value> = tpl
                .channels
                .into_iter()
                .map(|c| json!({ "channel": c.channel, "access": c.access }))
                .collect();
            json_response(
                201,
                json!({
                    "name": tpl.name,
                    "createdAt": tpl.created_at,
                    "channels": out_channels,
                }),
            )
        }
        Err(err) => {
            crate::audit::record(
                "operator_enrollment_template",
                "rejected",
                None,
                Some(actor),
            );
            match err.kind() {
                io::ErrorKind::InvalidInput => error_response(400, &err.to_string()),
                io::ErrorKind::NotFound => error_response(404, &err.to_string()),
                io::ErrorKind::AlreadyExists => error_response(409, &err.to_string()),
                _ => error_response(503, "Device store is temporarily unavailable."),
            }
        }
    }
}

pub(super) fn admin_delete_enrollment_template(
    map: &BrowserMap,
    ctx: &AuthenticatedCtx<'_>,
    raw_name: &str,
) -> Response {
    let actor = ctx.actor();
    let name = match percent_decode(raw_name, false) {
        Ok(name) => name,
        Err(resp) => return resp,
    };
    if let Err(err) = channel::validate_name(&name) {
        return error_response(400, &err.to_string());
    }
    if let Err(resp) = ctx.optional_empty_json_object() {
        return resp;
    }
    let hash = device::identity(name.as_bytes());
    match enrollment::delete_template(map.devices(), &name) {
        Ok(()) => {
            crate::audit::record(
                "operator_enrollment_template",
                "deleted",
                Some(&hash),
                Some(actor),
            );
            json_response(200, json!({ "name": name, "deleted": true }))
        }
        Err(err) => {
            crate::audit::record(
                "operator_enrollment_template",
                "rejected",
                Some(&hash),
                Some(actor),
            );
            match err.kind() {
                io::ErrorKind::InvalidInput => error_response(400, &err.to_string()),
                io::ErrorKind::NotFound => error_response(404, &err.to_string()),
                _ => error_response(503, "Device store is temporarily unavailable."),
            }
        }
    }
}

pub(super) fn admin_create_enrollment_batch(
    map: &BrowserMap,
    ctx: &AuthenticatedCtx<'_>,
) -> Response {
    let actor = ctx.actor();
    let fields = match ctx.json_object(&["grants", "channels", "templateName"]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let Some(grants_arr) = fields.get("grants").and_then(Value::as_array) else {
        return error_response(
            400,
            "Provide grants as an array of 1-50 enrollment entries.",
        );
    };
    if grants_arr.is_empty() || grants_arr.len() > MAX_BATCH_ENROLLMENTS {
        return error_response(400, "Provide between 1 and 50 enrollment grants per batch.");
    }
    let template_name = match fields.get("templateName") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) if raw.trim().is_empty() => None,
        Some(Value::String(raw)) => Some(raw.trim()),
        _ => return error_response(400, "templateName must be a string."),
    };
    let explicit_channels = match fields.get("channels") {
        None | Some(Value::Null) => Vec::new(),
        Some(val) => match parse_channel_specs(val) {
            Ok(specs) => specs,
            Err(resp) => return resp,
        },
    };
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let mut inputs = Vec::with_capacity(grants_arr.len());
    for entry in grants_arr {
        let Some(obj) = entry.as_object() else {
            return error_response(400, "Each grant entry must be a JSON object.");
        };
        if obj
            .keys()
            .any(|k| !matches!(k.as_str(), "name" | "uid" | "ttlSeconds" | "expiresAt"))
        {
            return error_response(400, "Unexpected field in grant entry.");
        }
        let Some(name) = obj.get("name").and_then(Value::as_str).map(str::trim) else {
            return error_response(400, "Provide a name for every grant entry.");
        };
        if !enrollment::valid(name) {
            return error_response(
                400,
                "Grant name must be 1-128 ASCII letters, digits, dots, underscores or hyphens.",
            );
        }
        let uid = match obj.get("uid") {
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
        let expires = match parse_enrollment_expiry(obj, now) {
            Ok(exp) => exp,
            Err(resp) => return resp,
        };
        inputs.push(enrollment::BatchGrantInput {
            name: name.to_owned(),
            uid: uid.to_owned(),
            expires,
        });
    }
    match enrollment::create_batch_grants(map.devices(), &inputs, template_name, &explicit_channels)
    {
        Ok((created, effective_channels)) => {
            crate::audit::record("operator_enrollment_batch", "granted", None, Some(actor));
            let channel_names: Vec<String> = effective_channels
                .iter()
                .map(|c| c.channel.clone())
                .collect();
            let channels_json: Vec<Value> = effective_channels
                .into_iter()
                .map(|c| json!({ "channel": c.channel, "access": c.access }))
                .collect();
            let grants_json: Vec<Value> = created
                .into_iter()
                .map(|g| {
                    json!({
                        "name": g.name,
                        "uid": g.uid,
                        "expiresAt": g.expires,
                        "expiryStatus": expiry_status(Some(g.expires), now),
                        "enabled": true,
                        "expired": false,
                        "directory": false,
                        "issuedCount": 0,
                        "channels": channel_names,
                        "secret": g.secret,
                    })
                })
                .collect();
            json_response(
                201,
                json!({
                    "templateName": template_name,
                    "channels": channels_json,
                    "grants": grants_json,
                }),
            )
        }
        Err(err) => {
            crate::audit::record("operator_enrollment_batch", "rejected", None, Some(actor));
            match err.kind() {
                io::ErrorKind::InvalidInput => error_response(400, &err.to_string()),
                io::ErrorKind::NotFound => error_response(404, &err.to_string()),
                io::ErrorKind::AlreadyExists => error_response(409, &err.to_string()),
                _ => error_response(503, "Device store is temporarily unavailable."),
            }
        }
    }
}

pub(super) fn admin_generate_onboarding_package(
    map: &BrowserMap,
    ctx: &AuthenticatedCtx<'_>,
) -> Response {
    let actor = ctx.actor();
    let fields = match ctx.json_object(&["name", "host", "port", "enrollmentPort"]) {
        Ok(fields) => fields,
        Err(resp) => return resp,
    };
    let Some(name) = fields.get("name").and_then(Value::as_str).map(str::trim) else {
        return error_response(400, "Provide a package name.");
    };
    if !device::valid_local_name(name) {
        return error_response(
            400,
            "Package name must be 1-64 ASCII letters, digits, dots, underscores or hyphens.",
        );
    }
    let Some(host) = fields.get("host").and_then(Value::as_str).map(str::trim) else {
        return error_response(400, "Provide a server host.");
    };
    if !valid_onboarding_host(host) {
        return error_response(400, "Provide a valid server hostname or IP address.");
    }
    let parse_port = |key: &str, default: u16| -> Result<u16, Response> {
        match fields.get(key) {
            None | Some(Value::Null) => Ok(default),
            Some(v) => v
                .as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .filter(|&p| p >= 1)
                .ok_or_else(|| {
                    error_response(
                        400,
                        &format!("{key} must be an integer between 1 and 65535."),
                    )
                }),
        }
    };
    let port = match parse_port("port", 8089) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let enrollment_port = match parse_port("enrollmentPort", 8443) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let Some(ca_pem) = map.ca_pem.as_deref() else {
        crate::audit::record("operator_enrollment_package", "rejected", None, Some(actor));
        return error_response(
            409,
            "Server CA certificate is not configured for onboarding packages.",
        );
    };
    match build_onboarding_zip(name, host, port, enrollment_port, ca_pem) {
        Ok(bytes) => {
            crate::audit::record(
                "operator_enrollment_package",
                "generated",
                Some(&device::identity(name.as_bytes())),
                Some(actor),
            );
            Response {
                status: 200,
                content_type: "application/zip",
                body: bytes,
                headers: vec![(
                    "Content-Disposition",
                    format!("attachment; filename=\"rusty-tak-{name}-onboarding.zip\""),
                )],
            }
        }
        Err(_) => {
            crate::audit::record("operator_enrollment_package", "failed", None, Some(actor));
            error_response(500, "Could not generate onboarding package.")
        }
    }
}

pub(super) fn admin_disable_enrollment(
    map: &BrowserMap,
    ctx: &AuthenticatedCtx<'_>,
    name: &str,
) -> Response {
    let actor = ctx.actor();
    if !enrollment::valid(name) {
        return error_response(400, "Invalid enrollment grant name.");
    }
    if let Err(resp) = ctx.optional_empty_json_object() {
        return resp;
    }
    match enrollment::disable_scope(map.devices(), name, Some(actor)) {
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
