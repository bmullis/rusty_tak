//! Opt-in SQLite WAL channel-scoped video feed catalog and Marti `/Marti/vcm` endpoints.
//!
//! Stores live video stream endpoint metadata (RTSP, HLS, RTMP, SRT, etc.) without
//! embedding a media relay inside Rusty TAK. Enforces strict URL scheme allowlisting,
//! rejects embedded credentials (`user:pass@`), bounds total catalog size, and enforces
//! Rusty TAK's mutual-TLS and directional-channel authorization model on every request.
//! All runtime reads and writes fail closed with HTTP `503` if the store is missing,
//! corrupted, or unavailable.
use crate::{
    channel, device,
    https::{Request, Response},
};
use roxmltree::{Document, Node, ParsingOptions};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, TransactionBehavior, params, types::Value as SqlValue,
};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs, io,
    net::Ipv6Addr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Maximum number of feeds persisted in the video feed catalog.
pub const MAX_VIDEO_FEEDS: usize = 1_000;
/// Maximum accepted HTTP request body size for `/Marti/vcm` writes (64 KiB).
pub const MAX_VCM_BODY_BYTES: usize = 64 * 1024;
/// Maximum number of `<feed>` elements accepted in a single `/Marti/vcm` write.
const MAX_VCM_BATCH_FEEDS: usize = 50;
/// Maximum feed UID length in bytes.
const MAX_UID_LEN: usize = 128;
/// Maximum feed alias length in characters.
const MAX_ALIAS_LEN: usize = 128;
/// Maximum stream URL length in bytes.
const MAX_URL_LEN: usize = 1_024;
/// Maximum host length in bytes.
const MAX_HOST_LEN: usize = 255;
/// Maximum path length in bytes.
const MAX_PATH_LEN: usize = 512;

/// Strict allowlist of supported video stream URL schemes.
pub const ALLOWED_PROTOCOLS: &[&str] = &[
    "rtsp", "rtsps", "http", "https", "rtmp", "rtmps", "srt", "udp", "tcp",
];

const SCHEMA_SQL: &str = "
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS video_meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS video_feeds (
    uid TEXT PRIMARY KEY,
    alias TEXT NOT NULL,
    protocol TEXT NOT NULL,
    url TEXT NOT NULL,
    host TEXT NOT NULL,
    port INTEGER CHECK (port IS NULL OR (port >= 1 AND port <= 65535)),
    path TEXT NOT NULL,
    active INTEGER NOT NULL CHECK (active IN (0, 1)),
    channel TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_video_feeds_channel_active ON video_feeds(channel, active);
COMMIT;
";

fn io_error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Structured error for video store operations so store failures always map to HTTP 503.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    Invalid(String),
    Forbidden(&'static str),
    NotFound,
    Conflict(&'static str),
    Unavailable,
}

impl StoreError {
    pub fn status(&self) -> u16 {
        match self {
            Self::Invalid(_) => 400,
            Self::Forbidden(_) => 403,
            Self::NotFound => 404,
            Self::Conflict(_) => 409,
            Self::Unavailable => 503,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Invalid(msg) => msg,
            Self::Forbidden(msg) | Self::Conflict(msg) => msg,
            Self::NotFound => "Unknown video feed.",
            Self::Unavailable => "Video feed store is temporarily unavailable.",
        }
    }
}

/// One persisted video feed record in the catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Feed {
    pub uid: String,
    pub alias: String,
    pub protocol: String,
    pub url: String,
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
    pub active: bool,
    pub channel: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Validated input for creating or updating a video feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedInput {
    pub uid: String,
    pub alias: String,
    pub url: String,
    pub channel: String,
    pub active: bool,
}

/// Summary counts for the Operator Admin Console status endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub total: u64,
    pub active: u64,
}

/// Parsed and validated components of a video stream URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUrl {
    pub protocol: String,
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
    pub url: String,
}

/// Validate a feed UID (1–128 ASCII letters, digits, dots, underscores, or hyphens; never `.` or `..`).
pub fn validate_uid(raw: &str) -> Result<String, String> {
    if raw.is_empty()
        || raw.len() > MAX_UID_LEN
        || raw == "."
        || raw == ".."
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(
            "Feed UID must be 1-128 ASCII letters, digits, dots, underscores, or hyphens.".into(),
        );
    }
    Ok(raw.to_owned())
}

/// Validate a feed display alias (1–128 non-control characters after trimming).
pub fn validate_alias(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_ALIAS_LEN
        || trimmed
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{FFFE}' | '\u{FFFF}'))
    {
        return Err("Feed alias must be 1-128 non-control characters.".into());
    }
    Ok(trimmed.to_owned())
}

fn validate_host_label(host: &str) -> bool {
    if host.is_empty() || host.len() > MAX_HOST_LEN {
        return false;
    }
    if host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn parse_port(raw: &str) -> Result<u16, String> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err("URL port must be a valid integer between 1 and 65535.".into());
    }
    let port: u16 = raw
        .parse()
        .map_err(|_| "URL port must be between 1 and 65535.".to_owned())?;
    if port == 0 {
        return Err("URL port must be between 1 and 65535.".into());
    }
    Ok(port)
}

