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
use ring::{
    digest, hmac,
    rand::{SecureRandom, SystemRandom},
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
const ONBOARDING_TRUSTSTORE_PASSWORD: &str = "atakatak";
const PKCS12_MAC_SALT_LEN: usize = 20;
const PKCS12_MAC_ITERATIONS: u32 = 10_000;
const DEFAULT_ENROLLMENT_PORT: u16 = 8446;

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

fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + 8 + content.len());
    out.push(tag);
    let len = content.len();
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes = len.to_be_bytes();
        let first = bytes
            .iter()
            .position(|&b| b != 0)
            .unwrap_or(bytes.len() - 1);
        let len_bytes = &bytes[first..];
        out.push(0x80 | (len_bytes.len() as u8));
        out.extend_from_slice(len_bytes);
    }
    out.extend_from_slice(content);
    out
}

fn der_sequence(items: &[&[u8]]) -> Vec<u8> {
    let total: usize = items.iter().map(|item| item.len()).sum();
    let mut body = Vec::with_capacity(total);
    for item in items {
        body.extend_from_slice(item);
    }
    der_tlv(0x30, &body)
}

fn der_set(items: &[&[u8]]) -> Vec<u8> {
    let mut sorted: Vec<&[u8]> = items.to_vec();
    sorted.sort_unstable();
    let total: usize = sorted.iter().map(|item| item.len()).sum();
    let mut body = Vec::with_capacity(total);
    for item in sorted {
        body.extend_from_slice(item);
    }
    der_tlv(0x31, &body)
}

fn der_integer_u64(value: u64) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let first = bytes
        .iter()
        .position(|&b| b != 0)
        .unwrap_or(bytes.len() - 1);
    let significant = &bytes[first..];
    let mut content = Vec::with_capacity(significant.len() + 1);
    if significant[0] & 0x80 != 0 {
        content.push(0x00);
    }
    content.extend_from_slice(significant);
    der_tlv(0x02, &content)
}

fn der_octet_string(bytes: &[u8]) -> Vec<u8> {
    der_tlv(0x04, bytes)
}

fn der_null() -> Vec<u8> {
    vec![0x05, 0x00]
}

fn der_oid(arcs: &[u32]) -> Vec<u8> {
    debug_assert!(arcs.len() >= 2);
    let mut content = Vec::with_capacity(arcs.len() * 2);
    content.push((arcs[0] * 40 + arcs[1]) as u8);
    for &arc in &arcs[2..] {
        if arc < 0x80 {
            content.push(arc as u8);
        } else {
            let mut encoded = [0u8; 5];
            let mut count = 0;
            let mut v = arc;
            encoded[count] = (v & 0x7f) as u8;
            count += 1;
            v >>= 7;
            while v > 0 {
                encoded[count] = ((v & 0x7f) as u8) | 0x80;
                count += 1;
                v >>= 7;
            }
            for &b in encoded[..count].iter().rev() {
                content.push(b);
            }
        }
    }
    der_tlv(0x06, &content)
}

fn der_bmp_string(value: &str) -> Vec<u8> {
    let mut content = Vec::with_capacity(value.len() * 2);
    for unit in value.encode_utf16() {
        content.extend_from_slice(&unit.to_be_bytes());
    }
    der_tlv(0x1E, &content)
}

fn der_explicit(tag_num: u8, inner: &[u8]) -> Vec<u8> {
    der_tlv(0xA0 | tag_num, inner)
}

