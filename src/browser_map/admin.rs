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
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ffi::OsString,
    fs,
    io::{self, Cursor, Write},
    path::Path,
};
use time::OffsetDateTime;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const MIN_ENROLLMENT_TTL_SECS: i64 = 60;
const MAX_ENROLLMENT_TTL_SECS: i64 = 365 * 86_400;
const DEFAULT_ENROLLMENT_TTL_SECS: i64 = 90 * 86_400;
const DEFAULT_AUDIT_LIMIT: usize = 100;
const MAX_AUDIT_LIMIT: usize = 200;
const MAX_BULK_DEVICES: usize = 200;
const MAX_BATCH_ENROLLMENTS: usize = 50;
const EXPIRY_SOON_24H_SECS: i64 = 86_400;
const EXPIRY_SOON_7D_SECS: i64 = 7 * 86_400;

pub(super) fn json_response(status: u16, body: Value) -> Response {
    Response {
        status,
        content_type: "application/json",
        body: body.to_string().into_bytes(),
        headers: vec![],
    }
}

pub(super) fn error_response(status: u16, message: &str) -> Response {
    json_response(status, json!({ "error": message }))
}

fn percent_decode(raw: &str, form: bool) -> Result<String, Response> {
    let mut out = Vec::with_capacity(raw.len());
    let mut bytes = raw.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'%' => {
                let (Some(a), Some(b)) = (bytes.next(), bytes.next()) else {
                    return Err(error_response(400, "Invalid percent-encoding."));
                };
                if !a.is_ascii_hexdigit() || !b.is_ascii_hexdigit() {
                    return Err(error_response(400, "Invalid percent-encoding."));
                }
                let hex = [a, b];
                let Ok(s) = std::str::from_utf8(&hex) else {
                    return Err(error_response(400, "Invalid percent-encoding."));
                };
                let Ok(val) = u8::from_str_radix(s, 16) else {
                    return Err(error_response(400, "Invalid percent-encoding."));
                };
                out.push(val);
            }
            b'+' if form => out.push(b' '),
            other => out.push(other),
        }
    }
    String::from_utf8(out).map_err(|_| error_response(400, "Invalid UTF-8 in URL."))
}

pub(super) fn parse_query(
    query: &str,
    allowed: &[&str],
) -> Result<BTreeMap<String, String>, Response> {
    let mut params = BTreeMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let Some((raw_key, raw_value)) = pair.split_once('=') else {
            return Err(error_response(400, "Malformed query parameter."));
        };
        let key = percent_decode(raw_key, true)?;
        if !allowed.contains(&key.as_str()) {
            return Err(error_response(400, "Unexpected query parameter."));
        }
        let value = percent_decode(raw_value, true)?;
        if params.insert(key, value).is_some() {
            return Err(error_response(400, "Duplicate query parameter."));
        }
    }
    Ok(params)
}

fn valid_audit_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

fn local_user_names(db: &Connection) -> rusqlite::Result<HashMap<String, String>> {
    let mut names = HashMap::new();
    if table_exists(db, "local_users")? {
        let mut stmt = db.prepare("SELECT device, name FROM local_users")?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (device_id, name) = row?;
            names.insert(device_id, name);
        }
    }
    Ok(names)
}

pub(super) fn parse_json_object(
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

pub(crate) fn expiry_status(expires_at: Option<i64>, now: i64) -> &'static str {
    match expires_at {
        None => "unknown",
        Some(exp) if exp <= now => "expired",
        Some(exp) if exp <= now.saturating_add(EXPIRY_SOON_24H_SECS) => "within_24h",
        Some(exp) if exp <= now.saturating_add(EXPIRY_SOON_7D_SECS) => "within_7d",
        Some(_) => "ok",
    }
}

fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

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

pub(super) fn video_feed_json(feed: crate::video::Feed) -> Value {
    json!({
        "uid": feed.uid,
        "alias": feed.alias,
        "protocol": feed.protocol,
        "url": feed.url,
        "host": feed.host,
        "port": feed.port,
        "path": feed.path,
        "active": feed.active,
        "channel": feed.channel,
        "createdAt": crate::shared_point::zulu(feed.created_at_ms),
        "updatedAt": crate::shared_point::zulu(feed.updated_at_ms),
    })
}