/// Strictly validate a video stream URL against the scheme allowlist, rejecting
/// whitespace, control characters, unsafe schemes (`javascript:`, `file:`, `data:`),
/// and embedded credentials (`user:pass@` or `user@`).
pub fn parse_and_validate_url(raw: &str) -> Result<ParsedUrl, String> {
    if raw.is_empty() || raw.len() > MAX_URL_LEN {
        return Err("Stream URL must be 1-1024 characters.".into());
    }
    if raw.chars().any(|c| {
        c.is_control() || c.is_whitespace() || matches!(c, '\\' | '<' | '>' | '"' | '\'' | '`')
    }) {
        return Err(
            "Stream URL contains forbidden whitespace, control, or markup characters.".into(),
        );
    }
    let Some((scheme_raw, rest)) = raw.split_once("://") else {
        return Err(
            "Stream URL must start with a supported scheme (rtsp, rtsps, http, https, rtmp, rtmps, srt, udp, tcp).".into(),
        );
    };
    let protocol = scheme_raw.to_ascii_lowercase();
    if !ALLOWED_PROTOCOLS.contains(&protocol.as_str()) {
        return Err(
            "Unsupported stream URL scheme. Allowed: rtsp, rtsps, http, https, rtmp, rtmps, srt, udp, tcp.".into(),
        );
    }
    if rest.contains('#') {
        return Err("Stream URL must not contain a fragment (#).".into());
    }
    let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let tail = &rest[authority_end..];
    if authority.is_empty() {
        return Err("Stream URL is missing a host.".into());
    }
    if authority.contains('@') {
        return Err("Stream URL must not contain embedded credentials.".into());
    }

    let (host, port) = if let Some(after_open) = authority.strip_prefix('[') {
        let Some(close) = after_open.find(']') else {
            return Err("Stream URL contains an unclosed IPv6 host literal.".into());
        };
        let ipv6_str = &after_open[..close];
        if ipv6_str.parse::<Ipv6Addr>().is_err() {
            return Err("Stream URL contains an invalid IPv6 host literal.".into());
        }
        let port_part = &after_open[close + 1..];
        let port = if port_part.is_empty() {
            None
        } else if let Some(p) = port_part.strip_prefix(':') {
            Some(parse_port(p)?)
        } else {
            return Err("Stream URL authority is malformed.".into());
        };
        (ipv6_str.to_owned(), port)
    } else {
        let mut parts = authority.split(':');
        let host_part = parts.next().unwrap_or("");
        let port_part = parts.next();
        if parts.next().is_some() {
            return Err("Stream URL authority is malformed.".into());
        }
        if !validate_host_label(host_part) {
            return Err("Stream URL contains an invalid host.".into());
        }
        let port = match port_part {
            None => None,
            Some(p) => Some(parse_port(p)?),
        };
        (host_part.to_owned(), port)
    };

    let path_only = tail.split('?').next().unwrap_or("");
    if path_only.len() > MAX_PATH_LEN {
        return Err("Stream URL path exceeds maximum length.".into());
    }
    let canonical_url = format!("{protocol}://{authority}{tail}");
    Ok(ParsedUrl {
        protocol,
        host,
        port,
        path: path_only.to_owned(),
        url: canonical_url,
    })
}

/// Sanitize a string for safe XML 1.0 text emission.
fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\u{0000}'..='\u{0008}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000E}'..='\u{001F}'
            | '\u{FFFE}'
            | '\u{FFFF}' => {}
            other => out.push(other),
        }
    }
    out
}

/// Render an ATAK-compatible `<videoConnections>` XML document.
pub fn render_vcm_xml(feeds: &[Feed]) -> Vec<u8> {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<videoConnections>");
    for feed in feeds {
        let port = feed.port.map_or_else(|| "-1".to_owned(), |p| p.to_string());
        let active = if feed.active { "true" } else { "false" };
        let _ = write!(
            out,
            "\n  <feed>\
<active>{active}</active>\
<alias>{alias}</alias>\
<uid>{uid}</uid>\
<address>{address}</address>\
<port>{port}</port>\
<roverPort>-1</roverPort>\
<ignoreEmbeddedKLV>false</ignoreEmbeddedKLV>\
<path>{path}</path>\
<protocol>{protocol}</protocol>\
<timeout>5000</timeout>\
<buffer>-1</buffer>\
<url>{url}</url>\
</feed>",
            alias = escape_xml(&feed.alias),
            uid = escape_xml(&feed.uid),
            address = escape_xml(&feed.host),
            path = escape_xml(&feed.path),
            protocol = escape_xml(&feed.protocol),
            url = escape_xml(&feed.url),
        );
    }
    if !feeds.is_empty() {
        out.push('\n');
    }
    out.push_str("</videoConnections>\n");
    out.into_bytes()
}

struct ParsedXmlFeed {
    uid: String,
    alias: String,
    parsed_url: ParsedUrl,
    active: bool,
    channel: Option<String>,
}

fn contains_dtd_or_entity(xml: &str) -> bool {
    let lower = xml.to_ascii_lowercase();
    lower.contains("<!doctype") || lower.contains("<!entity")
}

fn child_text<'a>(node: Node<'a, 'a>, tag: &str) -> Result<Option<&'a str>, String> {
    let mut found: Option<&'a str> = None;
    for child in node
        .children()
        .filter(|c| c.is_element() && c.has_tag_name(tag))
    {
        if found.is_some() {
            return Err(format!("Duplicate <{tag}> element in feed XML."));
        }
        if child.children().any(|c| c.is_element()) {
            return Err(format!("Nested markup is not allowed inside <{tag}>."));
        }
        found = Some(child.text().unwrap_or(""));
    }
    Ok(found)
}