/// RFC 7292 Appendix B.2 PKCS#12 KDF using SHA-256 (`u = 32`, `v = 64`).
fn pkcs12_kdf_sha256(
    id: u8,
    password: &str,
    salt: &[u8],
    iterations: u32,
    key_len: usize,
) -> Vec<u8> {
    const U: usize = 32;
    const V: usize = 64;

    let pass_bytes: Vec<u8> = if password.is_empty() {
        Vec::new()
    } else {
        let mut buf = Vec::with_capacity((password.len() + 1) * 2);
        for unit in password.encode_utf16() {
            buf.extend_from_slice(&unit.to_be_bytes());
        }
        buf.extend_from_slice(&[0x00, 0x00]);
        buf
    };

    let d = [id; V];
    let repeat_to_blocks = |input: &[u8]| -> Vec<u8> {
        if input.is_empty() {
            return Vec::new();
        }
        let target_len = V * input.len().div_ceil(V);
        (0..target_len).map(|i| input[i % input.len()]).collect()
    };

    let mut i_buf = repeat_to_blocks(salt);
    i_buf.extend_from_slice(&repeat_to_blocks(&pass_bytes));

    let mut out = Vec::with_capacity(key_len);
    let c = key_len.div_ceil(U);
    for block_idx in 0..c {
        let mut ctx = digest::Context::new(&digest::SHA256);
        ctx.update(&d);
        ctx.update(&i_buf);
        let mut a = ctx.finish();
        for _ in 1..iterations {
            a = digest::digest(&digest::SHA256, a.as_ref());
        }
        out.extend_from_slice(a.as_ref());

        if block_idx + 1 < c {
            let b: Vec<u8> = (0..V).map(|j| a.as_ref()[j % U]).collect();
            for chunk in i_buf.chunks_exact_mut(V) {
                let mut carry: u16 = 1;
                for k in (0..V).rev() {
                    let sum = u16::from(chunk[k]) + u16::from(b[k]) + carry;
                    chunk[k] = sum as u8;
                    carry = sum >> 8;
                }
            }
        }
    }
    out.truncate(key_len);
    out
}

/// Encode CA certificate(s) from `ca_pem` into an RFC 7292 PKCS#12 truststore
/// recognized as `trustedCertEntry` by Java `keytool`, Android/ATAK
/// `KeyStore.getInstance("PKCS12")`, and OpenSSL 3.
fn encode_pkcs12_truststore(
    ca_pem: &[u8],
    friendly_name: &str,
    password: &str,
) -> io::Result<Vec<u8>> {
    let certs = rustls_pemfile::certs(&mut Cursor::new(ca_pem)).collect::<io::Result<Vec<_>>>()?;
    if certs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "CA PEM must contain at least one certificate",
        ));
    }

    let oid_data = der_oid(&[1, 2, 840, 113_549, 1, 7, 1]);
    let oid_cert_bag = der_oid(&[1, 2, 840, 113_549, 1, 12, 10, 1, 3]);
    let oid_x509_cert = der_oid(&[1, 2, 840, 113_549, 1, 9, 22, 1]);
    let oid_friendly_name = der_oid(&[1, 2, 840, 113_549, 1, 9, 20]);
    let oid_trusted_key_usage = der_oid(&[2, 16, 840, 1, 113_894, 746_875, 1, 1]);
    let oid_any_eku = der_oid(&[2, 5, 29, 37, 0]);
    let oid_sha256 = der_oid(&[2, 16, 840, 1, 101, 3, 4, 2, 1]);

    let trusted_key_usage_attr = der_sequence(&[&oid_trusted_key_usage, &der_set(&[&oid_any_eku])]);

    let mut safe_bags = Vec::with_capacity(certs.len());
    for (idx, cert) in certs.iter().enumerate() {
        x509_parser::parse_x509_certificate(cert.as_ref()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "invalid CA certificate DER")
        })?;
        let alias = if idx == 0 {
            friendly_name.to_owned()
        } else {
            format!("{friendly_name}-{idx}")
        };
        let cert_bag = der_sequence(&[
            &oid_x509_cert,
            &der_explicit(0, &der_octet_string(cert.as_ref())),
        ]);
        let friendly_name_attr =
            der_sequence(&[&oid_friendly_name, &der_set(&[&der_bmp_string(&alias)])]);
        let bag_attrs = der_set(&[&friendly_name_attr, &trusted_key_usage_attr]);
        let safe_bag = der_sequence(&[&oid_cert_bag, &der_explicit(0, &cert_bag), &bag_attrs]);
        safe_bags.push(safe_bag);
    }

    let bag_refs: Vec<&[u8]> = safe_bags.iter().map(Vec::as_slice).collect();
    let safe_contents = der_sequence(&bag_refs);
    let safe_content_info = der_sequence(&[
        &oid_data,
        &der_explicit(0, &der_octet_string(&safe_contents)),
    ]);
    let authenticated_safe = der_sequence(&[&safe_content_info]);
    let auth_safe = der_sequence(&[
        &oid_data,
        &der_explicit(0, &der_octet_string(&authenticated_safe)),
    ]);

    let mut salt = [0u8; PKCS12_MAC_SALT_LEN];
    SystemRandom::new()
        .fill(&mut salt)
        .map_err(|_| io::Error::other("could not generate PKCS#12 MAC salt"))?;
    let mac_key = pkcs12_kdf_sha256(3, password, &salt, PKCS12_MAC_ITERATIONS, 32);
    let hmac_key = hmac::Key::new(hmac::HMAC_SHA256, &mac_key);
    let mac_tag = hmac::sign(&hmac_key, &authenticated_safe);

    let sha256_alg = der_sequence(&[&oid_sha256, &der_null()]);
    let digest_info = der_sequence(&[&sha256_alg, &der_octet_string(mac_tag.as_ref())]);
    let mac_data = der_sequence(&[
        &digest_info,
        &der_octet_string(&salt),
        &der_integer_u64(u64::from(PKCS12_MAC_ITERATIONS)),
    ]);

    Ok(der_sequence(&[&der_integer_u64(3), &auth_safe, &mac_data]))
}