/// Sum on-disk sizes of a SQLite database file and any adjacent `-wal` / `-shm` files
/// without ever returning host filesystem paths.
fn sqlite_disk_bytes(path: &Path) -> Option<u64> {
    let main_len = fs::metadata(path).ok()?.len();
    let mut total = main_len;
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = OsString::from(path.as_os_str());
        sidecar.push(suffix);
        if let Ok(meta) = fs::metadata(Path::new(&sidecar)) {
            total = total.saturating_add(meta.len());
        }
    }
    Some(total)
}

fn unconfigured_store_health() -> Value {
    json!({
        "configured": false,
        "sizeBytes": Value::Null,
        "itemCount": Value::Null,
        "activeCount": Value::Null,
        "retentionHours": Value::Null,
        "maxAgeSecs": Value::Null,
        "sharedStore": Value::Null,
    })
}

pub(super) fn same_origin_json(request: &Request) -> bool {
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
        if target == "/map/api/admin/health" {
            return if request.method == "GET" {
                self.admin_health(actor)
            } else {
                Response::empty(405)
            };
        }
        if target == "/map/api/admin/sessions" {
            return if request.method == "GET" {
                self.admin_list_sessions(actor)
            } else {
                Response::empty(405)
            };
        }
        if let Some(raw_id) = target
            .strip_prefix("/map/api/admin/sessions/")
            .and_then(|rest| rest.strip_suffix("/disconnect"))
            && !raw_id.is_empty()
            && !raw_id.contains('/')
        {
            return if request.method == "POST" {
                self.admin_disconnect_session(request, raw_id, actor)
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
        if target == "/map/api/admin/devices/bulk-grants" {
            return if request.method == "POST" {
                self.admin_bulk_device_grants(request, actor)
            } else {
                Response::empty(405)
            };
        }
        if target == "/map/api/admin/devices/bulk-status" {
            return if request.method == "POST" {
                self.admin_bulk_device_status(request, actor)
            } else {
                Response::empty(405)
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
        if target == "/map/api/admin/enrollment-templates" {
            return match request.method.as_str() {
                "GET" => self.admin_list_enrollment_templates(actor),
                "POST" => self.admin_create_enrollment_template(request, actor),
                _ => Response::empty(405),
            };
        }
        if let Some(raw_name) = target.strip_prefix("/map/api/admin/enrollment-templates/")
            && !raw_name.is_empty()
            && !raw_name.contains('/')
        {
            return if request.method == "DELETE" {
                self.admin_delete_enrollment_template(request, raw_name, actor)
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
        if target == "/map/api/admin/enrollments/batch" {
            return if request.method == "POST" {
                self.admin_create_enrollment_batch(request, actor)
            } else {
                Response::empty(405)
            };
        }
        if target == "/map/api/admin/enrollments/package" {
            return if request.method == "POST" {
                self.admin_generate_onboarding_package(request, actor)
            } else {
                Response::empty(405)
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
        if target == "/map/api/admin/missions" {
            return if request.method == "GET" {
                self.admin_list_missions(actor)
            } else {
                Response::empty(405)
            };
        }
        if let Some(name) = target
            .strip_prefix("/map/api/admin/missions/")
            .and_then(|rest| rest.strip_suffix("/channel"))
            && !name.contains('/')
        {
            return if request.method == "PUT" {
                self.admin_set_mission_channel(request, name, actor)
            } else {
                Response::empty(405)
            };
        }
        if target == "/map/api/admin/packages" {
            return if request.method == "GET" {
                self.admin_list_packages(actor)
            } else {
                Response::empty(405)
            };
        }
        if target == "/map/api/admin/profiles" {
            return if request.method == "GET" {
                self.admin_list_profiles(actor)
            } else {
                Response::empty(405)
            };
        }
        if target == "/map/api/admin/plugins" {
            return if request.method == "GET" {
                self.admin_list_plugins(actor)
            } else {
                Response::empty(405)
            };
        }
        if target == "/map/api/admin/videos" {
            return match request.method.as_str() {
                "GET" => self.admin_list_videos(actor),
                "POST" => self.admin_upsert_video(request, actor),
                _ => Response::empty(405),
            };
        }
        if let Some(raw_uid) = target
            .strip_prefix("/map/api/admin/videos/")
            .and_then(|rest| rest.strip_suffix("/active"))
            && !raw_uid.contains('/')
        {
            return if request.method == "POST" {
                self.admin_set_video_active(request, raw_uid, actor)
            } else {
                Response::empty(405)
            };
        }
        if let Some(raw_uid) = target.strip_prefix("/map/api/admin/videos/")
            && !raw_uid.is_empty()
            && !raw_uid.contains('/')
        {
            return if request.method == "DELETE" {
                self.admin_delete_video(request, raw_uid, actor)
            } else {
                Response::empty(405)
            };
        }
        if target == "/map/api/admin/history" {
            return if request.method == "GET" {
                self.admin_history(actor)
            } else {
                Response::empty(405)
            };
        }
        if target == "/map/api/admin/history/prune" {
            return if request.method == "POST" {
                self.admin_prune_history(request, actor)
            } else {
                Response::empty(405)
            };
        }
        if target == "/map/api/admin/audit" {
            return if request.method == "GET" {
                self.admin_list_audit(request, actor)
            } else {
                Response::empty(405)
            };
        }
        if target == "/map/api/admin/audit/export" {
            return if request.method == "GET" {
                self.admin_export_audit(request, actor)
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
        let status_summary = (|| -> rusqlite::Result<(Value, Value)> {
            let tx = db.transaction()?;
            let now = OffsetDateTime::now_utc().unix_timestamp();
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
            let (mut dev_expired, mut dev_24h, mut dev_7d, mut dev_ok, mut dev_unknown) =
                (0i64, 0i64, 0i64, 0i64, 0i64);
            if table_exists(&tx, "device_certificates")? {
                let mut stmt = tx.prepare(
                    "SELECT c.not_after FROM devices d LEFT JOIN device_certificates c ON c.device = d.id WHERE d.enabled = 1",
                )?;
                for row in stmt.query_map([], |r| r.get::<_, Option<i64>>(0))? {
                    match expiry_status(row?, now) {
                        "expired" => dev_expired += 1,
                        "within_24h" => dev_24h += 1,
                        "within_7d" => dev_7d += 1,
                        "ok" => dev_ok += 1,
                        _ => dev_unknown += 1,
                    }
                }
            } else {
                dev_unknown = enabled_devices;
            }
            let total_channels: i64 =
                tx.query_row("SELECT COUNT(*) FROM channels", [], |r| r.get(0))?;
            let total_memberships: i64 =
                tx.query_row("SELECT COUNT(*) FROM memberships", [], |r| r.get(0))?;
            let (mut enr_expired, mut enr_24h, mut enr_7d, mut enr_ok) = (0i64, 0i64, 0i64, 0i64);
            let (total_enrollments, active_enrollments, disabled_enrollments, expired_enrollments) =
                if table_exists(&tx, "enrollment_scopes")? {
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
                    let mut stmt =
                        tx.prepare("SELECT expires FROM enrollment_scopes WHERE enabled = 1")?;
                    for row in stmt.query_map([], |r| r.get::<_, i64>(0))? {
                        match expiry_status(Some(row?), now) {
                            "expired" => enr_expired += 1,
                            "within_24h" => enr_24h += 1,
                            "within_7d" => enr_7d += 1,
                            _ => enr_ok += 1,
                        }
                    }
                    (total, active, disabled, expired)
                } else {
                    (0, 0, 0, 0)
                };
            let counts = json!({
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
            });
            let expiry_radar = json!({
                "devices": {
                    "expired": dev_expired,
                    "within24h": dev_24h,
                    "within7d": dev_7d,
                    "ok": dev_ok,
                    "unknown": dev_unknown,
                },
                "enrollments": {
                    "expired": enr_expired,
                    "within24h": enr_24h,
                    "within7d": enr_7d,
                    "ok": enr_ok,
                }
            });
            Ok((counts, expiry_radar))
        })();
        let Ok((mut counts, expiry_radar)) = status_summary else {
            return error_response(503, "Device store is temporarily unavailable.");
        };
        let optional_count = |result: Option<io::Result<i64>>| -> Result<Value, Response> {
            match result {
                None => Ok(json!({ "configured": false, "total": 0 })),
                Some(Ok(total)) => Ok(json!({ "configured": true, "total": total })),
                Some(Err(_)) => Err(error_response(
                    503,
                    "Optional store is temporarily unavailable.",
                )),
            }
        };
        let missions_count = match optional_count(self.missions.as_ref().map(|m| m.count())) {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        let packages_count = match optional_count(self.packages.as_ref().map(|p| p.count())) {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        let profiles_count = match optional_count(self.profiles.as_ref().map(|p| p.count())) {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        let plugins_count = match optional_count(self.plugins.as_ref().map(|p| p.count())) {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        let history_count = match &self.history {
            None => json!({
                "configured": false,
                "total": 0,
                "tracks": 0,
                "retentionHours": Value::Null,
            }),
            Some(store) => match store.status() {
                Ok(summary) => json!({
                    "configured": true,
                    "total": summary.record_count,
                    "tracks": summary.track_count,
                    "retentionHours": summary.retention_hours,
                }),
                Err(_) => {
                    crate::audit::record("history_store", "unavailable", None, Some(actor));
                    return error_response(503, "Track history store is temporarily unavailable.");
                }
            },
        };
        let videos_count = match &self.videos {
            None => json!({
                "configured": false,
                "total": 0,
                "active": 0,
            }),
            Some(store) => match store.status() {
                Ok(summary) => json!({
                    "configured": true,
                    "total": summary.total,
                    "active": summary.active,
                }),
                Err(_) => {
                    crate::audit::record("video_store", "unavailable", None, Some(actor));
                    return error_response(503, "Video feed store is temporarily unavailable.");
                }
            },
        };
        if let Some(obj) = counts.as_object_mut() {
            obj.insert("missions".into(), missions_count);
            obj.insert("packages".into(), packages_count);
            obj.insert("profiles".into(), profiles_count);
            obj.insert("plugins".into(), plugins_count);
            obj.insert("videos".into(), videos_count);
            obj.insert("history".into(), history_count);
        }
        let snap = self.monitor.snapshot();
        crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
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
                "onboardingPackageConfigured": self.ca_pem.is_some(),
                "expiryRadar": expiry_radar,
                "counts": counts,
            }),
        )
    }

    fn admin_health(&self, actor: &str) -> Response {
        let Ok(db) = self.devices.connect(false) else {
            return error_response(503, "Device store is temporarily unavailable.");
        };
        let device_counts = (|| -> rusqlite::Result<(i64, i64)> {
            let total: i64 = db.query_row("SELECT COUNT(*) FROM devices", [], |r| r.get(0))?;
            let enabled: i64 =
                db.query_row("SELECT COUNT(*) FROM devices WHERE enabled = 1", [], |r| {
                    r.get(0)
                })?;
            Ok((total, enabled))
        })();
        let Ok((total_devices, enabled_devices)) = device_counts else {
            return error_response(503, "Device store is temporarily unavailable.");
        };
        let devices_health = json!({
            "configured": true,
            "sizeBytes": sqlite_disk_bytes(self.devices.path()),
            "itemCount": total_devices,
            "activeCount": enabled_devices,
            "retentionHours": Value::Null,
            "maxAgeSecs": Value::Null,
            "sharedStore": Value::Null,
        });

        let history_health = match &self.history {
            None => unconfigured_store_health(),
            Some(store) => match store.status() {
                Ok(summary) => json!({
                    "configured": true,
                    "sizeBytes": sqlite_disk_bytes(store.path()),
                    "itemCount": summary.record_count,
                    "activeCount": summary.track_count,
                    "retentionHours": summary.retention_hours,
                    "maxAgeSecs": Value::Null,
                    "sharedStore": Value::Null,
                }),
                Err(_) => {
                    crate::audit::record("history_store", "unavailable", None, Some(actor));
                    return error_response(503, "Track history store is temporarily unavailable.");
                }
            },
        };

        let videos_health = match &self.videos {
            None => unconfigured_store_health(),
            Some(store) => match store.status() {
                Ok(summary) => json!({
                    "configured": true,
                    "sizeBytes": sqlite_disk_bytes(store.path()),
                    "itemCount": summary.total,
                    "activeCount": summary.active,
                    "retentionHours": Value::Null,
                    "maxAgeSecs": Value::Null,
                    "sharedStore": Value::Null,
                }),
                Err(_) => {
                    crate::audit::record("video_store", "unavailable", None, Some(actor));
                    return error_response(503, "Video feed store is temporarily unavailable.");
                }
            },
        };

        let emergencies_health = match &self.emergencies {
            None => unconfigured_store_health(),
            Some(store) => match store.status() {
                Ok((active_count, max_age_secs)) => json!({
                    "configured": true,
                    "sizeBytes": sqlite_disk_bytes(store.path()),
                    "itemCount": active_count,
                    "activeCount": active_count,
                    "retentionHours": Value::Null,
                    "maxAgeSecs": max_age_secs,
                    "sharedStore": Value::Null,
                }),
                Err(_) => {
                    crate::audit::record("emergency_store", "unavailable", None, Some(actor));
                    return error_response(
                        503,
                        "Emergency alert store is temporarily unavailable.",
                    );
                }
            },
        };

        let geofences_health = match &self.geofences {
            None => unconfigured_store_health(),
            Some(store) => match store.status() {
                Ok(summary) => json!({
                    "configured": true,
                    "sizeBytes": sqlite_disk_bytes(store.path()),
                    "itemCount": summary.rule_count,
                    "activeCount": summary.breach_count,
                    "retentionHours": Value::Null,
                    "maxAgeSecs": Value::Null,
                    "sharedStore": Value::Null,
                }),
                Err(_) => {
                    crate::audit::record("geofence_store", "unavailable", None, Some(actor));
                    return error_response(503, "Geofence store is temporarily unavailable.");
                }
            },
        };

        let missions_health = match &self.missions {
            None => unconfigured_store_health(),
            Some(store) => match store.count() {
                Ok(total) => json!({
                    "configured": true,
                    "sizeBytes": Value::Null,
                    "itemCount": total,
                    "activeCount": Value::Null,
                    "retentionHours": Value::Null,
                    "maxAgeSecs": Value::Null,
                    "sharedStore": "devices",
                }),
                Err(_) => {
                    return error_response(503, "Mission store is temporarily unavailable.");
                }
            },
        };

        let packages_health = match &self.packages {
            None => unconfigured_store_health(),
            Some(store) => match store.count() {
                Ok(total) => json!({
                    "configured": true,
                    "sizeBytes": sqlite_disk_bytes(store.path()),
                    "itemCount": total,
                    "activeCount": Value::Null,
                    "retentionHours": Value::Null,
                    "maxAgeSecs": Value::Null,
                    "sharedStore": Value::Null,
                }),
                Err(_) => {
                    return error_response(503, "Data package store is temporarily unavailable.");
                }
            },
        };

        let profiles_health = match &self.profiles {
            None => unconfigured_store_health(),
            Some(store) => match store.count() {
                Ok(total) => json!({
                    "configured": true,
                    "sizeBytes": sqlite_disk_bytes(store.path()),
                    "itemCount": total,
                    "activeCount": Value::Null,
                    "retentionHours": Value::Null,
                    "maxAgeSecs": Value::Null,
                    "sharedStore": Value::Null,
                }),
                Err(_) => {
                    return error_response(503, "Device profile store is temporarily unavailable.");
                }
            },
        };

        let plugins_health = match &self.plugins {
            None => unconfigured_store_health(),
            Some(store) => match store.count() {
                Ok(total) => json!({
                    "configured": true,
                    "sizeBytes": sqlite_disk_bytes(store.path()),
                    "itemCount": total,
                    "activeCount": Value::Null,
                    "retentionHours": Value::Null,
                    "maxAgeSecs": Value::Null,
                    "sharedStore": Value::Null,
                }),
                Err(_) => {
                    return error_response(503, "Plugin store is temporarily unavailable.");
                }
            },
        };

        let fed_snap = self
            .federation_telemetry
            .as_ref()
            .map(crate::federation::Telemetry::snapshot)
            .unwrap_or_default();
        let fed_link_state = if !fed_snap.configured {
            "unconfigured"
        } else if fed_snap.connected {
            "connected"
        } else {
            "disconnected"
        };
        let federation_health = json!({
            "configured": fed_snap.configured,
            "transport": fed_snap.transport,
            "bindAddr": fed_snap.bind_addr,
            "connectAddr": fed_snap.connect_addr,
            "peerIdentity": fed_snap.peer_identity,
            "channel": fed_snap.channel,
            "hostname": fed_snap.hostname,
            "connected": fed_snap.connected,
            "linkState": fed_link_state,
            "lastActivityAt": fed_snap.last_activity_at_ms.map(crate::shared_point::zulu),
        });

        let udp_snap = self
            .udp_ingest_telemetry
            .as_ref()
            .map(crate::udp_ingest::Telemetry::snapshot)
            .unwrap_or_default();
        let udp_health = json!({
            "configured": udp_snap.configured,
            "bindAddr": udp_snap.bind_addr,
            "identity": udp_snap.identity,
            "acceptedCount": udp_snap.accepted_count,
            "deniedCount": udp_snap.denied_count,
            "malformedCount": udp_snap.malformed_count,
            "lastAcceptedAt": udp_snap.last_accepted_at_ms.map(crate::shared_point::zulu),
        });

        let snap = self.monitor.snapshot();
        crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
        json_response(
            200,
            json!({
                "ready": snap.ready,
                "federation": federation_health,
                "udpIngest": udp_health,
                "stores": {
                    "devices": devices_health,
                    "history": history_health,
                    "videos": videos_health,
                    "emergencies": emergencies_health,
                    "geofences": geofences_health,
                    "missions": missions_health,
                    "packages": packages_health,
                    "profiles": profiles_health,
                    "plugins": plugins_health,
                },
            }),
        )
    }

    fn admin_list_sessions(&self, actor: &str) -> Response {
        let Ok(db) = self.devices.connect(false) else {
            return error_response(503, "Device store is temporarily unavailable.");
        };
        struct SessionDeviceMeta {
            names: HashMap<String, String>,
            channels: HashMap<String, Vec<String>>,
            grants: HashMap<String, Vec<Value>>,
        }
        let meta = (|| -> rusqlite::Result<SessionDeviceMeta> {
            let names = local_user_names(&db)?;
            let mut channels = HashMap::<String, Vec<String>>::new();
            let mut grants = HashMap::<String, Vec<Value>>::new();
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
                    channels
                        .entry(device_id.clone())
                        .or_default()
                        .push(ch.clone());
                    grants.entry(device_id).or_default().push(json!({
                        "channel": ch,
                        "mode": mode,
                    }));
                }
            }
            Ok(SessionDeviceMeta {
                names,
                channels,
                grants,
            })
        })();
        let Ok(meta) = meta else {
            return error_response(503, "Device store is temporarily unavailable.");
        };
        let active = self.sessions.list();
        let sessions: Vec<Value> = active
            .into_iter()
            .map(|s| {
                let device_name = meta.names.get(&s.device_id).cloned();
                let channels = meta.channels.get(&s.device_id).cloned().unwrap_or_default();
                let grants = meta.grants.get(&s.device_id).cloned().unwrap_or_default();
                let is_self = s.device_id == actor;
                json!({
                    "sessionId": s.session_id,
                    "deviceId": s.device_id,
                    "deviceName": device_name,
                    "callsign": s.callsign,
                    "encoding": s.encoding,
                    "connectedAt": crate::shared_point::zulu(s.connected_at_ms),
                    "lastActivityAt": s.last_activity_at_ms.map(crate::shared_point::zulu),
                    "channels": channels,
                    "grants": grants,
                    "isSelf": is_self,
                })
            })
            .collect();
        crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
        json_response(200, json!({ "actor": actor, "sessions": sessions }))
    }

    fn admin_disconnect_session(&self, request: &Request, raw_id: &str, actor: &str) -> Response {
        let session_id = match percent_decode(raw_id, false) {
            Ok(id) => id,
            Err(resp) => return resp,
        };
        if !valid_session_id(&session_id) {
            return error_response(400, "Invalid session identifier.");
        }
        if !request.body.is_empty()
            && let Err(resp) = parse_json_object(&request.body, &[])
        {
            return resp;
        }
        match self.sessions.disconnect(&session_id) {
            Some(info) => {
                crate::audit::record(
                    "session_disconnect",
                    "disconnected",
                    Some(&info.device_id),
                    Some(actor),
                );
                json_response(
                    200,
                    json!({
                        "sessionId": info.session_id,
                        "deviceId": info.device_id,
                        "disconnected": true,
                    }),
                )
            }
            None => {
                crate::audit::record("session_disconnect", "not_found", None, Some(actor));
                error_response(404, "Unknown or inactive session.")
            }
        }
    }

    fn admin_list_devices(&self, actor: &str) -> Response {
        let Ok(db) = self.devices.connect(false) else {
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
                for row in
                    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                {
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
                self.notify_change();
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

    fn admin_bulk_device_grants(&self, request: &Request, actor: &str) -> Response {
        let fields = match parse_json_object(&request.body, &["deviceIds", "channel", "access"]) {
            Ok(fields) => fields,
            Err(resp) => return resp,
        };
        let device_ids = match parse_device_id_list(&fields) {
            Ok(ids) => ids,
            Err(resp) => return resp,
        };
        let Some(channel_name) = fields.get("channel").and_then(Value::as_str).map(str::trim)
        else {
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
        match channel::bulk_set(&self.devices, channel_name, &device_ids, access) {
            Ok((outcome, updated)) => {
                self.notify_change();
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

    fn admin_bulk_device_status(&self, request: &Request, actor: &str) -> Response {
        let fields = match parse_json_object(&request.body, &["deviceIds", "enabled"]) {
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
        match self
            .devices
            .bulk_set_enabled_guarded(&device_ids, enabled, Some(actor))
        {
            Ok(updated) => {
                self.notify_change();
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
                crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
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
                self.notify_change();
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
                    scope_channels.entry(scope).or_default().insert(ch);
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
        let expires = match parse_enrollment_expiry(&fields, now) {
            Ok(exp) => exp,
            Err(resp) => return resp,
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

    fn admin_list_enrollment_templates(&self, actor: &str) -> Response {
        match enrollment::list_templates(&self.devices) {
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

    fn admin_create_enrollment_template(&self, request: &Request, actor: &str) -> Response {
        let fields = match parse_json_object(&request.body, &["name", "channels"]) {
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
        match enrollment::create_template(&self.devices, name, &channels) {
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

    fn admin_delete_enrollment_template(
        &self,
        request: &Request,
        raw_name: &str,
        actor: &str,
    ) -> Response {
        let name = match percent_decode(raw_name, false) {
            Ok(name) => name,
            Err(resp) => return resp,
        };
        if let Err(err) = channel::validate_name(&name) {
            return error_response(400, &err.to_string());
        }
        if !request.body.is_empty()
            && let Err(resp) = parse_json_object(&request.body, &[])
        {
            return resp;
        }
        let hash = device::identity(name.as_bytes());
        match enrollment::delete_template(&self.devices, &name) {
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

    fn admin_create_enrollment_batch(&self, request: &Request, actor: &str) -> Response {
        let fields = match parse_json_object(&request.body, &["grants", "channels", "templateName"])
        {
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
        match enrollment::create_batch_grants(
            &self.devices,
            &inputs,
            template_name,
            &explicit_channels,
        ) {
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

    fn admin_generate_onboarding_package(&self, request: &Request, actor: &str) -> Response {
        let fields =
            match parse_json_object(&request.body, &["name", "host", "port", "enrollmentPort"]) {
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
        let Some(ca_pem) = self.ca_pem.as_deref() else {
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

    fn admin_list_missions(&self, actor: &str) -> Response {
        if self.missions.is_none() {
            crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
            return json_response(200, json!({ "configured": false, "missions": [] }));
        }
        let Ok(db) = self.devices.connect(false) else {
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
                for row in
                    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                {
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

    fn admin_set_mission_channel(
        &self,
        request: &Request,
        raw_name: &str,
        actor: &str,
    ) -> Response {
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
        let fields = match parse_json_object(&request.body, &["channel"]) {
            Ok(fields) => fields,
            Err(resp) => return resp,
        };
        let Some(channel) = fields.get("channel").and_then(Value::as_str).map(str::trim) else {
            return error_response(400, "Provide a channel name.");
        };
        if let Err(err) = channel::validate_name(channel) {
            return error_response(400, &err.to_string());
        }
        let Some(missions) = &self.missions else {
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

    fn admin_list_packages(&self, actor: &str) -> Response {
        let Some(store) = &self.packages else {
            crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
            return json_response(200, json!({ "configured": false, "packages": [] }));
        };
        let Ok(list) = store.list() else {
            return error_response(503, "Data package store is temporarily unavailable.");
        };
        let names = self
            .devices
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

    fn admin_list_profiles(&self, actor: &str) -> Response {
        let Some(store) = &self.profiles else {
            crate::audit::record_stderr_only("operator_read", "allowed", None, Some(actor));
            return json_response(200, json!({ "configured": false, "profiles": [] }));
        };
        let Ok(list) = store.list() else {
            return error_response(503, "Device profile store is temporarily unavailable.");
        };
        let Ok(db) = self.devices.connect(false) else {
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
                for row in
                    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?
                {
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

    fn admin_list_plugins(&self, actor: &str) -> Response {
        let Some(store) = &self.plugins else {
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

    fn admin_list_videos(&self, actor: &str) -> Response {
        let Some(store) = &self.videos else {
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

    fn admin_upsert_video(&self, request: &Request, actor: &str) -> Response {
        let fields =
            match parse_json_object(&request.body, &["uid", "alias", "url", "channel", "active"]) {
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
        let Some(store) = &self.videos else {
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

    fn admin_set_video_active(&self, request: &Request, raw_uid: &str, actor: &str) -> Response {
        let uid = match percent_decode(raw_uid, false) {
            Ok(uid) => uid,
            Err(resp) => return resp,
        };
        if let Err(msg) = crate::video::validate_uid(&uid) {
            return error_response(400, &msg);
        }
        let fields = match parse_json_object(&request.body, &["active"]) {
            Ok(fields) => fields,
            Err(resp) => return resp,
        };
        let Some(active) = fields.get("active").and_then(Value::as_bool) else {
            return error_response(400, "Provide boolean active.");
        };
        let Some(store) = &self.videos else {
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

    fn admin_delete_video(&self, request: &Request, raw_uid: &str, actor: &str) -> Response {
        let uid = match percent_decode(raw_uid, false) {
            Ok(uid) => uid,
            Err(resp) => return resp,
        };
        if let Err(msg) = crate::video::validate_uid(&uid) {
            return error_response(400, &msg);
        }
        if !request.body.is_empty()
            && let Err(resp) = parse_json_object(&request.body, &[])
        {
            return resp;
        }
        let Some(store) = &self.videos else {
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

    fn admin_history(&self, actor: &str) -> Response {
        let Some(store) = &self.history else {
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

    fn admin_prune_history(&self, request: &Request, actor: &str) -> Response {
        let fields = if request.body.is_empty() {
            serde_json::Map::new()
        } else {
            match parse_json_object(&request.body, &["retentionHours"]) {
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
        let Some(store) = &self.history else {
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

    fn admin_list_audit(&self, request: &Request, actor: &str) -> Response {
        let query = request.target.split_once('?').map(|(_, q)| q).unwrap_or("");
        let params = match parse_query(query, &["event", "outcome", "actor", "limit"]) {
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

    fn admin_export_audit(&self, request: &Request, actor: &str) -> Response {
        let query = request.target.split_once('?').map(|(_, q)| q).unwrap_or("");
        let params = match parse_query(query, &["format", "event", "outcome", "actor", "limit"]) {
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

    #[test]
    fn expiry_status_classifies_all_tiers() {
        let now = 1_700_000_000;
        assert_eq!(expiry_status(None, now), "unknown");
        assert_eq!(expiry_status(Some(now - 1), now), "expired");
        assert_eq!(expiry_status(Some(now), now), "expired");
        assert_eq!(expiry_status(Some(now + 3600), now), "within_24h");
        assert_eq!(expiry_status(Some(now + 86_400), now), "within_24h");
        assert_eq!(expiry_status(Some(now + 86_401), now), "within_7d");
        assert_eq!(expiry_status(Some(now + 7 * 86_400), now), "within_7d");
        assert_eq!(expiry_status(Some(now + 7 * 86_400 + 1), now), "ok");
    }
}