fn parse_xml_feed(node: Node<'_, '_>, path_uid: Option<&str>) -> Result<ParsedXmlFeed, String> {
    let xml_uid = child_text(node, "uid")?
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let raw_uid = match (path_uid, xml_uid) {
        (Some(p), Some(x)) if p != x => {
            return Err("Feed <uid> does not match URL path UID.".into());
        }
        (Some(p), _) => p,
        (None, Some(x)) => x,
        (None, None) => return Err("Missing required <uid> element.".into()),
    };
    let uid = validate_uid(raw_uid)?;

    let raw_alias =
        child_text(node, "alias")?.ok_or_else(|| "Missing required <alias> element.".to_owned())?;
    let alias = validate_alias(raw_alias)?;

    let active = match child_text(node, "active")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => true,
        Some(v) if v.eq_ignore_ascii_case("true") || v == "1" => true,
        Some(v) if v.eq_ignore_ascii_case("false") || v == "0" => false,
        Some(_) => return Err("<active> must be true or false.".into()),
    };

    let ch_elem = child_text(node, "channel")?
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let grp_elem = child_text(node, "group")?
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let channel = match (ch_elem, grp_elem) {
        (Some(a), Some(b)) if a != b => {
            return Err("Conflicting <channel> and <group> elements in feed XML.".into());
        }
        (Some(c), _) | (None, Some(c)) => {
            channel::validate_name(c).map_err(|e| e.to_string())?;
            Some(c.to_owned())
        }
        (None, None) => None,
    };

    let raw_url = child_text(node, "url")?.filter(|s| !s.is_empty());
    let raw_protocol = child_text(node, "protocol")?
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let raw_address = child_text(node, "address")?
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let raw_port = child_text(node, "port")?
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "-1" && *s != "0");
    let raw_path = child_text(node, "path")?
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let parsed_url = if let Some(url_str) = raw_url {
        let parsed = parse_and_validate_url(url_str)?;
        if let Some(proto) = raw_protocol
            && !proto.eq_ignore_ascii_case(&parsed.protocol)
        {
            return Err("<protocol> does not match URL scheme.".into());
        }
        if let Some(addr) = raw_address {
            let normalized = addr
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .unwrap_or(addr);
            if !normalized.eq_ignore_ascii_case(&parsed.host) {
                return Err("<address> does not match URL host.".into());
            }
        }
        if let Some(port_str) = raw_port {
            let port = parse_port(port_str)?;
            if let Some(url_port) = parsed.port
                && url_port != port
            {
                return Err("<port> does not match URL port.".into());
            }
        }
        parsed
    } else {
        let proto = raw_protocol
            .ok_or_else(|| "Missing <url> or <protocol>/<address>.".to_owned())?
            .to_ascii_lowercase();
        if !ALLOWED_PROTOCOLS.contains(&proto.as_str()) {
            return Err(
                "Unsupported stream protocol. Allowed: rtsp, rtsps, http, https, rtmp, rtmps, srt, udp, tcp.".into(),
            );
        }
        let addr = raw_address.ok_or_else(|| "Missing <address> element.".to_owned())?;
        if addr.contains(['/', '?', '#', '@', '\\'])
            || addr.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err("Invalid <address> element.".into());
        }
        let stripped = addr
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(addr);
        let host_fmt = if stripped.contains(':') {
            format!("[{stripped}]")
        } else {
            stripped.to_owned()
        };
        let port_fmt = match raw_port {
            None => String::new(),
            Some(p) => format!(":{}", parse_port(p)?),
        };
        let path_fmt = match raw_path {
            None => String::new(),
            Some(p) if p.starts_with('/') => p.to_owned(),
            Some(p) => format!("/{p}"),
        };
        let built = format!("{proto}://{host_fmt}{port_fmt}{path_fmt}");
        parse_and_validate_url(&built)?
    };

    Ok(ParsedXmlFeed {
        uid,
        alias,
        parsed_url,
        active,
        channel,
    })
}

fn parse_vcm_xml(body: &[u8], path_uid: Option<&str>) -> Result<Vec<ParsedXmlFeed>, String> {
    if body.is_empty() {
        return Err("Empty XML request body.".into());
    }
    if body.len() > MAX_VCM_BODY_BYTES {
        return Err("Request body exceeds 64 KiB limit.".into());
    }
    let xml = std::str::from_utf8(body).map_err(|_| "XML body must be valid UTF-8.".to_owned())?;
    if contains_dtd_or_entity(xml) {
        return Err("DOCTYPE and entity declarations are not allowed.".into());
    }
    let doc = Document::parse_with_options(
        xml,
        ParsingOptions {
            allow_dtd: false,
            ..ParsingOptions::default()
        },
    )
    .map_err(|_| "Malformed XML document.".to_owned())?;
    let root = doc.root_element();
    let feed_nodes: Vec<Node<'_, '_>> = if root.has_tag_name("videoConnections") {
        let mut nodes = Vec::new();
        for child in root.children().filter(|c| c.is_element()) {
            if !child.has_tag_name("feed") {
                return Err("Unexpected element inside <videoConnections>.".into());
            }
            nodes.push(child);
        }
        nodes
    } else if root.has_tag_name("feed") {
        vec![root]
    } else {
        return Err("Expected <videoConnections> or <feed> root element.".into());
    };
    if feed_nodes.is_empty() {
        return Err("At least one <feed> element is required.".into());
    }
    if feed_nodes.len() > MAX_VCM_BATCH_FEEDS {
        return Err("Too many <feed> elements in one request.".into());
    }
    if path_uid.is_some() && feed_nodes.len() != 1 {
        return Err("PUT /Marti/vcm/{uid} requires exactly one <feed> element.".into());
    }
    feed_nodes
        .into_iter()
        .map(|node| parse_xml_feed(node, path_uid))
        .collect()
}

fn percent_decode(raw: &str, form: bool) -> Result<String, String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut bytes = raw.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'%' => {
                let (Some(a), Some(b)) = (bytes.next(), bytes.next()) else {
                    return Err("Invalid percent-encoding.".into());
                };
                if !a.is_ascii_hexdigit() || !b.is_ascii_hexdigit() {
                    return Err("Invalid percent-encoding.".into());
                }
                let hex = [a, b];
                let s = std::str::from_utf8(&hex)
                    .map_err(|_| "Invalid percent-encoding.".to_owned())?;
                let val = u8::from_str_radix(s, 16)
                    .map_err(|_| "Invalid percent-encoding.".to_owned())?;
                out.push(val);
            }
            b'+' if form => out.push(b' '),
            other => out.push(other),
        }
    }
    String::from_utf8(out).map_err(|_| "Invalid UTF-8 in URL.".into())
}

fn parse_query(query: &str, allowed: &[&str]) -> Result<BTreeMap<String, String>, String> {
    let mut params = BTreeMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let Some((raw_key, raw_value)) = pair.split_once('=') else {
            return Err("Malformed query parameter.".into());
        };
        let key = percent_decode(raw_key, true)?;
        if !allowed.contains(&key.as_str()) {
            return Err("Unexpected query parameter.".into());
        }
        let value = percent_decode(raw_value, true)?;
        if params.insert(key, value).is_some() {
            return Err("Duplicate query parameter.".into());
        }
    }
    Ok(params)
}

/// Durable SQLite WAL video feed catalog store.
#[derive(Clone)]
pub struct Store {
    path: PathBuf,
    max_feeds: usize,
    write_lock: Arc<Mutex<()>>,
}