fn build_onboarding_zip(
    name: &str,
    host: &str,
    port: u16,
    enrollment_port: u16,
    ca_pem: &[u8],
) -> io::Result<Vec<u8>> {
    let p12_bytes = encode_pkcs12_truststore(
        ca_pem,
        &format!("rusty-tak-{name}"),
        ONBOARDING_TRUSTSTORE_PASSWORD,
    )?;
    let escaped_name = xml_escape(name);
    let escaped_host = xml_escape(host);
    let folder = format!("rusty-tak-{name}");
    let truststore_file = format!("truststore-{name}.p12");
    let truststore_zip_entry = format!("{folder}/{truststore_file}");
    let pref_zip_entry = format!("{folder}/preference.pref");
    let escaped_truststore_zip_entry = xml_escape(&truststore_zip_entry);
    let escaped_pref_zip_entry = xml_escape(&pref_zip_entry);
    let device_ca_location =
        xml_escape(&format!("/storage/emulated/0/atak/cert/{truststore_file}"));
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
            "    <Content ignore=\"false\" zipEntry=\"{truststore_entry}\"/>\n",
            "    <Content ignore=\"false\" zipEntry=\"{pref_entry}\"/>\n",
            "  </Contents>\n",
            "</MissionPackageManifest>\n"
        ),
        uid = uid,
        name = escaped_name,
        truststore_entry = escaped_truststore_zip_entry,
        pref_entry = escaped_pref_zip_entry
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
            "    <entry key=\"caLocation0\" class=\"class java.lang.String\">{ca_location}</entry>\n",
            "    <entry key=\"caPassword0\" class=\"class java.lang.String\">{ca_password}</entry>\n",
            "    <entry key=\"enrollForCertificateWithTrust0\" class=\"class java.lang.Boolean\">true</entry>\n",
            "    <entry key=\"useAuth0\" class=\"class java.lang.Boolean\">false</entry>\n",
            "  </preference>\n",
            "  <preference version=\"1\" name=\"com.atakmap.app_preferences\">\n",
            "    <entry key=\"displayServerConnectionWidget\" class=\"class java.lang.Boolean\">true</entry>\n",
            "    <entry key=\"caLocation\" class=\"class java.lang.String\">{ca_location}</entry>\n",
            "    <entry key=\"caPassword\" class=\"class java.lang.String\">{ca_password}</entry>\n",
            "    <entry key=\"enrollForCertificateWithTrust\" class=\"class java.lang.Boolean\">true</entry>\n",
            "    <entry key=\"enrollmentPort\" class=\"class java.lang.Integer\">{enrollment_port}</entry>\n",
            "  </preference>\n",
            "</preferences>\n"
        ),
        name = escaped_name,
        host = escaped_host,
        port = port,
        ca_location = device_ca_location,
        ca_password = ONBOARDING_TRUSTSTORE_PASSWORD,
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
            .start_file(&truststore_zip_entry, options)
            .map_err(io::Error::other)?;
        writer.write_all(&p12_bytes)?;
        writer
            .start_file(&pref_zip_entry, options)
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
    let enrollment_port = match parse_port("enrollmentPort", DEFAULT_ENROLLMENT_PORT) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair, KeyUsagePurpose};

    fn parse_der_tlv(input: &[u8]) -> (u8, &[u8], &[u8]) {
        assert!(input.len() >= 2, "truncated DER TLV");
        let tag = input[0];
        let (len, header_len) = if input[1] < 0x80 {
            (usize::from(input[1]), 2)
        } else {
            let count = usize::from(input[1] & 0x7f);
            assert!(count > 0 && count <= std::mem::size_of::<usize>());
            assert!(input.len() >= 2 + count);
            let mut len = 0usize;
            for &b in &input[2..2 + count] {
                len = (len << 8) | usize::from(b);
            }
            (len, 2 + count)
        };
        assert!(
            input.len() >= header_len + len,
            "DER TLV length exceeds buffer"
        );
        (
            tag,
            &input[header_len..header_len + len],
            &input[header_len + len..],
        )
    }

    fn make_test_ca_pem() -> (String, Vec<u8>) {
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        let key = KeyPair::generate().unwrap();
        let cert = params.self_signed(&key).unwrap();
        (cert.pem(), cert.der().to_vec())
    }

    #[test]
    fn pkcs12_truststore_encodes_valid_rfc7292_structure_and_mac() {
        let (ca_pem, ca_der) = make_test_ca_pem();
        let p12 = encode_pkcs12_truststore(
            ca_pem.as_bytes(),
            "rusty-tak-unit",
            ONBOARDING_TRUSTSTORE_PASSWORD,
        )
        .unwrap();

        // PFX ::= SEQUENCE { version INTEGER(3), authSafe ContentInfo, macData MacData }
        let (tag, pfx_body, rest) = parse_der_tlv(&p12);
        assert_eq!(tag, 0x30);
        assert!(rest.is_empty());

        let (ver_tag, ver_val, rem) = parse_der_tlv(pfx_body);
        assert_eq!((ver_tag, ver_val), (0x02, &[3u8][..]));

        let (as_tag, auth_safe_body, rem) = parse_der_tlv(rem);
        assert_eq!(as_tag, 0x30);
        let (oid_tag, oid_val, as_rem) = parse_der_tlv(auth_safe_body);
        assert_eq!(oid_tag, 0x06);
        assert_eq!(oid_val, &der_oid(&[1, 2, 840, 113_549, 1, 7, 1])[2..]);
        let (exp_tag, exp_val, as_rem) = parse_der_tlv(as_rem);
        assert_eq!(exp_tag, 0xA0);
        assert!(as_rem.is_empty());
        let (os_tag, auth_safe_octets, os_rem) = parse_der_tlv(exp_val);
        assert_eq!(os_tag, 0x04);
        assert!(os_rem.is_empty());

        // MacData ::= SEQUENCE { mac DigestInfo, macSalt OCTET STRING, iterations INTEGER }
        let (md_tag, mac_data_body, rem) = parse_der_tlv(rem);
        assert_eq!(md_tag, 0x30);
        assert!(rem.is_empty());

        let (di_tag, digest_info_body, md_rem) = parse_der_tlv(mac_data_body);
        assert_eq!(di_tag, 0x30);
        let (alg_tag, alg_body, di_rem) = parse_der_tlv(digest_info_body);
        assert_eq!(alg_tag, 0x30);
        let (alg_oid_tag, alg_oid_val, _) = parse_der_tlv(alg_body);
        assert_eq!(alg_oid_tag, 0x06);
        assert_eq!(
            alg_oid_val,
            &der_oid(&[2, 16, 840, 1, 101, 3, 4, 2, 1])[2..]
        );
        let (dig_tag, mac_digest, di_rem) = parse_der_tlv(di_rem);
        assert_eq!(dig_tag, 0x04);
        assert_eq!(mac_digest.len(), 32);
        assert!(di_rem.is_empty());

        let (salt_tag, salt, md_rem) = parse_der_tlv(md_rem);
        assert_eq!(salt_tag, 0x04);
        assert_eq!(salt.len(), PKCS12_MAC_SALT_LEN);
        let (iter_tag, iter_val, md_rem) = parse_der_tlv(md_rem);
        assert_eq!(iter_tag, 0x02);
        assert_eq!(iter_val, &[0x27, 0x10]); // 10000
        assert!(md_rem.is_empty());

        // Independently recompute and verify HMAC-SHA256 MAC over authSafe content octets.
        let mac_key = pkcs12_kdf_sha256(
            3,
            ONBOARDING_TRUSTSTORE_PASSWORD,
            salt,
            PKCS12_MAC_ITERATIONS,
            32,
        );
        let hmac_key = hmac::Key::new(hmac::HMAC_SHA256, &mac_key);
        assert!(hmac::verify(&hmac_key, auth_safe_octets, mac_digest).is_ok());

        // Verify CA cert DER, friendlyName OID, trustedKeyUsage OID, and anyExtendedKeyUsage OID are embedded.
        assert!(
            auth_safe_octets
                .windows(ca_der.len())
                .any(|w| w == ca_der.as_slice())
        );
        let oid_friendly = der_oid(&[1, 2, 840, 113_549, 1, 9, 20]);
        let oid_tku = der_oid(&[2, 16, 840, 1, 113_894, 746_875, 1, 1]);
        let oid_any_eku = der_oid(&[2, 5, 29, 37, 0]);
        assert!(
            auth_safe_octets
                .windows(oid_friendly.len())
                .any(|w| w == oid_friendly.as_slice())
        );
        assert!(
            auth_safe_octets
                .windows(oid_tku.len())
                .any(|w| w == oid_tku.as_slice())
        );
        assert!(
            auth_safe_octets
                .windows(oid_any_eku.len())
                .any(|w| w == oid_any_eku.as_slice())
        );
    }

    #[test]
    fn pkcs12_truststore_rejects_empty_or_invalid_pem() {
        let err =
            encode_pkcs12_truststore(b"", "empty", ONBOARDING_TRUSTSTORE_PASSWORD).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        let err = encode_pkcs12_truststore(
            b"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
            "bad",
            ONBOARDING_TRUSTSTORE_PASSWORD,
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn pkcs12_truststore_verified_by_keytool_and_openssl_when_available() {
        let (ca_pem, _) = make_test_ca_pem();
        let zip_bytes = build_onboarding_zip(
            "verify-ca",
            "tak.example.test",
            8089,
            8446,
            ca_pem.as_bytes(),
        )
        .unwrap();
        let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes)).unwrap();
        let mut p12_bytes = Vec::new();
        std::io::Read::read_to_end(
            &mut archive
                .by_name("rusty-tak-verify-ca/truststore-verify-ca.p12")
                .unwrap(),
            &mut p12_bytes,
        )
        .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let p12_path = dir.path().join("truststore-verify-ca.p12");
        std::fs::write(&p12_path, &p12_bytes).unwrap();

        if let Ok(output) = std::process::Command::new("keytool")
            .args(["-list", "-v", "-storetype", "PKCS12", "-keystore"])
            .arg(&p12_path)
            .args(["-storepass", ONBOARDING_TRUSTSTORE_PASSWORD])
            .output()
        {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success(),
                "keytool failed: stdout={stdout}\nstderr={stderr}"
            );
            assert!(
                stdout.contains("1 entry"),
                "keytool must report 1 entry: {stdout}"
            );
            assert!(
                stdout.contains("Entry type: trustedCertEntry"),
                "keytool must report trustedCertEntry: {stdout}"
            );
            let bad_pw = std::process::Command::new("keytool")
                .args(["-list", "-storetype", "PKCS12", "-keystore"])
                .arg(&p12_path)
                .args(["-storepass", "wrongpass"])
                .output()
                .unwrap();
            assert!(
                !bad_pw.status.success(),
                "keytool must reject wrong password"
            );
        }

        let openssl_bin =
            if std::path::Path::new("/opt/homebrew/opt/openssl@3/bin/openssl").exists() {
                "/opt/homebrew/opt/openssl@3/bin/openssl"
            } else {
                "openssl"
            };
        if let Ok(output) = std::process::Command::new(openssl_bin)
            .args(["pkcs12", "-info", "-nokeys", "-in"])
            .arg(&p12_path)
            .args(["-passin", &format!("pass:{ONBOARDING_TRUSTSTORE_PASSWORD}")])
            .output()
        {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let combined = format!("{stdout}\n{stderr}");
            assert!(output.status.success(), "openssl pkcs12 failed: {combined}");
            assert!(
                combined.contains("MAC verified OK")
                    || combined.contains("MAC: sha256, Iteration 10000"),
                "openssl must verify SHA-256 MAC: {combined}"
            );
            assert!(
                combined.contains("Any Extended Key Usage")
                    || combined.contains("2.16.840.1.113894.746875.1.1"),
                "openssl must report Oracle trustedKeyUsage (Any Extended Key Usage): {combined}"
            );
            let bad_pw = std::process::Command::new(openssl_bin)
                .args(["pkcs12", "-info", "-nokeys", "-in"])
                .arg(&p12_path)
                .args(["-passin", "pass:wrongpass"])
                .output()
                .unwrap();
            assert!(
                !bad_pw.status.success(),
                "openssl must reject wrong password"
            );
        }
    }
}