impl Store {
    /// Open an existing video feed store or initialize a new one at `path`.
    /// Fails closed if `path` is not a regular file, fails SQLite integrity checks,
    /// or has an unsupported schema.
    pub fn open_or_init(path: &Path) -> io::Result<Self> {
        let exists = match fs::symlink_metadata(path) {
            Ok(meta) => {
                if !meta.is_file() {
                    return Err(io_error("video store path must be a regular file"));
                }
                true
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(err),
        };

        let now = now_ms();
        if !exists {
            let db = Connection::open(path).map_err(io_error)?;
            db.busy_timeout(Duration::from_secs(5)).map_err(io_error)?;
            let _: String = db
                .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))
                .map_err(io_error)?;
            db.execute_batch(SCHEMA_SQL).map_err(io_error)?;
            db.execute(
                "INSERT INTO video_meta (id, schema_version, updated_at_ms) VALUES (1, 1, ?1)",
                [now],
            )
            .map_err(io_error)?;
            crate::audit::record("video_store", "initialized", None, None);
        } else {
            let db = open_db(path, false)?;
            verify_integrity_and_schema(&db)?;
            let mode: String = db
                .query_row("PRAGMA journal_mode", [], |r| r.get(0))
                .map_err(io_error)?;
            drop(db);
            if !mode.eq_ignore_ascii_case("wal")
                && let Ok(writer) = open_db(path, true)
            {
                let _ =
                    writer.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0));
            }
        }

        Ok(Self {
            path: path.to_path_buf(),
            max_feeds: MAX_VIDEO_FEEDS,
            write_lock: Arc::new(Mutex::new(())),
        })
    }

    /// Explicitly initialize a video store (alias for `open_or_init`).
    pub fn init(path: &Path) -> io::Result<Self> {
        Self::open_or_init(path)
    }

    /// Open an already-initialized video store without creating a new file.
    /// Fails closed if the store does not exist, fails integrity checks, or has an invalid schema.
    pub fn open_existing(path: &Path) -> io::Result<Self> {
        let db = open_db(path, false)?;
        verify_integrity_and_schema(&db)?;
        Ok(Self {
            path: path.to_path_buf(),
            max_feeds: MAX_VIDEO_FEEDS,
            write_lock: Arc::new(Mutex::new(())),
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Configure a custom maximum feed cap (primarily for deterministic testing).
    pub fn with_max_feeds(mut self, max_feeds: usize) -> io::Result<Self> {
        if max_feeds == 0 || max_feeds > MAX_VIDEO_FEEDS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "max_feeds must be between 1 and MAX_VIDEO_FEEDS",
            ));
        }
        self.max_feeds = max_feeds;
        Ok(self)
    }

    fn connect(&self, write: bool) -> Result<Connection, StoreError> {
        let db = open_db(&self.path, write).map_err(|_| StoreError::Unavailable)?;
        verify_schema(&db).map_err(|_| StoreError::Unavailable)?;
        Ok(db)
    }

    /// Return summary counts (total and active feeds) for Admin Console overview.
    pub fn status(&self) -> Result<Status, StoreError> {
        let db = self.connect(false)?;
        let (total, active): (i64, i64) = db
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN active = 1 THEN 1 ELSE 0 END), 0) FROM video_feeds",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|_| StoreError::Unavailable)?;
        Ok(Status {
            total: u64::try_from(total).unwrap_or(0),
            active: u64::try_from(active).unwrap_or(0),
        })
    }

    /// List all feeds across all channels (Admin Console and local CLI).
    pub fn list_all(&self) -> Result<Vec<Feed>, StoreError> {
        let db = self.connect(false)?;
        let mut stmt = db
            .prepare(
                "SELECT uid, alias, protocol, url, host, port, path, active, channel, created_at_ms, updated_at_ms
                 FROM video_feeds
                 ORDER BY channel ASC, alias ASC, uid ASC",
            )
            .map_err(|_| StoreError::Unavailable)?;
        let rows = stmt
            .query_map([], map_feed_row)
            .map_err(|_| StoreError::Unavailable)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| StoreError::Unavailable)
    }

    /// List active feeds restricted strictly to `channels`.
    /// Connects and validates the store first so corrupt/missing stores always fail closed.
    pub fn list_active_for_channels(&self, channels: &[String]) -> Result<Vec<Feed>, StoreError> {
        let db = self.connect(false)?;
        if channels.is_empty() {
            return Ok(Vec::new());
        }
        let mut sql = String::from(
            "SELECT uid, alias, protocol, url, host, port, path, active, channel, created_at_ms, updated_at_ms
             FROM video_feeds
             WHERE active = 1 AND channel IN (",
        );
        let mut args = Vec::with_capacity(channels.len());
        for (i, ch) in channels.iter().enumerate() {
            if i > 0 {
                sql.push(',');
            }
            let _ = write!(sql, "?{}", i + 1);
            args.push(SqlValue::Text(ch.clone()));
        }
        sql.push_str(") ORDER BY channel ASC, alias ASC, uid ASC");
        let mut stmt = db.prepare(&sql).map_err(|_| StoreError::Unavailable)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args.iter()), map_feed_row)
            .map_err(|_| StoreError::Unavailable)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| StoreError::Unavailable)
    }

    /// Fetch a single feed by UID.
    pub fn get(&self, uid: &str) -> Result<Option<Feed>, StoreError> {
        let uid = validate_uid(uid).map_err(StoreError::Invalid)?;
        let db = self.connect(false)?;
        db.query_row(
            "SELECT uid, alias, protocol, url, host, port, path, active, channel, created_at_ms, updated_at_ms
             FROM video_feeds WHERE uid = ?1",
            [uid],
            map_feed_row,
        )
        .optional()
        .map_err(|_| StoreError::Unavailable)
    }

    /// Create or update one feed without per-caller channel authorization (for CLI/Admin).
    /// Returns `(Feed, created)`.
    pub fn upsert(&self, input: &FeedInput) -> Result<(Feed, bool), StoreError> {
        let uid = validate_uid(&input.uid).map_err(StoreError::Invalid)?;
        let alias = validate_alias(&input.alias).map_err(StoreError::Invalid)?;
        let parsed = parse_and_validate_url(&input.url).map_err(StoreError::Invalid)?;
        channel::validate_name(&input.channel).map_err(|e| StoreError::Invalid(e.to_string()))?;

        let validated = ValidatedFeedWrite {
            uid,
            alias,
            parsed,
            active: input.active,
            channel: input.channel.clone(),
        };
        let (mut feeds, any_created) = self.upsert_batch_authorized(&[validated], |_| Ok(()))?;
        Ok((feeds.pop().expect("single feed"), any_created))
    }

    /// Toggle the `active` status of an existing feed.
    pub fn set_active(&self, uid: &str, active: bool) -> Result<Feed, StoreError> {
        let uid = validate_uid(uid).map_err(StoreError::Invalid)?;
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| StoreError::Unavailable)?;
        let now = now_ms();
        let changed = tx
            .execute(
                "UPDATE video_feeds SET active = ?2, updated_at_ms = ?3 WHERE uid = ?1",
                params![uid, active, now],
            )
            .map_err(|_| StoreError::Unavailable)?;
        if changed == 0 {
            return Err(StoreError::NotFound);
        }
        let feed = tx
            .query_row(
                "SELECT uid, alias, protocol, url, host, port, path, active, channel, created_at_ms, updated_at_ms
                 FROM video_feeds WHERE uid = ?1",
                [&uid],
                map_feed_row,
            )
            .map_err(|_| StoreError::Unavailable)?;
        tx.commit().map_err(|_| StoreError::Unavailable)?;
        Ok(feed)
    }

    /// Delete a feed by UID without channel check (for CLI/Admin). Returns `Ok(true)` if deleted.
    pub fn delete(&self, uid: &str) -> Result<bool, StoreError> {
        let uid = validate_uid(uid).map_err(StoreError::Invalid)?;
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| StoreError::Unavailable)?;
        let changed = tx
            .execute("DELETE FROM video_feeds WHERE uid = ?1", [&uid])
            .map_err(|_| StoreError::Unavailable)?;
        tx.commit().map_err(|_| StoreError::Unavailable)?;
        Ok(changed > 0)
    }

    fn delete_authorized(
        &self,
        uid: &str,
        authorize_existing_channel: impl Fn(&str) -> Result<(), StoreError>,
    ) -> Result<bool, StoreError> {
        let uid = validate_uid(uid).map_err(StoreError::Invalid)?;
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| StoreError::Unavailable)?;
        let existing_channel: Option<String> = tx
            .query_row(
                "SELECT channel FROM video_feeds WHERE uid = ?1",
                [&uid],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| StoreError::Unavailable)?;
        let Some(existing_channel) = existing_channel else {
            return Ok(false);
        };
        authorize_existing_channel(&existing_channel)?;
        tx.execute("DELETE FROM video_feeds WHERE uid = ?1", [&uid])
            .map_err(|_| StoreError::Unavailable)?;
        tx.commit().map_err(|_| StoreError::Unavailable)?;
        Ok(true)
    }

    fn upsert_batch_authorized(
        &self,
        items: &[ValidatedFeedWrite],
        authorize_existing_channel: impl Fn(&str) -> Result<(), StoreError>,
    ) -> Result<(Vec<Feed>, bool), StoreError> {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| StoreError::Unavailable)?;
        let now = now_ms();
        let mut total: i64 = tx
            .query_row("SELECT COUNT(*) FROM video_feeds", [], |r| r.get(0))
            .map_err(|_| StoreError::Unavailable)?;
        let mut saved = Vec::with_capacity(items.len());
        let mut any_created = false;

        for item in items {
            let existing: Option<(String, i64)> = tx
                .query_row(
                    "SELECT channel, created_at_ms FROM video_feeds WHERE uid = ?1",
                    [&item.uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|_| StoreError::Unavailable)?;

            let created_at_ms = match existing {
                Some((existing_channel, created_ms)) => {
                    authorize_existing_channel(&existing_channel)?;
                    created_ms
                }
                None => {
                    if total >= self.max_feeds as i64 {
                        return Err(StoreError::Conflict(
                            "Video feed catalog has reached its maximum capacity.",
                        ));
                    }
                    total += 1;
                    any_created = true;
                    now
                }
            };

            tx.execute(
                "INSERT INTO video_feeds
                 (uid, alias, protocol, url, host, port, path, active, channel, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(uid) DO UPDATE SET
                   alias = excluded.alias,
                   protocol = excluded.protocol,
                   url = excluded.url,
                   host = excluded.host,
                   port = excluded.port,
                   path = excluded.path,
                   active = excluded.active,
                   channel = excluded.channel,
                   updated_at_ms = excluded.updated_at_ms",
                params![
                    item.uid,
                    item.alias,
                    item.parsed.protocol,
                    item.parsed.url,
                    item.parsed.host,
                    item.parsed.port.map(i64::from),
                    item.parsed.path,
                    item.active,
                    item.channel,
                    created_at_ms,
                    now,
                ],
            )
            .map_err(|_| StoreError::Unavailable)?;

            saved.push(Feed {
                uid: item.uid.clone(),
                alias: item.alias.clone(),
                protocol: item.parsed.protocol.clone(),
                url: item.parsed.url.clone(),
                host: item.parsed.host.clone(),
                port: item.parsed.port,
                path: item.parsed.path.clone(),
                active: item.active,
                channel: item.channel.clone(),
                created_at_ms,
                updated_at_ms: now,
            });
        }

        tx.commit().map_err(|_| StoreError::Unavailable)?;
        Ok((saved, any_created))
    }

    /// Handle authenticated Marti `/Marti/vcm` and `/Marti/vcm/{uid}` HTTPS requests.
    pub fn route(&self, devices: &device::Store, request: &Request) -> Response {
        let (path, query) = request
            .target
            .split_once('?')
            .unwrap_or((request.target.as_str(), ""));
        let path_uid = if path == "/Marti/vcm" {
            None
        } else if let Some(raw_uid) = path.strip_prefix("/Marti/vcm/") {
            if raw_uid.is_empty() || raw_uid.contains('/') {
                return Response::empty(404);
            }
            match percent_decode(raw_uid, false) {
                Ok(uid) => Some(uid),
                Err(_) => return Response::empty(400),
            }
        } else {
            return Response::empty(404);
        };

        let identity = match request.authorized_device(devices) {
            Ok(id) => id,
            Err(err) => {
                if request.verified_client_leaf.is_none() {
                    crate::audit::record("video_vcm", "unauthenticated", None, None);
                    return Response::empty(401);
                }
                let peer = request
                    .verified_client_leaf
                    .as_deref()
                    .map(device::identity);
                if err.kind() == io::ErrorKind::PermissionDenied {
                    crate::audit::record(
                        "video_vcm",
                        "forbidden",
                        peer.as_deref(),
                        peer.as_deref(),
                    );
                    return Response::empty(403);
                }
                crate::audit::record("video_vcm", "unavailable", peer.as_deref(), peer.as_deref());
                return Response::empty(503);
            }
        };

        let Ok(is_admin) = devices.is_admin(&identity) else {
            crate::audit::record("video_vcm", "unavailable", Some(&identity), Some(&identity));
            return Response::empty(503);
        };
        let Ok(viewer_grants) = devices.viewer_grants(&identity) else {
            crate::audit::record("video_vcm", "unavailable", Some(&identity), Some(&identity));
            return Response::empty(503);
        };

        match request.method.as_str() {
            "GET" => self.handle_vcm_get(&identity, path_uid.as_deref(), &viewer_grants),
            "POST" => {
                if path_uid.is_some() {
                    return Response::empty(405);
                }
                self.handle_vcm_write(
                    &identity,
                    is_admin,
                    None,
                    query,
                    &request.body,
                    &viewer_grants,
                )
            }
            "PUT" => self.handle_vcm_write(
                &identity,
                is_admin,
                path_uid.as_deref(),
                query,
                &request.body,
                &viewer_grants,
            ),
            "DELETE" => self.handle_vcm_delete(
                &identity,
                is_admin,
                path_uid.as_deref(),
                query,
                &viewer_grants,
            ),
            _ => Response::empty(405),
        }
    }

    fn handle_vcm_get(
        &self,
        identity: &str,
        path_uid: Option<&str>,
        viewer_grants: &channel::ViewerGrants,
    ) -> Response {
        let mut receive_channels: Vec<String> = viewer_grants
            .grants
            .iter()
            .filter(|&(_, (_, receive))| *receive)
            .map(|(ch, _)| ch.clone())
            .collect();
        receive_channels.sort();

        if let Some(uid) = path_uid {
            let Ok(uid) = validate_uid(uid) else {
                return Response::empty(400);
            };
            let feed = match self.get(&uid) {
                Ok(feed) => feed,
                Err(_) => {
                    crate::audit::record(
                        "video_store",
                        "unavailable",
                        Some(identity),
                        Some(identity),
                    );
                    return Response::empty(503);
                }
            };
            let Some(feed) =
                feed.filter(|f| f.active && receive_channels.iter().any(|ch| ch == &f.channel))
            else {
                return Response::empty(404);
            };
            return Response {
                status: 200,
                content_type: "application/xml; charset=utf-8",
                body: render_vcm_xml(&[feed]),
                headers: vec![],
            };
        }

        match self.list_active_for_channels(&receive_channels) {
            Ok(feeds) => Response {
                status: 200,
                content_type: "application/xml; charset=utf-8",
                body: render_vcm_xml(&feeds),
                headers: vec![],
            },
            Err(_) => {
                crate::audit::record("video_store", "unavailable", Some(identity), Some(identity));
                Response::empty(503)
            }
        }
    }

    fn handle_vcm_write(
        &self,
        identity: &str,
        is_admin: bool,
        path_uid: Option<&str>,
        query: &str,
        body: &[u8],
        viewer_grants: &channel::ViewerGrants,
    ) -> Response {
        if body.len() > MAX_VCM_BODY_BYTES {
            crate::audit::record("video_feed_upsert", "rejected", None, Some(identity));
            return Response::empty(413);
        }
        let query_params = match parse_query(query, &["channel", "group"]) {
            Ok(p) => p,
            Err(_) => {
                crate::audit::record("video_feed_upsert", "rejected", None, Some(identity));
                return Response::empty(400);
            }
        };
        let query_channel = match (
            query_params
                .get("channel")
                .map(String::as_str)
                .filter(|s| !s.is_empty()),
            query_params
                .get("group")
                .map(String::as_str)
                .filter(|s| !s.is_empty()),
        ) {
            (Some(a), Some(b)) if a != b => {
                crate::audit::record("video_feed_upsert", "rejected", None, Some(identity));
                return Response::empty(400);
            }
            (Some(c), _) | (None, Some(c)) => {
                if channel::validate_name(c).is_err() {
                    crate::audit::record("video_feed_upsert", "rejected", None, Some(identity));
                    return Response::empty(400);
                }
                Some(c)
            }
            (None, None) => None,
        };

        let parsed_feeds = match parse_vcm_xml(body, path_uid) {
            Ok(feeds) => feeds,
            Err(_) => {
                crate::audit::record("video_feed_upsert", "rejected", None, Some(identity));
                return Response::empty(400);
            }
        };

        let mut writes = Vec::with_capacity(parsed_feeds.len());
        for parsed in parsed_feeds {
            let resolved_channel = match (parsed.channel.as_deref(), query_channel) {
                (Some(a), Some(b)) if a != b => {
                    crate::audit::record(
                        "video_feed_upsert",
                        "rejected",
                        Some(&device::identity(parsed.uid.as_bytes())),
                        Some(identity),
                    );
                    return Response::empty(400);
                }
                (Some(ch), _) | (None, Some(ch)) => ch.to_owned(),
                (None, None) => {
                    if !is_admin && viewer_grants.send_channels.len() == 1 {
                        viewer_grants.send_channels[0].clone()
                    } else {
                        crate::audit::record(
                            "video_feed_upsert",
                            "rejected",
                            Some(&device::identity(parsed.uid.as_bytes())),
                            Some(identity),
                        );
                        return Response::empty(400);
                    }
                }
            };

            let target_allowed = is_admin
                || viewer_grants
                    .grants
                    .get(&resolved_channel)
                    .is_some_and(|(send, _)| *send);
            if !target_allowed {
                crate::audit::record(
                    "video_feed_upsert",
                    "forbidden",
                    Some(&device::identity(parsed.uid.as_bytes())),
                    Some(identity),
                );
                return Response::empty(403);
            }

            writes.push(ValidatedFeedWrite {
                uid: parsed.uid,
                alias: parsed.alias,
                parsed: parsed.parsed_url,
                active: parsed.active,
                channel: resolved_channel,
            });
        }

        let first_uid_hash = device::identity(writes[0].uid.as_bytes());
        let result = self.upsert_batch_authorized(&writes, |existing_channel| {
            let allowed = is_admin
                || viewer_grants
                    .grants
                    .get(existing_channel)
                    .is_some_and(|(send, _)| *send);
            if allowed {
                Ok(())
            } else {
                Err(StoreError::Forbidden(
                    "Not authorized to modify feeds in the existing channel.",
                ))
            }
        });

        match result {
            Ok((saved, any_created)) => {
                for feed in &saved {
                    crate::audit::record(
                        "video_feed_upsert",
                        "committed",
                        Some(&device::identity(feed.uid.as_bytes())),
                        Some(identity),
                    );
                }
                Response {
                    status: if any_created && saved.len() == 1 {
                        201
                    } else {
                        200
                    },
                    content_type: "application/xml; charset=utf-8",
                    body: render_vcm_xml(&saved),
                    headers: vec![],
                }
            }
            Err(StoreError::Forbidden(_)) => {
                crate::audit::record(
                    "video_feed_upsert",
                    "forbidden",
                    Some(&first_uid_hash),
                    Some(identity),
                );
                Response::empty(403)
            }
            Err(StoreError::Conflict(_)) => {
                crate::audit::record(
                    "video_feed_upsert",
                    "rejected",
                    Some(&first_uid_hash),
                    Some(identity),
                );
                Response::empty(409)
            }
            Err(StoreError::Invalid(_)) => {
                crate::audit::record(
                    "video_feed_upsert",
                    "rejected",
                    Some(&first_uid_hash),
                    Some(identity),
                );
                Response::empty(400)
            }
            Err(StoreError::NotFound) => Response::empty(404),
            Err(StoreError::Unavailable) => {
                crate::audit::record(
                    "video_store",
                    "unavailable",
                    Some(&first_uid_hash),
                    Some(identity),
                );
                Response::empty(503)
            }
        }
    }

    fn handle_vcm_delete(
        &self,
        identity: &str,
        is_admin: bool,
        path_uid: Option<&str>,
        query: &str,
        viewer_grants: &channel::ViewerGrants,
    ) -> Response {
        let query_params = match parse_query(query, &["uid"]) {
            Ok(p) => p,
            Err(_) => {
                crate::audit::record("video_feed_delete", "rejected", None, Some(identity));
                return Response::empty(400);
            }
        };
        let raw_uid = match (path_uid, query_params.get("uid").map(String::as_str)) {
            (Some(p), Some(q)) if p != q => {
                crate::audit::record("video_feed_delete", "rejected", None, Some(identity));
                return Response::empty(400);
            }
            (Some(u), _) | (None, Some(u)) => u,
            (None, None) => {
                crate::audit::record("video_feed_delete", "rejected", None, Some(identity));
                return Response::empty(400);
            }
        };
        let Ok(uid) = validate_uid(raw_uid) else {
            crate::audit::record("video_feed_delete", "rejected", None, Some(identity));
            return Response::empty(400);
        };
        let uid_hash = device::identity(uid.as_bytes());
        let result = self.delete_authorized(&uid, |existing_channel| {
            let allowed = is_admin
                || viewer_grants
                    .grants
                    .get(existing_channel)
                    .is_some_and(|(send, _)| *send);
            if allowed {
                Ok(())
            } else {
                Err(StoreError::Forbidden(
                    "Not authorized to delete feeds in this channel.",
                ))
            }
        });

        match result {
            Ok(true) => {
                crate::audit::record(
                    "video_feed_delete",
                    "removed",
                    Some(&uid_hash),
                    Some(identity),
                );
                Response::empty(200)
            }
            Ok(false) => {
                crate::audit::record(
                    "video_feed_delete",
                    "rejected",
                    Some(&uid_hash),
                    Some(identity),
                );
                Response::empty(404)
            }
            Err(StoreError::Forbidden(_)) => {
                crate::audit::record(
                    "video_feed_delete",
                    "forbidden",
                    Some(&uid_hash),
                    Some(identity),
                );
                Response::empty(403)
            }
            Err(StoreError::Invalid(_)) => Response::empty(400),
            Err(StoreError::NotFound) => Response::empty(404),
            Err(StoreError::Conflict(_)) => Response::empty(409),
            Err(StoreError::Unavailable) => {
                crate::audit::record(
                    "video_store",
                    "unavailable",
                    Some(&uid_hash),
                    Some(identity),
                );
                Response::empty(503)
            }
        }
    }
}

struct ValidatedFeedWrite {
    uid: String,
    alias: String,
    parsed: ParsedUrl,
    active: bool,
    channel: String,
}

fn map_feed_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Feed> {
    let port_raw: Option<i64> = row.get(5)?;
    let port = match port_raw {
        None => None,
        Some(p) => Some(u16::try_from(p).map_err(|_| {
            rusqlite::Error::FromSqlConversionFailure(
                5,
                rusqlite::types::Type::Integer,
                Box::new(io_error("port out of range")),
            )
        })?),
    };
    Ok(Feed {
        uid: row.get(0)?,
        alias: row.get(1)?,
        protocol: row.get(2)?,
        url: row.get(3)?,
        host: row.get(4)?,
        port,
        path: row.get(6)?,
        active: row.get(7)?,
        channel: row.get(8)?,
        created_at_ms: row.get(9)?,
        updated_at_ms: row.get(10)?,
    })
}

fn open_db(path: &Path, write: bool) -> io::Result<Connection> {
    let db = match Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE) {
        Ok(db) => db,
        Err(err) if !write => Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| io_error(err))?,
        Err(err) => return Err(io_error(err)),
    };
    db.busy_timeout(if write {
        Duration::from_secs(5)
    } else {
        Duration::from_secs(2)
    })
    .map_err(io_error)?;
    if !write {
        db.execute_batch("PRAGMA query_only = ON;")
            .map_err(io_error)?;
    }
    Ok(db)
}

fn verify_schema(db: &Connection) -> io::Result<()> {
    let version: i64 = db
        .query_row(
            "SELECT schema_version FROM video_meta WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .map_err(|_| io_error("unsupported or corrupted video store"))?;
    if version != 1 {
        return Err(io_error("unsupported video store schema version"));
    }
    db.prepare(
        "SELECT uid, alias, protocol, url, host, port, path, active, channel, created_at_ms, updated_at_ms FROM video_feeds",
    )
    .map_err(io_error)?;
    Ok(())
}

fn verify_integrity_and_schema(db: &Connection) -> io::Result<()> {
    let check: String = db
        .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
        .map_err(io_error)?;
    if !check.eq_ignore_ascii_case("ok") {
        return Err(io_error("video store failed SQLite integrity check"));
    }
    verify_schema(db)
}

/// Operator CLI: `video init|list|add|remove --store PATH ...`
pub fn command(args: &[String]) -> io::Result<()> {
    let usage = "Usage: video init --store PATH; video list --store PATH [--channel NAME]; video add --store PATH --uid UID --alias ALIAS --url URL --channel NAME [--inactive]; video remove --store PATH --uid UID";
    let Some((subcommand, rest)) = args.split_first() else {
        return Err(io_error(usage));
    };
    let mut store_path: Option<&str> = None;
    let mut uid: Option<&str> = None;
    let mut alias: Option<&str> = None;
    let mut url: Option<&str> = None;
    let mut ch: Option<&str> = None;
    let mut active = true;

    let mut i = 0;
    while i < rest.len() {
        let flag = rest[i].as_str();
        if flag == "--inactive" {
            active = false;
            i += 1;
            continue;
        }
        let Some(value) = rest.get(i + 1).map(String::as_str) else {
            return Err(io_error(usage));
        };
        match flag {
            "--store" if store_path.is_none() => store_path = Some(value),
            "--uid" if uid.is_none() => uid = Some(value),
            "--alias" if alias.is_none() => alias = Some(value),
            "--url" if url.is_none() => url = Some(value),
            "--channel" if ch.is_none() => ch = Some(value),
            _ => return Err(io_error(usage)),
        }
        i += 2;
    }

    let path = Path::new(store_path.ok_or_else(|| io_error(usage))?);
    match subcommand.as_str() {
        "init" => {
            if uid.is_some() || alias.is_some() || url.is_some() || ch.is_some() || !active {
                return Err(io_error(usage));
            }
            Store::init(path)?;
            Ok(())
        }
        "list" => {
            if uid.is_some() || alias.is_some() || url.is_some() || !active {
                return Err(io_error(usage));
            }
            if let Some(name) = ch {
                channel::validate_name(name)?;
            }
            let store = Store::open_existing(path)?;
            let feeds = store.list_all().map_err(|e| io_error(e.message()))?;
            for feed in feeds {
                if ch.is_none_or(|filter| filter == feed.channel) {
                    println!(
                        "{} channel={} active={} protocol={} alias={}",
                        feed.uid, feed.channel, feed.active, feed.protocol, feed.alias
                    );
                }
            }
            Ok(())
        }
        "add" => {
            let (Some(uid), Some(alias), Some(url), Some(channel)) = (uid, alias, url, ch) else {
                return Err(io_error(usage));
            };
            let store = Store::open_existing(path)?;
            let (feed, _) = store
                .upsert(&FeedInput {
                    uid: uid.to_owned(),
                    alias: alias.to_owned(),
                    url: url.to_owned(),
                    channel: channel.to_owned(),
                    active,
                })
                .map_err(|e| io_error(e.message()))?;
            crate::audit::record(
                "video_feed_upsert",
                "committed",
                Some(&device::identity(feed.uid.as_bytes())),
                None,
            );
            Ok(())
        }
        "remove" => {
            if alias.is_some() || url.is_some() || ch.is_some() || !active {
                return Err(io_error(usage));
            }
            let Some(uid) = uid else {
                return Err(io_error(usage));
            };
            let store = Store::open_existing(path)?;
            let deleted = store.delete(uid).map_err(|e| io_error(e.message()))?;
            if !deleted {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "unknown video feed",
                ));
            }
            crate::audit::record(
                "video_feed_delete",
                "removed",
                Some(&device::identity(uid.as_bytes())),
                None,
            );
            Ok(())
        }
        _ => Err(io_error(usage)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_validation_allows_supported_schemes_and_rejects_unsafe_or_credentials() {
        let rtsp = parse_and_validate_url("RTSP://10.10.0.50:8554/live/north").unwrap();
        assert_eq!(rtsp.protocol, "rtsp");
        assert_eq!(rtsp.host, "10.10.0.50");
        assert_eq!(rtsp.port, Some(8554));
        assert_eq!(rtsp.path, "/live/north");
        assert_eq!(rtsp.url, "rtsp://10.10.0.50:8554/live/north");

        let srt =
            parse_and_validate_url("srt://media.example.test:8890?streamid=read:cam1").unwrap();
        assert_eq!(srt.protocol, "srt");
        assert_eq!(srt.host, "media.example.test");
        assert_eq!(srt.port, Some(8890));
        assert_eq!(srt.path, "");

        let ipv6 = parse_and_validate_url("https://[::1]:8443/hls/index.m3u8").unwrap();
        assert_eq!(ipv6.protocol, "https");
        assert_eq!(ipv6.host, "::1");
        assert_eq!(ipv6.port, Some(8443));
        assert_eq!(ipv6.path, "/hls/index.m3u8");

        for bad in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,<script>alert(1)</script>",
            "ftp://10.0.0.1/stream",
            "rtsp://admin:secret@10.0.0.1:8554/live",
            "https://user@media.example.test/hls/a.m3u8",
            "rtsp://10.0.0.1:8554/live stream",
            "rtsp://10.0.0.1:8554/live\nfoo",
            "rtsp://10.0.0.1:0/live",
            "rtsp://10.0.0.1:99999/live",
            "rtsp://10.0.0.1/live#frag",
            "rtsp://10.0.0.1/live<script>",
            "",
        ] {
            assert!(parse_and_validate_url(bad).is_err(), "should reject {bad}");
        }
    }

    #[test]
    fn xml_rendering_escapes_special_characters() {
        let feed = Feed {
            uid: "cam-1".into(),
            alias: "North <Gate> & \"Yard\" '1'".into(),
            protocol: "https".into(),
            url: "https://media.example.test/hls/index.m3u8?a=1&b=2".into(),
            host: "media.example.test".into(),
            port: None,
            path: "/hls/index.m3u8".into(),
            active: true,
            channel: "ops".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let xml = String::from_utf8(render_vcm_xml(&[feed])).unwrap();
        assert!(
            xml.contains("<alias>North &lt;Gate&gt; &amp; &quot;Yard&quot; &apos;1&apos;</alias>")
        );
        assert!(xml.contains("<url>https://media.example.test/hls/index.m3u8?a=1&amp;b=2</url>"));
        assert!(xml.contains("<port>-1</port>"));
        assert!(Document::parse(&xml).is_ok());
    }
}
