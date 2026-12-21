//! Read-only map projection of authenticated local CoT publications.
//!
//! A position is *current* until the earlier of its CoT stale time and
//! `CURRENT_FOR` after receipt. It is then kept as a last report for up to
//! `RETAIN_FOR` after receipt, so a coordinator can see that a teammate
//! stopped reporting. Current and last reports pass the same channel check on
//! every request.
use crate::{
    device::{Store, identity},
    https::{HandlerOutput, Request, Response, StreamResponse, StreamWriter},
    monitor::Monitor,
};
mod admin;
use roxmltree::Document;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Maximum number of concurrent authenticated SSE streams (`GET /map/api/events`).
/// Bounded separately from the 64-connection HTTPS pool so SSE streams cannot
/// starve tiles or REST API requests.
pub const MAX_SSE_CLIENTS: usize = 16;

const SSE_KEEPALIVE: &[u8] = b": keepalive\n\n";
const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
const SSE_WAIT_TICK: Duration = Duration::from_millis(250);
const SSE_RESYNC_INTERVAL: Duration = Duration::from_millis(500);
const SSE_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

const MAX_TRACKS: usize = 512;
const MAX_CHAT_MESSAGES: usize = 200;
const MAX_CHAT_MESSAGE_CHARS: usize = 500;
const MAX_CHAT_CALLSIGN_CHARS: usize = 64;
const CHAT_STALE_MS: i64 = 5 * 60 * 1000;
const CURRENT_FOR: Duration = Duration::from_secs(120);
/// Provisional: how long a last report stays listed is an open product decision.
const RETAIN_FOR: Duration = Duration::from_secs(60 * 60);
const MAX_ASSET_BYTES: u64 = 8 * 1024 * 1024;
const MAX_TILE_BYTES: u64 = 1024 * 1024;
const MAX_BASEMAP_ZOOM: u8 = 20;

const MAX_SPEED_MPS: f64 = 5000.0;

fn parse_speed_mps(raw: &str) -> Option<f64> {
    let value: f64 = raw.trim().parse().ok()?;
    if !value.is_finite() || !(0.0..=MAX_SPEED_MPS).contains(&value) {
        return None;
    }
    Some(if value == 0.0 { 0.0 } else { value })
}

fn parse_course_deg(raw: &str) -> Option<f64> {
    let value: f64 = raw.trim().parse().ok()?;
    if !value.is_finite() || !(0.0..=360.0).contains(&value) {
        return None;
    }
    Some(if value == 360.0 || value == 0.0 {
        0.0
    } else {
        value
    })
}

fn parse_battery_pct(raw: &str) -> Option<u8> {
    let trimmed = raw.trim();
    if let Ok(int_val) = trimmed.parse::<u8>() {
        return (int_val <= 100).then_some(int_val);
    }
    let value: f64 = trimmed.parse().ok()?;
    if !value.is_finite() || !(0.0..=100.0).contains(&value) {
        return None;
    }
    Some(value.round() as u8)
}

struct Track {
    uid: String,
    cot_type: String,
    label: String,
    latitude: f64,
    longitude: f64,
    updated: OffsetDateTime,
    stale: OffsetDateTime,
    speed_mps: Option<f64>,
    course_deg: Option<f64>,
    battery_pct: Option<u8>,
}

impl Track {
    fn parse(event: &[u8]) -> Option<Self> {
        let document = Document::parse(std::str::from_utf8(event).ok()?).ok()?;
        let event = document.root_element();
        let raw_type = event.attribute("type")?.trim();
        if !event.has_tag_name("event") || !raw_type.starts_with("a-") {
            return None;
        }
        let cot_type: String = raw_type
            .chars()
            .filter(|c| !c.is_control())
            .take(96)
            .collect();
        let uid = event.attribute("uid")?;
        if uid.is_empty() || uid.len() > 256 {
            return None;
        }
        let point = event.children().find(|n| n.has_tag_name("point"))?;
        let latitude = point.attribute("lat")?.parse().ok()?;
        let longitude = point.attribute("lon")?.parse().ok()?;
        let updated = OffsetDateTime::parse(event.attribute("time")?, &Rfc3339).ok()?;
        let stale = OffsetDateTime::parse(event.attribute("stale")?, &Rfc3339).ok()?;
        let now = OffsetDateTime::now_utc();
        if !(-90.0..=90.0).contains(&latitude)
            || !(-180.0..=180.0).contains(&longitude)
            || stale <= now
            || stale <= updated
            || updated > now + Duration::from_secs(30)
        {
            return None;
        }
        let detail = event.children().find(|n| n.has_tag_name("detail"));
        let label = detail
            .and_then(|detail| detail.children().find(|n| n.has_tag_name("contact")))
            .and_then(|contact| contact.attribute("callsign"))
            .filter(|label| !label.trim().is_empty())
            .unwrap_or(uid)
            .chars()
            .filter(|c| !c.is_control())
            .take(96)
            .collect();
        let track_el = detail.and_then(|d| d.children().find(|n| n.has_tag_name("track")));
        let status_el = detail.and_then(|d| d.children().find(|n| n.has_tag_name("status")));
        let speed_mps = track_el
            .and_then(|t| t.attribute("speed"))
            .and_then(parse_speed_mps);
        let course_deg = track_el
            .and_then(|t| t.attribute("course"))
            .and_then(parse_course_deg);
        let battery_pct = status_el
            .and_then(|s| s.attribute("battery"))
            .and_then(parse_battery_pct);
        Some(Self {
            uid: uid.into(),
            cot_type,
            label,
            latitude,
            longitude,
            updated,
            stale,
            speed_mps,
            course_deg,
            battery_pct,
        })
    }
}

struct Publication {
    channels: BTreeSet<String>,
    received: Instant,
    received_at: OffsetDateTime,
    track: Track,
}

impl Publication {
    fn current(&self, now: OffsetDateTime) -> bool {
        self.received.elapsed() < CURRENT_FOR && self.track.stale > now
    }

    fn retained(&self) -> bool {
        self.received.elapsed() < RETAIN_FOR
    }

    fn json(&self, key: &str, visible_channels: &[&str], now: OffsetDateTime) -> Value {
        let timestamp = |time: OffsetDateTime| time.unix_timestamp_nanos() as f64 / 1e9;
        let mut obj = json!({
            "id": key,
            "uid": self.track.uid,
            "cotType": self.track.cot_type,
            "channels": visible_channels,
            "label": self.track.label,
            "latitude": self.track.latitude,
            "longitude": self.track.longitude,
            "updatedAt": timestamp(self.track.updated),
            "staleAt": timestamp(self.track.stale),
            "receivedAt": timestamp(self.received_at),
            "current": self.current(now),
        });
        if let Some(map) = obj.as_object_mut() {
            if let Some(speed) = self.track.speed_mps {
                map.insert("speedMps".into(), json!(speed));
            }
            if let Some(course) = self.track.course_deg {
                map.insert("courseDeg".into(), json!(course));
            }
            if let Some(battery) = self.track.battery_pct {
                map.insert("batteryPct".into(), json!(battery));
            }
        }
        obj
    }
}

/// Raster tiles prepared by the operator and served only to admitted devices.
struct Basemap {
    directory: PathBuf,
    extension: &'static str,
    content_type: &'static str,
    min_zoom: u8,
    max_zoom: u8,
    client: Value,
}

impl Basemap {
    fn open(directory: &Path) -> io::Result<Self> {
        let invalid = |field: &str| {
            io::Error::other(format!(
                "--map-basemap metadata.json has a missing or invalid {field}"
            ))
        };
        let directory = directory.canonicalize()?;
        let metadata: Value =
            serde_json::from_slice(&load_file(&directory.join("metadata.json"), 64 * 1024)?)
                .map_err(|_| invalid("JSON document"))?;
        let text = |field: &str, limit: usize| {
            metadata[field]
                .as_str()
                .filter(|v| !v.trim().is_empty() && v.len() <= limit)
                .filter(|v| !v.chars().any(char::is_control))
                .ok_or_else(|| invalid(field))
        };
        let zoom = |field: &str| {
            metadata[field]
                .as_u64()
                .filter(|z| *z <= u64::from(MAX_BASEMAP_ZOOM))
                .map(|z| z as u8)
                .ok_or_else(|| invalid(field))
        };
        let (min_zoom, max_zoom) = (zoom("minzoom")?, zoom("maxzoom")?);
        let bounds: Vec<f64> = metadata["bounds"]
            .as_array()
            .map(|b| b.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default();
        let [west, south, east, north] = bounds[..] else {
            return Err(invalid("bounds"));
        };
        if min_zoom > max_zoom
            || !(-180.0..=180.0).contains(&west)
            || !(-180.0..=180.0).contains(&east)
            || !(-85.06..=85.06).contains(&south)
            || !(-85.06..=85.06).contains(&north)
            || west >= east
            || south >= north
        {
            return Err(invalid("zoom range or bounds"));
        }
        let (extension, content_type) = match metadata["format"].as_str() {
            Some("png") => ("png", "image/png"),
            Some("jpg") => ("jpg", "image/jpeg"),
            _ => return Err(invalid("format")),
        };
        let client = json!({
            "name": text("name", 96)?,
            "attribution": text("attribution", 256)?,
            "tiles": format!("/map/basemap/{{z}}/{{x}}/{{y}}.{extension}"),
            "bounds": [west, south, east, north],
            "minzoom": min_zoom,
            "maxzoom": max_zoom,
        });
        Ok(Self {
            directory,
            extension,
            content_type,
            min_zoom,
            max_zoom,
            client,
        })
    }

    /// Resolves only `/map/basemap/{z}/{x}/{y}.{ext}` with in-range integers.
    fn tile(&self, target: &str) -> Option<PathBuf> {
        let rest = target.strip_prefix("/map/basemap/")?;
        let (rest, extension) = rest.rsplit_once('.')?;
        let parts: Vec<u32> = rest
            .split('/')
            .map(|part| {
                (!part.is_empty() && part.len() <= 7 && part.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| part.parse().ok())
                    .flatten()
            })
            .collect::<Option<_>>()?;
        let [z, x, y] = parts[..] else {
            return None;
        };
        let z = u8::try_from(z).ok()?;
        if extension != self.extension
            || !(self.min_zoom..=self.max_zoom).contains(&z)
            || x >= 1 << z
            || y >= 1 << z
        {
            return None;
        }
        Some(
            self.directory
                .join(z.to_string())
                .join(x.to_string())
                .join(format!("{y}.{}", self.extension)),
        )
    }
}

#[derive(Clone, Debug)]
struct ChatRecord {
    id: String,
    channels: BTreeSet<String>,
    callsign: String,
    message: String,
    sent_at_ms: i64,
    source: &'static str,
}

struct InboundChat {
    id: String,
    callsign: String,
    message: String,
}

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

fn random_uuid_v4() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .map_err(|_| io::Error::other("random generation failed"))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    ))
}

/// Build an ATAK-compatible GeoChat (`b-t-f`) CoT XML event strictly scoped to `channel`.
fn build_geochat_cot(
    sender_id: &str,
    channel: &str,
    callsign: &str,
    message: &str,
    msg_id: &str,
    now_ms: i64,
) -> Vec<u8> {
    let short_sender = &sender_id[..sender_id.len().min(12)];
    let sender_uid = format!("rt-toc-{short_sender}");
    let now_z = crate::shared_point::zulu(now_ms);
    let stale_z = crate::shared_point::zulu(now_ms.saturating_add(CHAT_STALE_MS));
    let channel_xml = escape_xml(channel);
    let callsign_xml = escape_xml(callsign);
    let message_xml = escape_xml(message);
    let msg_id_xml = escape_xml(msg_id);
    let uid_xml = escape_xml(&format!("GeoChat.{sender_uid}.{channel}.{msg_id}"));
    format!(
        concat!(
            r#"<event version="2.0" uid="{uid}" type="b-t-f" time="{now}" start="{now}" stale="{stale}" how="h-g-i-g-o">"#,
            r#"<point lat="0.0" lon="0.0" hae="9999999.0" ce="9999999.0" le="9999999.0"/>"#,
            r#"<detail>"#,
            r#"<__chat parent="RootContactGroup" groupOwner="false" messageId="{msg_id}" chatroom="{channel}" id="{channel}" senderCallsign="{callsign}">"#,
            r#"<chatgrp uid0="{sender_uid}" uid1="{channel}" id="{channel}"/>"#,
            r#"</__chat>"#,
            r#"<link uid="{sender_uid}" type="a-f-G-U-C" relation="p-p"/>"#,
            r#"<remarks source="BAO.F.ATAK.{sender_uid}" to="{channel}" time="{now}">{message}</remarks>"#,
            r#"</detail></event>"#,
        ),
        uid = uid_xml,
        now = now_z,
        stale = stale_z,
        msg_id = msg_id_xml,
        channel = channel_xml,
        callsign = callsign_xml,
        sender_uid = sender_uid,
        message = message_xml,
    )
    .into_bytes()
}

fn parse_inbound_chat(event: &[u8], sender: &str) -> Option<InboundChat> {
    let document = Document::parse(std::str::from_utf8(event).ok()?).ok()?;
    let root = document.root_element();
    if !root.has_tag_name("event") {
        return None;
    }
    let raw_type = root.attribute("type")?.trim();
    // Accept standard GeoChat messages only; ignore delivery/read receipts (b-t-f-d-*).
    if raw_type != "b-t-f" {
        return None;
    }
    let detail = root.children().find(|n| n.has_tag_name("detail"))?;
    let remarks = detail.children().find(|n| n.has_tag_name("remarks"))?;
    let raw_message = remarks.text().unwrap_or("").trim();
    if raw_message.is_empty() {
        return None;
    }
    let message: String = raw_message
        .chars()
        .filter(|&c| {
            (!c.is_control() || matches!(c, '\t' | '\n')) && !matches!(c, '\u{FFFE}' | '\u{FFFF}')
        })
        .take(MAX_CHAT_MESSAGE_CHARS)
        .collect();
    let message = message.trim().to_owned();
    if message.is_empty() {
        return None;
    }
    let chat_el = detail.children().find(|n| n.has_tag_name("__chat"));
    let contact_el = detail.children().find(|n| n.has_tag_name("contact"));
    let raw_callsign = chat_el
        .and_then(|c| c.attribute("senderCallsign"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            contact_el
                .and_then(|c| c.attribute("callsign"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    let default_callsign = format!("TAK-{}", &sender[..sender.len().min(8)]);
    let callsign: String = raw_callsign
        .unwrap_or(&default_callsign)
        .chars()
        .filter(|&c| !c.is_control() && !matches!(c, '\u{FFFE}' | '\u{FFFF}'))
        .take(MAX_CHAT_CALLSIGN_CHARS)
        .collect();
    let callsign = if callsign.trim().is_empty() {
        default_callsign
    } else {
        callsign.trim().to_owned()
    };
    let raw_id = chat_el
        .and_then(|c| c.attribute("messageId"))
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
        .or_else(|| {
            root.attribute("uid")
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        });
    let id = match raw_id {
        Some(id) => id.to_owned(),
        None => random_uuid_v4().ok()?,
    };
    Some(InboundChat {
        id,
        callsign,
        message,
    })
}

#[derive(Default)]
struct ChangeNotifier {
    revision: Mutex<u64>,
    condvar: Condvar,
}

impl ChangeNotifier {
    fn notify(&self) {
        let mut rev = self.revision.lock().unwrap_or_else(|e| e.into_inner());
        *rev = rev.wrapping_add(1);
        self.condvar.notify_all();
    }

    fn revision(&self) -> u64 {
        *self.revision.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait_for_change(&self, last_revision: u64, stop: &AtomicBool, timeout: Duration) -> u64 {
        let guard = self.revision.lock().unwrap_or_else(|e| e.into_inner());
        if *guard != last_revision || stop.load(Ordering::Acquire) {
            return *guard;
        }
        let (guard, _) = self
            .condvar
            .wait_timeout(guard, timeout)
            .unwrap_or_else(|e| e.into_inner());
        *guard
    }
}

struct SseClientGuard(Arc<AtomicUsize>);

impl Drop for SseClientGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn next_sse_session_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("sse-{:x}-{:x}", std::process::id(), seq)
}

fn format_sse_frame(event: &str, json_payload: &str) -> Vec<u8> {
    debug_assert!(!json_payload.contains(['\r', '\n']));
    format!("event: {event}\ndata: {json_payload}\n\n").into_bytes()
}

pub struct BrowserMap {
    devices: Store,
    assets: HashMap<String, (&'static str, Vec<u8>)>,
    tracks: Mutex<BTreeMap<(String, String), Arc<Publication>>>,
    chat: Mutex<VecDeque<ChatRecord>>,
    notifier: ChangeNotifier,
    stop: Arc<AtomicBool>,
    sse_clients: Arc<AtomicUsize>,
    tiles: Option<String>,
    basemap: Option<Basemap>,
    mbtiles: Option<Arc<crate::mbtiles::MbTiles>>,
    points: Option<Arc<crate::shared_point::Points>>,
    monitor: Monitor,
    sessions: crate::relay::SessionRegistry,
    broadcaster: crate::relay::Broadcaster,
    ca_pem: Option<Vec<u8>>,
    missions: Option<crate::mission::Missions>,
    packages: Option<crate::package::Store>,
    profiles: Option<crate::profile::Store>,
    plugins: Option<crate::plugin::Store>,
    history: Option<crate::history::Store>,
    videos: Option<crate::video::Store>,
    emergencies: Option<Arc<crate::emergency::Store>>,
    geofences: Option<Arc<crate::geofence::Store>>,
    udp_ingest_telemetry: Option<crate::udp_ingest::Telemetry>,
    federation_telemetry: Option<crate::federation::Telemetry>,
    csp: String,
}

impl BrowserMap {
    pub fn open(
        devices: Store,
        build: &Path,
        tiles: Option<&str>,
        basemap: Option<&Path>,
    ) -> io::Result<Self> {
        if tiles.is_some() && basemap.is_some() {
            return Err(io::Error::other(
                "choose either --map-tiles or --map-basemap",
            ));
        }
        let basemap = basemap.map(Basemap::open).transpose()?;
        let origin = tiles.map(tile_origin).transpose()?;
        let origin = origin
            .as_deref()
            .map(|origin| format!(" {origin}"))
            .unwrap_or_default();
        let csp = format!(
            "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:{origin}; media-src 'self'; connect-src 'self'{origin}; worker-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
        );
        let mut assets = HashMap::from([(
            "/map/".into(),
            (
                "text/html; charset=utf-8",
                load_file(&build.join("index.html"), MAX_ASSET_BYTES)?,
            ),
        )]);
        let mut bytes = assets["/map/"].1.len() as u64;
        for file in fs::read_dir(build.join("assets"))? {
            let file = file?;
            let name = file.file_name();
            let name = name.to_str().filter(|name| {
                name.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            });
            if let Some((name, mime)) = name.and_then(|name| {
                let mime = match name.rsplit_once('.')?.1 {
                    "js" | "mjs" => "text/javascript; charset=utf-8",
                    "css" => "text/css; charset=utf-8",
                    _ => return None,
                };
                Some((name, mime))
            }) {
                let asset = load_file(&file.path(), MAX_ASSET_BYTES)?;
                bytes += asset.len() as u64;
                if bytes > MAX_ASSET_BYTES {
                    return Err(io::Error::other("browser map assets exceed 8 MiB"));
                }
                assets.insert(format!("/map/assets/{name}"), (mime, asset));
            }
        }
        if !assets.keys().any(|path| path.ends_with(".js"))
            || !assets.keys().any(|path| path.ends_with(".css"))
        {
            return Err(io::Error::other("browser map build is missing JS or CSS"));
        }
        Ok(Self {
            devices,
            assets,
            tracks: Mutex::default(),
            chat: Mutex::new(VecDeque::with_capacity(MAX_CHAT_MESSAGES)),
            notifier: ChangeNotifier::default(),
            stop: Arc::new(AtomicBool::new(false)),
            sse_clients: Arc::new(AtomicUsize::new(0)),
            tiles: tiles.map(str::to_owned),
            basemap,
            mbtiles: None,
            points: None,
            monitor: Monitor::default(),
            sessions: crate::relay::SessionRegistry::default(),
            broadcaster: crate::relay::Broadcaster::default(),
            ca_pem: None,
            missions: None,
            packages: None,
            profiles: None,
            plugins: None,
            history: None,
            videos: None,
            emergencies: None,
            geofences: None,
            udp_ingest_telemetry: None,
            federation_telemetry: None,
            csp,
        })
    }

    /// Serve authenticated offline `.mbtiles` tiles over `/map/tiles/{z}/{x}/{y}`.
    pub fn with_mbtiles(
        mut self,
        mbtiles: Option<Arc<crate::mbtiles::MbTiles>>,
    ) -> io::Result<Self> {
        if mbtiles.is_some() && (self.tiles.is_some() || self.basemap.is_some()) {
            return Err(io::Error::other(
                "choose at most one of --map-tiles, --map-basemap, or --map-mbtiles",
            ));
        }
        self.mbtiles = mbtiles;
        Ok(self)
    }

    /// Let admitted browsers create and withdraw single-channel shared points.
    pub fn with_points(mut self, points: Option<Arc<crate::shared_point::Points>>) -> Self {
        self.points = points;
        self
    }

    /// Wire the server's live process monitor so the admin overview reflects real traffic.
    pub fn with_monitor(mut self, monitor: Monitor) -> Self {
        self.monitor = monitor;
        self
    }

    /// Wire the server's live mTLS CoT session registry for Admin Console Sessions view.
    pub fn with_sessions(mut self, sessions: crate::relay::SessionRegistry) -> Self {
        self.sessions = sessions;
        self
    }

    /// Wire the server's channel broadcaster so browser GeoChat (`POST /map/api/chat`)
    /// fans out standard `b-t-f` CoT events to connected peers with receive grants.
    pub fn with_broadcaster(mut self, broadcaster: crate::relay::Broadcaster) -> Self {
        self.broadcaster = broadcaster;
        self
    }

    /// Provide the server CA PEM certificate for in-memory ATAK onboarding ZIP packages.
    pub fn with_ca_pem(mut self, ca_pem: Vec<u8>) -> Self {
        self.ca_pem = Some(ca_pem);
        self
    }

    /// Wire optional mission storage for Stage 2 operator administration.
    pub fn with_missions(mut self, missions: Option<crate::mission::Missions>) -> Self {
        self.missions = missions;
        self
    }

    /// Wire optional data package storage for Stage 2 operator inspection.
    pub fn with_packages(mut self, packages: Option<crate::package::Store>) -> Self {
        self.packages = packages;
        self
    }

    /// Wire optional device profile storage for Stage 2 operator inspection.
    pub fn with_profiles(mut self, profiles: Option<crate::profile::Store>) -> Self {
        self.profiles = profiles;
        self
    }

    /// Wire optional ATAK plugin catalog storage for Stage 2 operator inspection.
    pub fn with_plugins(mut self, plugins: Option<crate::plugin::Store>) -> Self {
        self.plugins = plugins;
        self
    }

    /// Wire optional persisted CoT track history storage for `/map/api/history` and Admin Console.
    pub fn with_history(mut self, history: Option<crate::history::Store>) -> Self {
        self.history = history;
        self
    }

    /// Wire optional video feed catalog storage for Admin Console management.
    pub fn with_videos(mut self, videos: Option<crate::video::Store>) -> Self {
        self.videos = videos;
        self
    }

    /// Wire optional persistent active emergency alert storage for `/map/api/tracks`
    /// and `/map/api/emergencies`.
    pub fn with_emergencies(mut self, emergencies: Option<Arc<crate::emergency::Store>>) -> Self {
        self.emergencies = emergencies;
        self
    }

    /// Wire optional SQLite WAL geofence rules and breach history storage for
    /// `/map/api/geofences*`, SSE push, and Admin Health.
    pub fn with_geofences(mut self, geofences: Option<Arc<crate::geofence::Store>>) -> Self {
        self.geofences = geofences;
        self
    }

    /// Wire optional loopback UDP ingest telemetry for `/map/api/admin/health`.
    pub fn with_udp_ingest_telemetry(
        mut self,
        telemetry: Option<crate::udp_ingest::Telemetry>,
    ) -> Self {
        self.udp_ingest_telemetry = telemetry;
        self
    }

    /// Wire optional pinned federation telemetry for `/map/api/admin/health`.
    pub fn with_federation_telemetry(
        mut self,
        telemetry: Option<crate::federation::Telemetry>,
    ) -> Self {
        self.federation_telemetry = telemetry;
        self
    }

    /// Wire a shared shutdown flag so active SSE streams close cleanly on SIGTERM/shutdown.
    pub fn with_stop(mut self, stop: Arc<AtomicBool>) -> Self {
        self.stop = stop;
        self
    }

    /// Signal shutdown and immediately wake every active SSE stream so it sends
    /// TLS `close_notify` and records its `disconnected` audit event cleanly.
    pub fn shutdown(&self) {
        let mut rev = self
            .notifier
            .revision
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.stop.store(true, Ordering::Release);
        *rev = rev.wrapping_add(1);
        self.notifier.condvar.notify_all();
    }

    /// Shareable counter of currently active authenticated SSE client streams.
    pub fn sse_clients(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.sse_clients)
    }

    pub fn notify_change(&self) {
        self.notifier.notify();
    }

    pub fn observe(&self, leaf: &[u8], event: &[u8]) -> io::Result<()> {
        self.observe_identity(&identity(leaf), event)
    }

    /// Record a track, emergency notification, or inbound GeoChat attributed
    /// directly to a verified 64-hex device identity (used by both mTLS
    /// sessions and the loopback UDP ingest bridge).
    pub fn observe_identity(&self, sender: &str, event: &[u8]) -> io::Result<()> {
        if let Some(track) = Track::parse(event) {
            let channels = self.devices.publication_channels(sender)?;
            if channels.is_empty() {
                return Ok(());
            }
            let key = (sender.to_owned(), track.uid.clone());
            let mut tracks = self.tracks.lock().unwrap();
            tracks.retain(|_, publication| publication.retained());
            if tracks
                .get(&key)
                .is_some_and(|p| p.track.updated >= track.updated)
            {
                return Ok(());
            }
            if !tracks.contains_key(&key)
                && tracks.len() == MAX_TRACKS
                && let Some(oldest) = tracks
                    .iter()
                    .min_by_key(|(_, p)| p.received)
                    .map(|(key, _)| key.clone())
            {
                tracks.remove(&oldest);
            }
            tracks.insert(
                key,
                Arc::new(Publication {
                    channels,
                    received: Instant::now(),
                    received_at: OffsetDateTime::now_utc(),
                    track,
                }),
            );
            drop(tracks);
            self.notify_change();
            return Ok(());
        }
        if let Some(inbound) = parse_inbound_chat(event, sender) {
            let channels = self.devices.publication_channels(sender)?;
            if channels.is_empty() {
                return Ok(());
            }
            self.push_chat_record(ChatRecord {
                id: inbound.id,
                channels,
                callsign: inbound.callsign,
                message: inbound.message,
                sent_at_ms: crate::shared_point::now_ms(),
                source: "cot",
            });
            self.notify_change();
            return Ok(());
        }
        if self.emergencies.is_some() && crate::emergency::parse_cot(event).is_some() {
            self.notify_change();
        }
        Ok(())
    }

    fn push_chat_record(&self, record: ChatRecord) {
        let mut chat = self.chat.lock().unwrap_or_else(|e| e.into_inner());
        if chat.len() >= MAX_CHAT_MESSAGES {
            chat.pop_front();
        }
        chat.push_back(record);
    }

    fn with_security_headers(&self, mut response: Response) -> Response {
        response.headers.extend([
            ("X-Content-Type-Options", "nosniff".into()),
            ("Content-Security-Policy", self.csp.clone()),
            ("Referrer-Policy", "no-referrer".into()),
        ]);
        response
    }

    pub fn handle(&self, request: Request) -> Response {
        self.with_security_headers(self.route(request))
    }

    /// Streaming-capable HTTPS handler supporting `GET /map/api/events` (SSE)
    /// alongside all buffered browser map and Admin Console routes.
    pub fn handle_stream(self: &Arc<Self>, request: Request) -> HandlerOutput {
        let target = request.target.split('?').next().unwrap_or_default();
        if target == "/map/api/events" {
            return self.handle_sse(request);
        }
        HandlerOutput::Buffered(self.handle(request))
    }

    fn handle_sse(self: &Arc<Self>, request: Request) -> HandlerOutput {
        if request.method != "GET" {
            return HandlerOutput::Buffered(self.with_security_headers(Response::empty(405)));
        }
        if self.stop.load(Ordering::Acquire) {
            return HandlerOutput::Buffered(self.with_security_headers(Response::empty(503)));
        }
        let recipient = match request.authorized_device(&self.devices) {
            Ok(id) => id,
            Err(err) => {
                let status = if request.verified_client_leaf.is_none() {
                    crate::audit::record("sse_stream", "unauthenticated", None, None);
                    401
                } else if err.kind() == io::ErrorKind::PermissionDenied {
                    let peer = request.verified_client_leaf.as_deref().map(identity);
                    crate::audit::record("sse_stream", "forbidden", peer.as_deref(), None);
                    403
                } else {
                    let peer = request.verified_client_leaf.as_deref().map(identity);
                    crate::audit::record("sse_stream", "unavailable", peer.as_deref(), None);
                    503
                };
                return HandlerOutput::Buffered(
                    self.with_security_headers(Response::empty(status)),
                );
            }
        };
        if self
            .sse_clients
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < MAX_SSE_CLIENTS).then_some(n + 1)
            })
            .is_err()
        {
            crate::audit::record("sse_stream", "capacity_rejected", Some(&recipient), None);
            return HandlerOutput::Buffered(self.with_security_headers(admin::error_response(
                503,
                "Too many active event streams.",
            )));
        }
        let guard = SseClientGuard(Arc::clone(&self.sse_clients));
        let directory_refresh_interval = match self.devices.directory_config() {
            Some(config) => match crate::directory::has_lease(&self.devices, &recipient) {
                Ok(true) => match crate::directory::refresh_interval(config) {
                    Ok(interval) => interval,
                    Err(_) => {
                        crate::audit::record("sse_stream", "unavailable", Some(&recipient), None);
                        return HandlerOutput::Buffered(
                            self.with_security_headers(Response::empty(503)),
                        );
                    }
                },
                Ok(false) => None,
                Err(_) => {
                    crate::audit::record("sse_stream", "unavailable", Some(&recipient), None);
                    return HandlerOutput::Buffered(
                        self.with_security_headers(Response::empty(503)),
                    );
                }
            },
            None => None,
        };
        let initial_dir_refresh = match directory_refresh_interval {
            Some(interval) => match Instant::now().checked_add(interval) {
                Some(deadline) => Some(deadline),
                None => {
                    crate::audit::record("sse_stream", "unavailable", Some(&recipient), None);
                    return HandlerOutput::Buffered(
                        self.with_security_headers(Response::empty(503)),
                    );
                }
            },
            None => None,
        };
        let initial_rev = self.notifier.revision();
        let initial_tracks = match self.build_tracks_snapshot(&recipient) {
            Ok(val) => val.to_string(),
            Err(status) => {
                crate::audit::record("sse_stream", "unavailable", Some(&recipient), None);
                return HandlerOutput::Buffered(
                    self.with_security_headers(Response::empty(status)),
                );
            }
        };
        let initial_chat = match self.build_chat_snapshot(&recipient) {
            Ok(val) => val.to_string(),
            Err(status) => {
                crate::audit::record("sse_stream", "unavailable", Some(&recipient), None);
                return HandlerOutput::Buffered(
                    self.with_security_headers(Response::empty(status)),
                );
            }
        };
        let initial_geofences = match self.build_geofences_sse_snapshot(&recipient) {
            Ok(val) => val.map(|v| v.to_string()),
            Err(status) => {
                crate::audit::record("sse_stream", "unavailable", Some(&recipient), None);
                return HandlerOutput::Buffered(
                    self.with_security_headers(Response::empty(status)),
                );
            }
        };
        let sse_session_id = next_sse_session_id();
        let map = Arc::clone(self);
        let headers = vec![
            ("Cache-Control", "no-store".into()),
            ("X-Accel-Buffering", "no".into()),
            ("X-Content-Type-Options", "nosniff".into()),
            ("Content-Security-Policy", self.csp.clone()),
            ("Referrer-Policy", "no-referrer".into()),
        ];
        HandlerOutput::Stream(StreamResponse {
            status: 200,
            content_type: "text/event-stream",
            headers,
            run: Box::new(move |writer: &mut StreamWriter<'_>| {
                let _guard = guard;
                crate::audit::record(
                    "sse_stream",
                    "connected",
                    Some(&recipient),
                    Some(&sse_session_id),
                );
                if map.stop.load(Ordering::Acquire) {
                    crate::audit::record(
                        "sse_stream",
                        "disconnected",
                        Some(&recipient),
                        Some(&sse_session_id),
                    );
                    return;
                }
                if let Err(err) = map.devices.authorize(&recipient) {
                    let outcome = if err.kind() == io::ErrorKind::PermissionDenied {
                        "revoked"
                    } else {
                        "unavailable"
                    };
                    crate::audit::record(
                        "sse_stream",
                        outcome,
                        Some(&recipient),
                        Some(&sse_session_id),
                    );
                    return;
                }
                let initial_snapshot_frame = format_sse_frame("snapshot", &initial_tracks);
                let initial_chat_frame = format_sse_frame("chat", &initial_chat);
                if writer
                    .write_chunk(&initial_snapshot_frame, SSE_WRITE_TIMEOUT)
                    .is_err()
                    || writer
                        .write_chunk(&initial_chat_frame, SSE_WRITE_TIMEOUT)
                        .is_err()
                {
                    crate::audit::record(
                        "sse_stream",
                        "disconnected",
                        Some(&recipient),
                        Some(&sse_session_id),
                    );
                    return;
                }
                if let Some(ref geo_payload) = initial_geofences {
                    let initial_geo_frame = format_sse_frame("geofences", geo_payload);
                    if writer
                        .write_chunk(&initial_geo_frame, SSE_WRITE_TIMEOUT)
                        .is_err()
                    {
                        crate::audit::record(
                            "sse_stream",
                            "disconnected",
                            Some(&recipient),
                            Some(&sse_session_id),
                        );
                        return;
                    }
                }
                let mut last_tracks = initial_tracks;
                let mut last_chat = initial_chat;
                let mut last_geofences = initial_geofences;
                let mut last_rev = initial_rev;
                let mut last_write = Instant::now();
                let mut last_resync = Instant::now();
                let mut next_dir_refresh = initial_dir_refresh;
                loop {
                    let current_rev =
                        map.notifier
                            .wait_for_change(last_rev, &map.stop, SSE_WAIT_TICK);
                    let notified = current_rev != last_rev;
                    last_rev = current_rev;

                    if map.stop.load(Ordering::Acquire) || writer.is_peer_closed() {
                        crate::audit::record(
                            "sse_stream",
                            "disconnected",
                            Some(&recipient),
                            Some(&sse_session_id),
                        );
                        break;
                    }

                    if let Err(err) = map.devices.authorize(&recipient) {
                        let outcome = if err.kind() == io::ErrorKind::PermissionDenied {
                            "revoked"
                        } else {
                            "unavailable"
                        };
                        crate::audit::record(
                            "sse_stream",
                            outcome,
                            Some(&recipient),
                            Some(&sse_session_id),
                        );
                        break;
                    }

                    if let (Some(interval), Some(deadline)) =
                        (directory_refresh_interval, next_dir_refresh)
                        && Instant::now() >= deadline
                    {
                        if let Err(err) = map.devices.admit(&recipient) {
                            let outcome = if err.kind() == io::ErrorKind::PermissionDenied {
                                "revoked"
                            } else {
                                "unavailable"
                            };
                            crate::audit::record(
                                "sse_stream",
                                outcome,
                                Some(&recipient),
                                Some(&sse_session_id),
                            );
                            break;
                        }
                        match Instant::now().checked_add(interval) {
                            Some(next) => next_dir_refresh = Some(next),
                            None => {
                                crate::audit::record(
                                    "sse_stream",
                                    "revoked",
                                    Some(&recipient),
                                    Some(&sse_session_id),
                                );
                                break;
                            }
                        }
                    }

                    if notified || last_resync.elapsed() >= SSE_RESYNC_INTERVAL {
                        last_resync = Instant::now();
                        let Ok(next_tracks_val) = map.build_tracks_snapshot(&recipient) else {
                            crate::audit::record(
                                "sse_stream",
                                "unavailable",
                                Some(&recipient),
                                Some(&sse_session_id),
                            );
                            break;
                        };
                        let Ok(next_chat_val) = map.build_chat_snapshot(&recipient) else {
                            crate::audit::record(
                                "sse_stream",
                                "unavailable",
                                Some(&recipient),
                                Some(&sse_session_id),
                            );
                            break;
                        };
                        let Ok(next_geo_val) = map.build_geofences_sse_snapshot(&recipient) else {
                            crate::audit::record(
                                "sse_stream",
                                "unavailable",
                                Some(&recipient),
                                Some(&sse_session_id),
                            );
                            break;
                        };
                        let next_tracks = next_tracks_val.to_string();
                        let next_chat = next_chat_val.to_string();
                        let next_geofences = next_geo_val.map(|v| v.to_string());

                        if next_tracks != last_tracks {
                            if let Err(err) = map.devices.authorize(&recipient) {
                                let outcome = if err.kind() == io::ErrorKind::PermissionDenied {
                                    "revoked"
                                } else {
                                    "unavailable"
                                };
                                crate::audit::record(
                                    "sse_stream",
                                    outcome,
                                    Some(&recipient),
                                    Some(&sse_session_id),
                                );
                                break;
                            }
                            let frame = format_sse_frame("snapshot", &next_tracks);
                            if writer.write_chunk(&frame, SSE_WRITE_TIMEOUT).is_err() {
                                crate::audit::record(
                                    "sse_stream",
                                    "disconnected",
                                    Some(&recipient),
                                    Some(&sse_session_id),
                                );
                                break;
                            }
                            last_tracks = next_tracks;
                            last_write = Instant::now();
                        }

                        if next_chat != last_chat {
                            if let Err(err) = map.devices.authorize(&recipient) {
                                let outcome = if err.kind() == io::ErrorKind::PermissionDenied {
                                    "revoked"
                                } else {
                                    "unavailable"
                                };
                                crate::audit::record(
                                    "sse_stream",
                                    outcome,
                                    Some(&recipient),
                                    Some(&sse_session_id),
                                );
                                break;
                            }
                            let frame = format_sse_frame("chat", &next_chat);
                            if writer.write_chunk(&frame, SSE_WRITE_TIMEOUT).is_err() {
                                crate::audit::record(
                                    "sse_stream",
                                    "disconnected",
                                    Some(&recipient),
                                    Some(&sse_session_id),
                                );
                                break;
                            }
                            last_chat = next_chat;
                            last_write = Instant::now();
                        }

                        if next_geofences != last_geofences {
                            if let Err(err) = map.devices.authorize(&recipient) {
                                let outcome = if err.kind() == io::ErrorKind::PermissionDenied {
                                    "revoked"
                                } else {
                                    "unavailable"
                                };
                                crate::audit::record(
                                    "sse_stream",
                                    outcome,
                                    Some(&recipient),
                                    Some(&sse_session_id),
                                );
                                break;
                            }
                            if let Some(ref geo_payload) = next_geofences {
                                let frame = format_sse_frame("geofences", geo_payload);
                                if writer.write_chunk(&frame, SSE_WRITE_TIMEOUT).is_err() {
                                    crate::audit::record(
                                        "sse_stream",
                                        "disconnected",
                                        Some(&recipient),
                                        Some(&sse_session_id),
                                    );
                                    break;
                                }
                                last_write = Instant::now();
                            }
                            last_geofences = next_geofences;
                        }
                    }

                    if last_write.elapsed() >= SSE_KEEPALIVE_INTERVAL {
                        if let Err(err) = map.devices.authorize(&recipient) {
                            let outcome = if err.kind() == io::ErrorKind::PermissionDenied {
                                "revoked"
                            } else {
                                "unavailable"
                            };
                            crate::audit::record(
                                "sse_stream",
                                outcome,
                                Some(&recipient),
                                Some(&sse_session_id),
                            );
                            break;
                        }
                        if writer
                            .write_chunk(SSE_KEEPALIVE, SSE_WRITE_TIMEOUT)
                            .is_err()
                        {
                            crate::audit::record(
                                "sse_stream",
                                "disconnected",
                                Some(&recipient),
                                Some(&sse_session_id),
                            );
                            break;
                        }
                        last_write = Instant::now();
                    }
                }
            }),
        })
    }

    fn route(&self, request: Request) -> Response {
        let target = request.target.split('?').next().unwrap_or_default();
        let admin_api = target == "/map/api/admin" || target.starts_with("/map/api/admin/");
        let chat_api = target == "/map/api/chat";
        let geofence_api =
            target == "/map/api/geofences" || target.starts_with("/map/api/geofences/");
        let point_write = request.method == "POST"
            && self.points.is_some()
            && ["/map/api/points", "/map/api/objects"].iter().any(|path| {
                target == *path
                    || target
                        .strip_prefix(path)
                        .is_some_and(|rest| rest.starts_with('/') && rest.ends_with("/withdraw"))
            });
        let allowed_method = if admin_api {
            matches!(request.method.as_str(), "GET" | "POST" | "PUT" | "DELETE")
        } else if geofence_api {
            matches!(
                request.method.as_str(),
                "GET" | "POST" | "PUT" | "PATCH" | "DELETE"
            )
        } else if chat_api {
            matches!(request.method.as_str(), "GET" | "POST")
        } else {
            request.method == "GET" || point_write
        };
        if !allowed_method {
            return Response::empty(405);
        }
        let html = matches!(target, "/map" | "/map/");
        let recipient = match request.authorized_device(&self.devices) {
            Ok(id) => id,
            Err(err) => {
                let (status, message) = if request.verified_client_leaf.is_none() {
                    if admin_api {
                        crate::audit::record("operator_access", "unauthenticated", None, None);
                    }
                    (
                        401,
                        "Select an enrolled Rusty TAK client certificate in your browser.",
                    )
                } else if err.kind() == io::ErrorKind::PermissionDenied {
                    if admin_api {
                        let peer = request.verified_client_leaf.as_deref().map(identity);
                        crate::audit::record(
                            "operator_access",
                            "forbidden",
                            peer.as_deref(),
                            peer.as_deref(),
                        );
                    }
                    (403, "This certificate does not have access to Rusty TAK.")
                } else {
                    if admin_api {
                        let peer = request.verified_client_leaf.as_deref().map(identity);
                        crate::audit::record(
                            "operator_access",
                            "unavailable",
                            peer.as_deref(),
                            peer.as_deref(),
                        );
                    }
                    (503, "Rusty TAK authorization is temporarily unavailable.")
                };
                let mut response = Response::empty(status);
                if html {
                    response.body = message.as_bytes().to_vec();
                }
                return response;
            }
        };
        if admin_api {
            return self.handle_admin(&request, target, &recipient);
        }
        if geofence_api {
            return self.handle_geofences(&request, target, &recipient);
        }
        if chat_api {
            return if request.method == "POST" {
                self.handle_post_chat(&request, &recipient)
            } else {
                self.handle_get_chat(&recipient)
            };
        }
        if point_write {
            return self.write_point(&request, target, &recipient);
        }
        if target == "/map/api/history" {
            return self.handle_history(&request, &recipient);
        }
        if target == "/map/api/emergencies" {
            return self.handle_emergencies(&recipient);
        }
        if target == "/map/api/videos" {
            return self.handle_videos(&recipient);
        }
        if target == "/map/api/tracks" {
            return match self.build_tracks_snapshot(&recipient) {
                Ok(body) => Response {
                    status: 200,
                    content_type: "application/json",
                    body: body.to_string().into_bytes(),
                    headers: vec![],
                },
                Err(status) => Response::empty(status),
            };
        }
        if target == "/map/tiles/metadata.json" {
            return match &self.mbtiles {
                Some(mbtiles) => admin::json_response(200, mbtiles.metadata_json()),
                None => Response::empty(404),
            };
        }
        if target.starts_with("/map/tiles/") {
            let Some(mbtiles) = &self.mbtiles else {
                return Response::empty(404);
            };
            let (z, x, y) = match crate::mbtiles::MbTiles::parse_tile_target(target) {
                Ok(coords) => coords,
                Err(_) => return Response::empty(400),
            };
            return match mbtiles.get_tile(z, x, y) {
                Ok(tile) => {
                    let mut headers = vec![(
                        "Cache-Control",
                        crate::mbtiles::TILE_CACHE_CONTROL.to_owned(),
                    )];
                    if tile.gzip {
                        headers.push(("Content-Encoding", "gzip".to_owned()));
                    }
                    Response {
                        status: 200,
                        content_type: tile.content_type,
                        body: tile.data,
                        headers,
                    }
                }
                Err(crate::mbtiles::TileError::InvalidCoordinates) => Response::empty(400),
                Err(crate::mbtiles::TileError::NotFound) => Response::empty(404),
                Err(crate::mbtiles::TileError::Unavailable) => Response::empty(503),
            };
        }
        if let Some(basemap) = &self.basemap
            && target.starts_with("/map/basemap/")
        {
            // Canonicalize so a linked directory cannot lead outside the basemap.
            return match basemap
                .tile(target)
                .and_then(|path| path.canonicalize().ok())
                .filter(|path| path.starts_with(&basemap.directory))
                .map(|path| load_file(&path, MAX_TILE_BYTES))
            {
                Some(Ok(body)) => Response {
                    status: 200,
                    content_type: basemap.content_type,
                    body,
                    headers: vec![],
                },
                _ => Response::empty(404),
            };
        }
        let asset = if html { "/map/" } else { target };
        match self.assets.get(asset) {
            Some((content_type, body)) => Response {
                status: 200,
                content_type,
                body: body.clone(),
                headers: vec![],
            },
            None => Response::empty(404),
        }
    }
}

impl BrowserMap {
    fn viewer_receive_channels(&self, recipient: &str) -> io::Result<Vec<String>> {
        let viewer_grants = self.devices.viewer_grants(recipient)?;
        let mut receive_channels: Vec<String> = viewer_grants
            .grants
            .into_iter()
            .filter_map(|(ch, (_, receive))| receive.then_some(ch))
            .collect();
        receive_channels.sort();
        Ok(receive_channels)
    }

    fn build_tracks_snapshot(&self, recipient: &str) -> Result<Value, u16> {
        let Ok(is_admin) = self.devices.is_admin(recipient) else {
            return Err(503);
        };
        let Ok(receive_channels) = self.viewer_receive_channels(recipient) else {
            return Err(503);
        };
        let tracks: Vec<_> = self
            .tracks
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, event)| event.retained())
            .map(|(key, event)| (key.clone(), event.clone()))
            .collect();
        let publishers = tracks
            .iter()
            .map(|((sender, _), _)| sender.as_str())
            .collect::<HashSet<_>>();
        let Ok(current) = self.devices.map_publishers(recipient, &publishers) else {
            return Err(503);
        };
        // Last reports keep the publication's original channels: they are
        // shown only while that publisher can still send there and this
        // viewer can currently receive there.
        let now = OffsetDateTime::now_utc();
        let tracks: Vec<_> = tracks
            .iter()
            .filter_map(|((sender, uid), event)| {
                if !event.retained() {
                    return None;
                }
                let channels = current.get(sender)?;
                let visible_channels: Vec<&str> = event
                    .channels
                    .intersection(channels)
                    .map(String::as_str)
                    .collect();
                if visible_channels.is_empty() {
                    return None;
                }
                Some(event.json(
                    &identity(format!("{sender}:{uid}").as_bytes()),
                    &visible_channels,
                    now,
                ))
            })
            .collect();
        let emergencies = if let Some(store) = &self.emergencies {
            match store.list_active_for_channels(&receive_channels) {
                Ok((_, active)) => active
                    .iter()
                    .map(crate::emergency::ActiveEmergency::json)
                    .collect::<Vec<_>>(),
                Err(_) => {
                    crate::audit::record("emergency_store", "unavailable", None, None);
                    return Err(503);
                }
            }
        } else {
            Vec::new()
        };
        let basemap = self
            .basemap
            .as_ref()
            .map(|b| b.client.clone())
            .or_else(|| self.mbtiles.as_ref().map(|m| m.metadata_json()));
        let mut body = json!({
            "tracks": tracks,
            "channels": receive_channels,
            "emergencies": emergencies,
            "tiles": self.tiles,
            "basemap": basemap,
            "sharing": null,
            "isAdmin": is_admin,
            "historyConfigured": self.history.is_some(),
            "videoConfigured": self.videos.is_some(),
            "geofenceConfigured": self.geofences.is_some(),
        });
        if let Some(points) = &self.points {
            match points.view(recipient) {
                Ok(view) => body["sharing"] = view,
                Err(_) => return Err(503),
            }
        }
        Ok(body)
    }

    fn build_chat_snapshot(&self, recipient: &str) -> Result<Value, u16> {
        let Ok(viewer_grants) = self.devices.viewer_grants(recipient) else {
            return Err(503);
        };
        let receive_set: BTreeSet<String> = viewer_grants
            .grants
            .into_iter()
            .filter_map(|(ch, (_, receive))| receive.then_some(ch))
            .collect();
        let receive_channels: Vec<String> = receive_set.iter().cloned().collect();
        let send_channels = viewer_grants.send_channels;

        let snapshot: Vec<ChatRecord> = self
            .chat
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect();

        let messages: Vec<Value> = snapshot
            .iter()
            .filter_map(|rec| {
                let visible_channels: Vec<&str> = rec
                    .channels
                    .intersection(&receive_set)
                    .map(String::as_str)
                    .collect();
                if visible_channels.is_empty() {
                    return None;
                }
                Some(json!({
                    "id": rec.id,
                    "channel": visible_channels[0],
                    "channels": visible_channels,
                    "callsign": rec.callsign,
                    "message": rec.message,
                    "sentAt": rec.sent_at_ms as f64 / 1e3,
                    "source": rec.source,
                }))
            })
            .collect();

        Ok(json!({
            "messages": messages,
            "channels": receive_channels,
            "sendChannels": send_channels,
            "maxMessageLength": MAX_CHAT_MESSAGE_CHARS,
        }))
    }

    /// Authenticated, channel-scoped GeoChat listing (`GET /map/api/chat`).
    fn handle_get_chat(&self, recipient: &str) -> Response {
        match self.build_chat_snapshot(recipient) {
            Ok(body) => admin::json_response(200, body),
            Err(status) => admin::error_response(
                status,
                "Rusty TAK authorization is temporarily unavailable.",
            ),
        }
    }

    /// Authenticated, same-origin channel-scoped TOC GeoChat broadcast (`POST /map/api/chat`).
    fn handle_post_chat(&self, request: &Request, sender: &str) -> Response {
        if !admin::same_origin_json(request) {
            return admin::error_response(403, "Cross-origin request refused.");
        }
        let fields =
            match admin::parse_json_object(&request.body, &["channel", "message", "callsign"]) {
                Ok(fields) => fields,
                Err(resp) => return resp,
            };
        let Some(channel) = fields.get("channel").and_then(Value::as_str) else {
            return admin::error_response(400, "Choose a target channel.");
        };
        if let Err(err) = crate::channel::validate_name(channel) {
            return admin::error_response(400, &err.to_string());
        }
        let Some(raw_message) = fields.get("message").and_then(Value::as_str) else {
            return admin::error_response(400, "Provide a message string.");
        };
        let message = raw_message.trim();
        let message_chars = message.chars().count();
        if message.is_empty()
            || message_chars > MAX_CHAT_MESSAGE_CHARS
            || message.chars().any(|c| {
                (c.is_control() && !matches!(c, '\t' | '\n'))
                    || matches!(c, '\u{FFFE}' | '\u{FFFF}')
            })
        {
            return admin::error_response(
                400,
                "Message must be 1 to 500 characters without control characters.",
            );
        }
        let callsign = match fields.get("callsign") {
            None | Some(Value::Null) => match self.devices.local_user_name(sender) {
                Ok(Some(name)) => name,
                Ok(None) => format!("TOC-{}", &sender[..sender.len().min(8)]),
                Err(_) => {
                    crate::audit::record("browser_chat", "unavailable", Some(sender), None);
                    return admin::error_response(
                        503,
                        "Rusty TAK authorization is temporarily unavailable.",
                    );
                }
            },
            Some(value) => {
                let Some(raw_cs) = value.as_str() else {
                    return admin::error_response(400, "callsign must be a string.");
                };
                let trimmed = raw_cs.trim();
                let cs_chars = trimmed.chars().count();
                if trimmed.is_empty()
                    || cs_chars > MAX_CHAT_CALLSIGN_CHARS
                    || trimmed
                        .chars()
                        .any(|c| c.is_control() || matches!(c, '\u{FFFE}' | '\u{FFFF}'))
                {
                    return admin::error_response(
                        400,
                        "Callsign must be 1 to 64 characters without control characters.",
                    );
                }
                trimmed.to_owned()
            }
        };

        let send_allowed = match self.devices.channel_grant(sender, channel) {
            Ok((send, _)) => send,
            Err(_) => {
                crate::audit::record("browser_chat", "unavailable", Some(sender), None);
                return admin::error_response(
                    503,
                    "Rusty TAK authorization is temporarily unavailable.",
                );
            }
        };
        if !send_allowed {
            crate::audit::record("browser_chat", "send_denied", Some(sender), None);
            return admin::error_response(403, "You do not have send access to that channel.");
        }

        let Ok(msg_id) = random_uuid_v4() else {
            return admin::error_response(503, "Unable to generate GeoChat message ID.");
        };
        let now_ms = crate::shared_point::now_ms();
        let cot_xml = build_geochat_cot(sender, channel, &callsign, message, &msg_id, now_ms);
        self.push_chat_record(ChatRecord {
            id: msg_id.clone(),
            channels: BTreeSet::from([channel.to_owned()]),
            callsign: callsign.clone(),
            message: message.to_owned(),
            sent_at_ms: now_ms,
            source: "browser",
        });
        self.broadcaster
            .publish_channel(&self.devices, channel, Arc::new(cot_xml));
        self.notify_change();
        crate::audit::record("browser_chat", "sent", Some(sender), None);

        admin::json_response(
            201,
            json!({
                "id": msg_id,
                "channel": channel,
                "channels": [channel],
                "callsign": callsign,
                "message": message,
                "sentAt": now_ms as f64 / 1e3,
                "source": "browser",
            }),
        )
    }

    /// Authenticated, channel-scoped active video feed listing (`GET /map/api/videos`).
    fn handle_videos(&self, recipient: &str) -> Response {
        let Some(store) = &self.videos else {
            return admin::json_response(
                200,
                json!({
                    "configured": false,
                    "feeds": [],
                }),
            );
        };
        let Ok(receive_channels) = self.viewer_receive_channels(recipient) else {
            return admin::error_response(
                503,
                "Rusty TAK authorization is temporarily unavailable.",
            );
        };
        match store.list_active_for_channels(&receive_channels) {
            Ok(feeds) => {
                let items: Vec<Value> = feeds.into_iter().map(admin::video_feed_json).collect();
                admin::json_response(
                    200,
                    json!({
                        "configured": true,
                        "feeds": items,
                    }),
                )
            }
            Err(_) => {
                crate::audit::record("video_store", "unavailable", None, None);
                admin::error_response(503, "Video feed store is temporarily unavailable.")
            }
        }
    }

    fn all_defined_channels(&self) -> io::Result<Vec<String>> {
        let db = self.devices.connect(false)?;
        let mut stmt = db
            .prepare("SELECT name FROM channels ORDER BY name ASC")
            .map_err(io::Error::other)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(io::Error::other)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(io::Error::other)?);
        }
        Ok(out)
    }

    fn geofence_channel_context(&self, actor: &str) -> Result<GeofenceChannelContext, u16> {
        let Ok(is_admin) = self.devices.is_admin(actor) else {
            return Err(503);
        };
        let Ok(viewer_grants) = self.devices.viewer_grants(actor) else {
            return Err(503);
        };
        let mut receive_channels: Vec<String> = viewer_grants
            .grants
            .into_iter()
            .filter_map(|(ch, (_, receive))| receive.then_some(ch))
            .collect();
        receive_channels.sort();
        let send_set: BTreeSet<String> = viewer_grants.send_channels.iter().cloned().collect();
        let send_channels = if is_admin {
            let Ok(all) = self.all_defined_channels() else {
                return Err(503);
            };
            all
        } else {
            viewer_grants.send_channels
        };
        Ok(GeofenceChannelContext {
            is_admin,
            receive_channels,
            send_channels,
            send_set,
        })
    }

    fn can_manage_geofence_channel(&self, actor: &str, channel: &str) -> Result<bool, u16> {
        match self.devices.is_admin(actor) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(_) => return Err(503),
        }
        match self.devices.channel_grant(actor, channel) {
            Ok((send, _)) => Ok(send),
            Err(_) => Err(503),
        }
    }

    fn build_geofences_sse_snapshot(&self, recipient: &str) -> Result<Option<Value>, u16> {
        let Some(store) = &self.geofences else {
            return Ok(None);
        };
        let GeofenceChannelContext {
            is_admin,
            receive_channels,
            send_channels,
            send_set,
        } = self.geofence_channel_context(recipient)?;
        let rules = match store.list_rules_for_channels(&receive_channels) {
            Ok(rules) => rules,
            Err(_) => {
                crate::audit::record("geofence_store", "unavailable", None, None);
                return Err(503);
            }
        };
        let breaches = match store
            .list_breaches_for_channels(&receive_channels, crate::geofence::MAX_GEOFENCE_BREACHES)
        {
            Ok(breaches) => breaches,
            Err(_) => {
                crate::audit::record("geofence_store", "unavailable", None, None);
                return Err(503);
            }
        };
        let rules_json: Vec<Value> = rules
            .iter()
            .map(|r| r.json(is_admin || send_set.contains(&r.channel)))
            .collect();
        let breaches_json: Vec<Value> = breaches
            .iter()
            .map(|b| b.json(is_admin || send_set.contains(&b.channel)))
            .collect();
        Ok(Some(json!({
            "configured": true,
            "rules": rules_json,
            "breaches": breaches_json,
            "sendChannels": send_channels,
        })))
    }

    fn handle_geofences(&self, request: &Request, target: &str, actor: &str) -> Response {
        if target == "/map/api/geofences" {
            return match request.method.as_str() {
                "GET" => self.handle_get_geofences(actor),
                "POST" => self.handle_create_geofence(request, actor),
                _ => Response::empty(405),
            };
        }
        if target == "/map/api/geofences/breaches" {
            return if request.method == "GET" {
                self.handle_get_geofence_breaches(actor)
            } else {
                Response::empty(405)
            };
        }
        if let Some(raw_id) = target
            .strip_prefix("/map/api/geofences/breaches/")
            .and_then(|rest| rest.strip_suffix("/acknowledge"))
            && !raw_id.is_empty()
            && !raw_id.contains('/')
        {
            return if request.method == "POST" {
                self.handle_acknowledge_breach(request, raw_id, actor)
            } else {
                Response::empty(405)
            };
        }
        if let Some(raw_id) = target
            .strip_prefix("/map/api/geofences/")
            .and_then(|rest| rest.strip_suffix("/toggle"))
            && !raw_id.is_empty()
            && !raw_id.contains('/')
        {
            return if request.method == "POST" {
                self.handle_toggle_geofence(request, raw_id, actor)
            } else {
                Response::empty(405)
            };
        }
        if let Some(raw_id) = target.strip_prefix("/map/api/geofences/")
            && !raw_id.is_empty()
            && !raw_id.contains('/')
        {
            return match request.method.as_str() {
                "PUT" => self.handle_update_geofence(request, raw_id, actor, false),
                "PATCH" => self.handle_update_geofence(request, raw_id, actor, true),
                "DELETE" => self.handle_delete_geofence(request, raw_id, actor),
                _ => Response::empty(405),
            };
        }
        admin::error_response(404, "Not found.")
    }

    fn handle_get_geofences(&self, actor: &str) -> Response {
        let Some(store) = &self.geofences else {
            return admin::json_response(
                200,
                json!({
                    "configured": false,
                    "rules": [],
                }),
            );
        };
        let Ok(GeofenceChannelContext {
            is_admin,
            receive_channels,
            send_channels,
            send_set,
        }) = self.geofence_channel_context(actor)
        else {
            return admin::error_response(
                503,
                "Rusty TAK authorization is temporarily unavailable.",
            );
        };
        match store.list_rules_for_channels(&receive_channels) {
            Ok(rules) => {
                let items: Vec<Value> = rules
                    .iter()
                    .map(|r| r.json(is_admin || send_set.contains(&r.channel)))
                    .collect();
                admin::json_response(
                    200,
                    json!({
                        "configured": true,
                        "rules": items,
                        "channels": receive_channels,
                        "sendChannels": send_channels,
                    }),
                )
            }
            Err(_) => {
                crate::audit::record("geofence_store", "unavailable", None, Some(actor));
                admin::error_response(503, "Geofence store is temporarily unavailable.")
            }
        }
    }

    fn handle_create_geofence(&self, request: &Request, actor: &str) -> Response {
        if !admin::same_origin_json(request) {
            crate::audit::record("geofence_rule", "csrf_rejected", Some(actor), Some(actor));
            return admin::error_response(403, "Cross-origin request refused.");
        }
        let Some(store) = &self.geofences else {
            return admin::json_response(
                404,
                json!({
                    "configured": false,
                    "error": "Geofence store is not configured on this server.",
                }),
            );
        };
        let fields = match admin::parse_json_object(
            &request.body,
            &[
                "name",
                "channel",
                "triggerMode",
                "affiliation",
                "vertices",
                "enabled",
                "broadcastCot",
            ],
        ) {
            Ok(fields) => fields,
            Err(resp) => return resp,
        };
        let input = match parse_geofence_rule_input(&fields, None) {
            Ok(input) => input,
            Err(resp) => return resp,
        };
        match self.can_manage_geofence_channel(actor, &input.channel) {
            Ok(true) => {}
            Ok(false) => {
                crate::audit::record("geofence_rule", "forbidden", Some(actor), Some(actor));
                return admin::error_response(
                    403,
                    "Send access to the target channel or administrator role is required.",
                );
            }
            Err(status) => {
                crate::audit::record("geofence_rule", "unavailable", Some(actor), Some(actor));
                return admin::error_response(
                    status,
                    "Rusty TAK authorization is temporarily unavailable.",
                );
            }
        }
        match store.create_rule(&input) {
            Ok(rule) => {
                self.notify_change();
                crate::audit::record("geofence_rule", "created", Some(actor), Some(actor));
                admin::json_response(201, rule.json(true))
            }
            Err(err) => {
                if err == crate::geofence::StoreError::Unavailable {
                    crate::audit::record("geofence_store", "unavailable", None, Some(actor));
                }
                admin::error_response(err.status(), err.message())
            }
        }
    }

    fn handle_toggle_geofence(&self, request: &Request, raw_id: &str, actor: &str) -> Response {
        if !admin::same_origin_json(request) {
            crate::audit::record("geofence_rule", "csrf_rejected", Some(actor), Some(actor));
            return admin::error_response(403, "Cross-origin request refused.");
        }
        let Some(store) = &self.geofences else {
            return admin::json_response(
                404,
                json!({
                    "configured": false,
                    "error": "Geofence store is not configured on this server.",
                }),
            );
        };
        let id = match parse_geofence_id(raw_id) {
            Ok(id) => id,
            Err(resp) => return resp,
        };
        let enabled = if request.body.is_empty() {
            None
        } else {
            let fields = match admin::parse_json_object(&request.body, &["enabled"]) {
                Ok(fields) => fields,
                Err(resp) => return resp,
            };
            match fields.get("enabled") {
                None => None,
                Some(Value::Bool(b)) => Some(*b),
                Some(_) => return admin::error_response(400, "enabled must be a boolean."),
            }
        };
        let existing = match store.get_rule(id) {
            Ok(Some(rule)) => rule,
            Ok(None) => return admin::error_response(404, "Unknown geofence rule."),
            Err(err) => {
                if err == crate::geofence::StoreError::Unavailable {
                    crate::audit::record("geofence_store", "unavailable", None, Some(actor));
                }
                return admin::error_response(err.status(), err.message());
            }
        };
        match self.can_manage_geofence_channel(actor, &existing.channel) {
            Ok(true) => {}
            Ok(false) => {
                crate::audit::record("geofence_rule", "forbidden", Some(actor), Some(actor));
                return admin::error_response(
                    403,
                    "Send access to the rule's channel or administrator role is required.",
                );
            }
            Err(status) => {
                crate::audit::record("geofence_rule", "unavailable", Some(actor), Some(actor));
                return admin::error_response(
                    status,
                    "Rusty TAK authorization is temporarily unavailable.",
                );
            }
        }
        match store.set_rule_enabled(id, enabled) {
            Ok(rule) => {
                self.notify_change();
                crate::audit::record("geofence_rule", "toggled", Some(actor), Some(actor));
                admin::json_response(200, rule.json(true))
            }
            Err(err) => {
                if err == crate::geofence::StoreError::Unavailable {
                    crate::audit::record("geofence_store", "unavailable", None, Some(actor));
                }
                admin::error_response(err.status(), err.message())
            }
        }
    }

    fn handle_update_geofence(
        &self,
        request: &Request,
        raw_id: &str,
        actor: &str,
        partial: bool,
    ) -> Response {
        if !admin::same_origin_json(request) {
            crate::audit::record("geofence_rule", "csrf_rejected", Some(actor), Some(actor));
            return admin::error_response(403, "Cross-origin request refused.");
        }
        let Some(store) = &self.geofences else {
            return admin::json_response(
                404,
                json!({
                    "configured": false,
                    "error": "Geofence store is not configured on this server.",
                }),
            );
        };
        let id = match parse_geofence_id(raw_id) {
            Ok(id) => id,
            Err(resp) => return resp,
        };
        let fields = match admin::parse_json_object(
            &request.body,
            &[
                "name",
                "channel",
                "triggerMode",
                "affiliation",
                "vertices",
                "enabled",
                "broadcastCot",
            ],
        ) {
            Ok(fields) => fields,
            Err(resp) => return resp,
        };
        let existing = match store.get_rule(id) {
            Ok(Some(rule)) => rule,
            Ok(None) => return admin::error_response(404, "Unknown geofence rule."),
            Err(err) => {
                if err == crate::geofence::StoreError::Unavailable {
                    crate::audit::record("geofence_store", "unavailable", None, Some(actor));
                }
                return admin::error_response(err.status(), err.message());
            }
        };
        match self.can_manage_geofence_channel(actor, &existing.channel) {
            Ok(true) => {}
            Ok(false) => {
                crate::audit::record("geofence_rule", "forbidden", Some(actor), Some(actor));
                return admin::error_response(
                    403,
                    "Send access to the rule's channel or administrator role is required.",
                );
            }
            Err(status) => {
                crate::audit::record("geofence_rule", "unavailable", Some(actor), Some(actor));
                return admin::error_response(
                    status,
                    "Rusty TAK authorization is temporarily unavailable.",
                );
            }
        }
        let input = match parse_geofence_rule_input(&fields, partial.then_some(&existing)) {
            Ok(input) => input,
            Err(resp) => return resp,
        };
        if input.channel != existing.channel {
            match self.can_manage_geofence_channel(actor, &input.channel) {
                Ok(true) => {}
                Ok(false) => {
                    crate::audit::record("geofence_rule", "forbidden", Some(actor), Some(actor));
                    return admin::error_response(
                        403,
                        "Send access to the target channel or administrator role is required.",
                    );
                }
                Err(status) => {
                    crate::audit::record("geofence_rule", "unavailable", Some(actor), Some(actor));
                    return admin::error_response(
                        status,
                        "Rusty TAK authorization is temporarily unavailable.",
                    );
                }
            }
        }
        match store.update_rule(id, &input) {
            Ok(rule) => {
                self.notify_change();
                crate::audit::record("geofence_rule", "updated", Some(actor), Some(actor));
                admin::json_response(200, rule.json(true))
            }
            Err(err) => {
                if err == crate::geofence::StoreError::Unavailable {
                    crate::audit::record("geofence_store", "unavailable", None, Some(actor));
                }
                admin::error_response(err.status(), err.message())
            }
        }
    }

    fn handle_delete_geofence(&self, request: &Request, raw_id: &str, actor: &str) -> Response {
        if !admin::same_origin_json(request) {
            crate::audit::record("geofence_rule", "csrf_rejected", Some(actor), Some(actor));
            return admin::error_response(403, "Cross-origin request refused.");
        }
        let Some(store) = &self.geofences else {
            return admin::json_response(
                404,
                json!({
                    "configured": false,
                    "error": "Geofence store is not configured on this server.",
                }),
            );
        };
        let id = match parse_geofence_id(raw_id) {
            Ok(id) => id,
            Err(resp) => return resp,
        };
        if !request.body.is_empty()
            && let Err(resp) = admin::parse_json_object(&request.body, &[])
        {
            return resp;
        }
        let existing = match store.get_rule(id) {
            Ok(Some(rule)) => rule,
            Ok(None) => return admin::error_response(404, "Unknown geofence rule."),
            Err(err) => {
                if err == crate::geofence::StoreError::Unavailable {
                    crate::audit::record("geofence_store", "unavailable", None, Some(actor));
                }
                return admin::error_response(err.status(), err.message());
            }
        };
        match self.can_manage_geofence_channel(actor, &existing.channel) {
            Ok(true) => {}
            Ok(false) => {
                crate::audit::record("geofence_rule", "forbidden", Some(actor), Some(actor));
                return admin::error_response(
                    403,
                    "Send access to the rule's channel or administrator role is required.",
                );
            }
            Err(status) => {
                crate::audit::record("geofence_rule", "unavailable", Some(actor), Some(actor));
                return admin::error_response(
                    status,
                    "Rusty TAK authorization is temporarily unavailable.",
                );
            }
        }
        match store.delete_rule(id) {
            Ok(true) => {
                self.notify_change();
                crate::audit::record("geofence_rule", "deleted", Some(actor), Some(actor));
                admin::json_response(200, json!({ "id": id, "deleted": true }))
            }
            Ok(false) => admin::error_response(404, "Unknown geofence rule."),
            Err(err) => {
                if err == crate::geofence::StoreError::Unavailable {
                    crate::audit::record("geofence_store", "unavailable", None, Some(actor));
                }
                admin::error_response(err.status(), err.message())
            }
        }
    }

    fn handle_get_geofence_breaches(&self, actor: &str) -> Response {
        let Some(store) = &self.geofences else {
            return admin::json_response(
                200,
                json!({
                    "configured": false,
                    "breaches": [],
                }),
            );
        };
        let Ok(GeofenceChannelContext {
            is_admin,
            receive_channels,
            send_set,
            ..
        }) = self.geofence_channel_context(actor)
        else {
            return admin::error_response(
                503,
                "Rusty TAK authorization is temporarily unavailable.",
            );
        };
        match store
            .list_breaches_for_channels(&receive_channels, crate::geofence::MAX_GEOFENCE_BREACHES)
        {
            Ok(breaches) => {
                let items: Vec<Value> = breaches
                    .iter()
                    .map(|b| b.json(is_admin || send_set.contains(&b.channel)))
                    .collect();
                admin::json_response(
                    200,
                    json!({
                        "configured": true,
                        "breaches": items,
                    }),
                )
            }
            Err(_) => {
                crate::audit::record("geofence_store", "unavailable", None, Some(actor));
                admin::error_response(503, "Geofence store is temporarily unavailable.")
            }
        }
    }

    fn handle_acknowledge_breach(&self, request: &Request, raw_id: &str, actor: &str) -> Response {
        if !admin::same_origin_json(request) {
            crate::audit::record("geofence_ack", "csrf_rejected", Some(actor), Some(actor));
            return admin::error_response(403, "Cross-origin request refused.");
        }
        let Some(store) = &self.geofences else {
            return admin::json_response(
                404,
                json!({
                    "configured": false,
                    "error": "Geofence store is not configured on this server.",
                }),
            );
        };
        let id = match parse_geofence_id(raw_id) {
            Ok(id) => id,
            Err(resp) => return resp,
        };
        if !request.body.is_empty()
            && let Err(resp) = admin::parse_json_object(&request.body, &[])
        {
            return resp;
        }
        let existing = match store.get_breach(id) {
            Ok(Some(breach)) => breach,
            Ok(None) => return admin::error_response(404, "Unknown geofence breach."),
            Err(err) => {
                if err == crate::geofence::StoreError::Unavailable {
                    crate::audit::record("geofence_store", "unavailable", None, Some(actor));
                }
                return admin::error_response(err.status(), err.message());
            }
        };
        match self.can_manage_geofence_channel(actor, &existing.channel) {
            Ok(true) => {}
            Ok(false) => {
                crate::audit::record("geofence_ack", "forbidden", Some(actor), Some(actor));
                return admin::error_response(
                    403,
                    "Send access to the breach's channel or administrator role is required.",
                );
            }
            Err(status) => {
                crate::audit::record("geofence_ack", "unavailable", Some(actor), Some(actor));
                return admin::error_response(
                    status,
                    "Rusty TAK authorization is temporarily unavailable.",
                );
            }
        }
        match store.acknowledge_breach(id, actor) {
            Ok(breach) => {
                self.notify_change();
                crate::audit::record("geofence_ack", "acknowledged", Some(actor), Some(actor));
                admin::json_response(200, breach.json(true))
            }
            Err(err) => {
                if err == crate::geofence::StoreError::Unavailable {
                    crate::audit::record("geofence_store", "unavailable", None, Some(actor));
                }
                admin::error_response(err.status(), err.message())
            }
        }
    }

    /// Authenticated, channel-scoped active emergencies listing (`GET /map/api/emergencies`).
    fn handle_emergencies(&self, recipient: &str) -> Response {
        let Some(store) = &self.emergencies else {
            return admin::json_response(
                404,
                json!({
                    "configured": false,
                    "emergencies": [],
                }),
            );
        };
        let Ok(receive_channels) = self.viewer_receive_channels(recipient) else {
            return admin::error_response(
                503,
                "Rusty TAK authorization is temporarily unavailable.",
            );
        };
        match store.list_active_for_channels(&receive_channels) {
            Ok((max_age_secs, active)) => admin::json_response(
                200,
                json!({
                    "configured": true,
                    "maxAgeSecs": max_age_secs,
                    "emergencies": active
                        .iter()
                        .map(crate::emergency::ActiveEmergency::json)
                        .collect::<Vec<_>>(),
                }),
            ),
            Err(_) => {
                crate::audit::record("emergency_store", "unavailable", None, None);
                admin::error_response(503, "Emergency alert store is temporarily unavailable.")
            }
        }
    }

    /// Authenticated, channel-scoped historical track export (`GET /map/api/history`).
    fn handle_history(&self, request: &Request, recipient: &str) -> Response {
        let Some(history) = &self.history else {
            return admin::json_response(
                404,
                json!({
                    "configured": false,
                    "error": "Track history is not configured on this server.",
                }),
            );
        };
        let query = request.target.split_once('?').map(|(_, q)| q).unwrap_or("");
        let params = match admin::parse_query(
            query,
            &["format", "channel", "uid", "since", "until", "limit"],
        ) {
            Ok(params) => params,
            Err(resp) => return resp,
        };
        let format = match params.get("format").map(String::as_str) {
            None | Some("") => crate::history::ExportFormat::Json,
            Some(raw) => match crate::history::ExportFormat::parse(raw) {
                Ok(fmt) => fmt,
                Err(_) => {
                    return admin::error_response(400, "format must be json, geojson, or kml.");
                }
            },
        };
        let requested_channel = match params.get("channel").map(String::as_str) {
            None | Some("") => None,
            Some(ch) => {
                if let Err(err) = crate::channel::validate_name(ch) {
                    return admin::error_response(400, &err.to_string());
                }
                Some(ch.to_owned())
            }
        };
        let uid = match params.get("uid").map(String::as_str) {
            None | Some("") => None,
            Some(u) if u.len() <= 256 && !u.chars().any(char::is_control) => Some(u.to_owned()),
            Some(_) => return admin::error_response(400, "Invalid uid parameter."),
        };
        let since_ms = match params.get("since").map(String::as_str) {
            None | Some("") => None,
            Some(raw) => match crate::history::parse_rfc3339_ms(raw) {
                Ok(ms) => Some(ms),
                Err(_) => {
                    return admin::error_response(400, "since must be a valid RFC 3339 timestamp.");
                }
            },
        };
        let until_ms = match params.get("until").map(String::as_str) {
            None | Some("") => None,
            Some(raw) => match crate::history::parse_rfc3339_ms(raw) {
                Ok(ms) => Some(ms),
                Err(_) => {
                    return admin::error_response(400, "until must be a valid RFC 3339 timestamp.");
                }
            },
        };
        if let (Some(since), Some(until)) = (since_ms, until_ms)
            && since > until
        {
            return admin::error_response(400, "since must not be after until.");
        }
        let limit = match params.get("limit").map(String::as_str) {
            None | Some("") => crate::history::DEFAULT_EXPORT_LIMIT,
            Some(raw) => match raw.parse::<usize>() {
                Ok(n) if (1..=crate::history::MAX_EXPORT_LIMIT).contains(&n) => n,
                _ => {
                    return admin::error_response(
                        400,
                        "limit must be an integer between 1 and 5000.",
                    );
                }
            },
        };

        let Ok(viewer_grants) = self.devices.viewer_grants(recipient) else {
            return admin::error_response(
                503,
                "Rusty TAK authorization is temporarily unavailable.",
            );
        };
        let mut receive_channels: Vec<String> = viewer_grants
            .grants
            .into_iter()
            .filter_map(|(ch, (_, receive))| receive.then_some(ch))
            .collect();
        receive_channels.sort();

        let query_channels = if let Some(ch) = requested_channel {
            if !receive_channels.iter().any(|allowed| allowed == &ch) {
                crate::audit::record(
                    "history_export",
                    "forbidden",
                    Some(recipient),
                    Some(recipient),
                );
                return admin::error_response(
                    403,
                    "You do not have receive access to that channel.",
                );
            }
            vec![ch]
        } else {
            receive_channels
        };

        let result = match history.query(&crate::history::Query {
            channels: Some(query_channels),
            uid,
            since_ms,
            until_ms,
            limit,
        }) {
            Ok(result) => result,
            Err(_) => {
                crate::audit::record(
                    "history_export",
                    "unavailable",
                    Some(recipient),
                    Some(recipient),
                );
                return admin::error_response(
                    503,
                    "Track history store is temporarily unavailable.",
                );
            }
        };

        crate::audit::record(
            "history_export",
            "allowed",
            Some(recipient),
            Some(recipient),
        );
        let mut headers = Vec::new();
        if matches!(
            format,
            crate::history::ExportFormat::GeoJson | crate::history::ExportFormat::Kml
        ) {
            headers.push((
                "Content-Disposition",
                format!("attachment; filename=\"{}\"", format.filename()),
            ));
        }
        Response {
            status: 200,
            content_type: format.content_type(),
            body: crate::history::render_export(&result, format),
            headers,
        }
    }

    /// Shared-map writes. A client certificate is sent with cross-site
    /// requests too, so require a same-origin JSON request: a page elsewhere
    /// cannot send this without a CORS preflight, which is never granted.
    fn write_point(&self, request: &Request, target: &str, creator: &str) -> Response {
        let json_response = |status: u16, body: Value| Response {
            status,
            content_type: "application/json",
            body: body.to_string().into_bytes(),
            headers: vec![],
        };
        let object = target.starts_with("/map/api/objects");
        let refused = |refusal: crate::shared_point::Refusal| {
            let message = match refusal {
                crate::shared_point::Refusal::NotFound if object => "No such shared map item.",
                crate::shared_point::Refusal::Unavailable if object => {
                    "Shared map items are temporarily unavailable."
                }
                _ => refusal.message(),
            };
            json_response(refusal.status(), json!({ "error": message }))
        };
        let same_origin = request
            .header("host")
            .zip(request.header("origin"))
            .is_some_and(|(host, origin)| origin.strip_prefix("https://") == Some(host));
        let json_body = request
            .header("content-type")
            .and_then(|t| t.split(';').next())
            .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"));
        if !same_origin || !json_body {
            return json_response(403, json!({ "error": "Cross-origin request refused." }));
        }
        let points = self
            .points
            .as_ref()
            .expect("shared map routes need a store");
        let path = if object {
            "/map/api/objects"
        } else {
            "/map/api/points"
        };
        if target == path {
            let Ok(value) = serde_json::from_slice::<Value>(&request.body) else {
                return refused(crate::shared_point::Refusal::Invalid("Send a JSON object."));
            };
            let created = if object {
                points.create_object(creator, &value)
            } else {
                points.create(creator, &value)
            };
            return match created {
                Ok(point) => {
                    self.notify_change();
                    json_response(
                        201,
                        json!({ "uid": point.uid, "expiresAt": point.expires_ms as f64 / 1e3 }),
                    )
                }
                Err(refusal) => refused(refusal),
            };
        }
        let uid = target
            .strip_prefix(path)
            .and_then(|rest| rest.strip_prefix('/'))
            .and_then(|rest| rest.strip_suffix("/withdraw"))
            .unwrap_or_default();
        let withdrawn = if object {
            points.withdraw_object(uid, creator)
        } else {
            points.withdraw(uid, creator)
        };
        match withdrawn {
            Ok(point) => {
                self.notify_change();
                json_response(
                    200,
                    json!({ "uid": point.uid, "withdrawnAt": point.withdrawn_ms.map(|ms| ms as f64 / 1e3) }),
                )
            }
            Err(refusal) => refused(refusal),
        }
    }
}

fn load_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(io::Error::other("invalid browser map asset"));
    }
    fs::read(path)
}

fn tile_origin(url: &str) -> io::Result<String> {
    let invalid =
        || io::Error::other("--map-tiles requires an HTTPS tile URL with {z}, {x}, and {y}");
    let (authority, path) = url
        .strip_prefix("https://")
        .and_then(|url| url.split_once('/'))
        .ok_or_else(invalid)?;
    let authority: http::uri::Authority = authority.parse().map_err(|_| invalid())?;
    if authority.host().is_empty()
        || !authority
            .as_str()
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
        || !["{z}", "{x}", "{y}"]
            .iter()
            .all(|placeholder| path.contains(placeholder))
        || path
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control() || b"#\\".contains(&b))
    {
        return Err(invalid());
    }
    Ok(format!("https://{authority}"))
}

struct GeofenceChannelContext {
    is_admin: bool,
    receive_channels: Vec<String>,
    send_channels: Vec<String>,
    send_set: BTreeSet<String>,
}

fn parse_geofence_id(raw: &str) -> Result<i64, Response> {
    if raw.is_empty() || raw.len() > 20 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(admin::error_response(400, "Invalid geofence ID."));
    }
    raw.parse::<i64>()
        .ok()
        .filter(|&id| id > 0)
        .ok_or_else(|| admin::error_response(400, "Invalid geofence ID."))
}

fn parse_geofence_vertices(value: &Value) -> Result<Vec<[f64; 2]>, Response> {
    let Some(arr) = value.as_array() else {
        return Err(admin::error_response(
            400,
            "vertices must be an array of [lat, lon] pairs.",
        ));
    };
    let mut raw = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(pair) = item.as_array() else {
            return Err(admin::error_response(
                400,
                "Each vertex must be a [lat, lon] array of two numbers.",
            ));
        };
        if pair.len() != 2 {
            return Err(admin::error_response(
                400,
                "Each vertex must be a [lat, lon] array of two numbers.",
            ));
        }
        let (Some(lat), Some(lon)) = (pair[0].as_f64(), pair[1].as_f64()) else {
            return Err(admin::error_response(
                400,
                "Vertex coordinates must be finite numbers.",
            ));
        };
        raw.push([lat, lon]);
    }
    crate::geofence::validate_vertices(&raw).map_err(|msg| admin::error_response(400, &msg))
}

fn parse_geofence_rule_input(
    fields: &serde_json::Map<String, Value>,
    existing: Option<&crate::geofence::Rule>,
) -> Result<crate::geofence::RuleInput, Response> {
    let name = match fields.get("name") {
        Some(val) => {
            let Some(s) = val.as_str() else {
                return Err(admin::error_response(400, "name must be a string."));
            };
            crate::geofence::validate_rule_name(s)
                .map_err(|msg| admin::error_response(400, &msg))?
        }
        None => match existing {
            Some(rule) => rule.name.clone(),
            None => return Err(admin::error_response(400, "Provide a geofence name.")),
        },
    };
    let channel = match fields.get("channel") {
        Some(val) => {
            let Some(s) = val.as_str() else {
                return Err(admin::error_response(400, "channel must be a string."));
            };
            crate::channel::validate_name(s)
                .map_err(|e| admin::error_response(400, &e.to_string()))?;
            s.to_owned()
        }
        None => match existing {
            Some(rule) => rule.channel.clone(),
            None => return Err(admin::error_response(400, "Choose a target channel.")),
        },
    };
    let trigger_mode = match fields.get("triggerMode") {
        Some(val) => {
            let Some(s) = val.as_str() else {
                return Err(admin::error_response(400, "triggerMode must be a string."));
            };
            crate::geofence::TriggerMode::parse(s)
                .map_err(|msg| admin::error_response(400, &msg))?
        }
        None => match existing {
            Some(rule) => rule.trigger_mode,
            None => {
                return Err(admin::error_response(
                    400,
                    "triggerMode must be enter, exit, or both.",
                ));
            }
        },
    };
    let affiliation = match fields.get("affiliation") {
        Some(val) => {
            let Some(s) = val.as_str() else {
                return Err(admin::error_response(400, "affiliation must be a string."));
            };
            crate::geofence::AffiliationFilter::parse(s)
                .map_err(|msg| admin::error_response(400, &msg))?
        }
        None => existing.map_or(crate::geofence::AffiliationFilter::All, |r| r.affiliation),
    };
    let vertices = match fields.get("vertices") {
        Some(val) => parse_geofence_vertices(val)?,
        None => match existing {
            Some(rule) => rule.vertices.clone(),
            None => {
                return Err(admin::error_response(
                    400,
                    "Provide at least 3 polygon vertices.",
                ));
            }
        },
    };
    let enabled = match fields.get("enabled") {
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(admin::error_response(400, "enabled must be a boolean.")),
        None => existing.is_none_or(|r| r.enabled),
    };
    let broadcast_cot = match fields.get("broadcastCot") {
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return Err(admin::error_response(
                400,
                "broadcastCot must be a boolean.",
            ));
        }
        None => existing.is_some_and(|r| r.broadcast_cot),
    };
    Ok(crate::geofence::RuleInput {
        name,
        channel,
        trigger_mode,
        affiliation,
        vertices,
        enabled,
        broadcast_cot,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn basemap(metadata: &str) -> (tempfile::TempDir, io::Result<Basemap>) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("metadata.json"), metadata).unwrap();
        let basemap = Basemap::open(dir.path());
        (dir, basemap)
    }

    const VALID: &str = r#"{"name":"Exercise area","attribution":"USGS The National Map",
        "format":"png","minzoom":10,"maxzoom":15,"bounds":[-110.02,34.98,-109.97,35.02]}"#;

    #[test]
    fn basemap_resolves_only_in_range_tiles() {
        let (dir, basemap) = basemap(VALID);
        let basemap = basemap.unwrap();
        let root = dir.path().canonicalize().unwrap();
        assert_eq!(
            basemap.tile("/map/basemap/12/789/1606.png"),
            Some(root.join("12/789/1606.png"))
        );
        for target in [
            "/map/basemap/9/1/1.png",
            "/map/basemap/16/1/1.png",
            "/map/basemap/10/1024/1.png",
            "/map/basemap/12/789/1606.jpg",
            "/map/basemap/12/../1606.png",
            "/map/basemap/12/789/1606/1.png",
            "/map/basemap/12/+789/1606.png",
            "/map/basemap//789/1606.png",
            "/map/basemap/metadata.json",
        ] {
            assert_eq!(basemap.tile(target), None, "{target}");
        }
        assert_eq!(
            basemap.client["tiles"], "/map/basemap/{z}/{x}/{y}.png",
            "client tile URL stays on the map origin"
        );
    }

    #[test]
    fn basemap_rejects_invalid_metadata() {
        for metadata in [
            "not json",
            &VALID.replace(r#""format":"png""#, r#""format":"svg""#),
            &VALID.replace(r#""minzoom":10"#, r#""minzoom":16"#),
            &VALID.replace(r#""maxzoom":15"#, r#""maxzoom":21"#),
            &VALID.replace("-109.97", "-110.5"),
            &VALID.replace(r#""name":"Exercise area""#, r#""name":" ""#),
        ] {
            assert!(basemap(metadata).1.is_err(), "{metadata}");
        }
    }

    #[test]
    fn track_parse_and_json_preserve_cot_type_and_visible_channels() {
        let now = OffsetDateTime::now_utc();
        let time_str = now.format(&Rfc3339).unwrap();
        let stale_str = (now + Duration::from_secs(120)).format(&Rfc3339).unwrap();
        let xml = format!(
            r#"<event version="2.0" uid="AIR-1" type="a-h-A-M-F" time="{time_str}" start="{time_str}" stale="{stale_str}" how="m-g"><point lat="35.003" lon="-109.992" hae="0" ce="10" le="10"/><detail><contact callsign="BANDIT-1"/></detail></event>"#
        );
        let track = Track::parse(xml.as_bytes()).expect("valid a-h-A-M-F track");
        assert_eq!(track.uid, "AIR-1");
        assert_eq!(track.cot_type, "a-h-A-M-F");
        assert_eq!(track.label, "BANDIT-1");

        let pub_record = Publication {
            channels: BTreeSet::from(["alpha".to_owned(), "secret".to_owned()]),
            received: Instant::now(),
            received_at: now,
            track,
        };
        let payload = pub_record.json("track-key", &["alpha"], now);
        assert_eq!(payload["cotType"], "a-h-A-M-F");
        assert_eq!(payload["channels"], json!(["alpha"]));
        assert_eq!(payload["label"], "BANDIT-1");
        assert_eq!(payload["current"], true);
        assert!(payload.get("speedMps").is_none());
        assert!(payload.get("courseDeg").is_none());
        assert!(payload.get("batteryPct").is_none());

        let non_atom = xml.replace(r#"type="a-h-A-M-F""#, r#"type="b-m-p-s-m""#);
        assert!(Track::parse(non_atom.as_bytes()).is_none());
    }

    #[test]
    fn track_parse_telemetry_validates_bounds_and_ignores_malformed_values() {
        let now = OffsetDateTime::now_utc();
        let time_str = now.format(&Rfc3339).unwrap();
        let stale_str = (now + Duration::from_secs(120)).format(&Rfc3339).unwrap();

        let xml_valid = format!(
            r#"<event version="2.0" uid="TEL-1" type="a-f-G-U-C" time="{time_str}" start="{time_str}" stale="{stale_str}" how="m-g"><point lat="35.003" lon="-109.992" hae="0" ce="10" le="10"/><detail><contact callsign="ALPHA-1"/><track speed="12.5" course="360.0"/><status battery="18.4"/></detail></event>"#
        );
        let track = Track::parse(xml_valid.as_bytes()).expect("valid telemetry track");
        assert_eq!(track.speed_mps, Some(12.5));
        assert_eq!(track.course_deg, Some(0.0));
        assert_eq!(track.battery_pct, Some(18));

        let pub_record = Publication {
            channels: BTreeSet::from(["ops".to_owned()]),
            received: Instant::now(),
            received_at: now,
            track,
        };
        let payload = pub_record.json("k", &["ops"], now);
        assert_eq!(payload["speedMps"], json!(12.5));
        assert_eq!(payload["courseDeg"], json!(0.0));
        assert_eq!(payload["batteryPct"], json!(18));

        // Malformed values are safely ignored without rejecting the CoT event.
        for (track_attrs, status_attr, exp_speed, exp_course, exp_bat) in [
            (
                r#"speed="NaN" course="inf""#,
                r#"battery="NaN""#,
                None,
                None,
                None,
            ),
            (
                r#"speed="-1" course="-0.5""#,
                r#"battery="-5""#,
                None,
                None,
                None,
            ),
            (
                r#"speed="5000.1" course="360.1""#,
                r#"battery="101""#,
                None,
                None,
                None,
            ),
            (
                r#"speed="abc" course="xyz""#,
                r#"battery="low""#,
                None,
                None,
                None,
            ),
            (
                r#"speed="-0.0" course="-0.0""#,
                r#"battery="0""#,
                Some(0.0),
                Some(0.0),
                Some(0),
            ),
            (
                r#"speed="5000" course="275.5""#,
                r#"battery="100""#,
                Some(5000.0),
                Some(275.5),
                Some(100),
            ),
        ] {
            let xml = format!(
                r#"<event version="2.0" uid="TEL-EDGE" type="a-f-G" time="{time_str}" start="{time_str}" stale="{stale_str}" how="m-g"><point lat="35.0" lon="-110.0" hae="0" ce="10" le="10"/><detail><track {track_attrs}/><status {status_attr}/></detail></event>"#
            );
            let parsed = Track::parse(xml.as_bytes()).expect("event must still parse");
            assert_eq!(parsed.speed_mps, exp_speed, "{track_attrs}");
            assert_eq!(parsed.course_deg, exp_course, "{track_attrs}");
            assert_eq!(parsed.battery_pct, exp_bat, "{status_attr}");
        }
    }

    #[test]
    fn geochat_cot_escapes_xml_and_converts_to_tak_v1_protobuf() {
        let now_ms = crate::shared_point::now_ms();
        let xml = build_geochat_cot(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "ops",
            "TOC <1> & \"HQ\"",
            "Hold at CP <Alpha> & 'Bravo' > \"North\"",
            "11111111-2222-4333-8444-555555555555",
            now_ms,
        );
        let text = std::str::from_utf8(&xml).expect("valid UTF-8");
        let doc = Document::parse(text).expect("valid XML");
        let root = doc.root_element();
        assert_eq!(root.attribute("type"), Some("b-t-f"));
        let detail = root.children().find(|n| n.has_tag_name("detail")).unwrap();
        let chat = detail
            .children()
            .find(|n| n.has_tag_name("__chat"))
            .unwrap();
        assert_eq!(chat.attribute("chatroom"), Some("ops"));
        assert_eq!(chat.attribute("id"), Some("ops"));
        assert_eq!(chat.attribute("senderCallsign"), Some("TOC <1> & \"HQ\""));
        let remarks = detail
            .children()
            .find(|n| n.has_tag_name("remarks"))
            .unwrap();
        assert_eq!(remarks.attribute("to"), Some("ops"));
        assert_eq!(
            remarks.text(),
            Some("Hold at CP <Alpha> & 'Bravo' > \"North\"")
        );

        // Verify TAK Protocol v1 protobuf conversion succeeds cleanly
        let proto = crate::encoding::to_protobuf(&xml, crate::MAX_EVENT_BYTES)
            .expect("GeoChat XML converts cleanly to TAK v1 protobuf");
        assert!(!proto.is_empty());

        // Verify inbound parser extracts message & ignores delivery receipts (b-t-f-d-d)
        let parsed = parse_inbound_chat(&xml, "abcdef0123456789").expect("parses b-t-f");
        assert_eq!(parsed.callsign, "TOC <1> & \"HQ\"");
        assert_eq!(parsed.message, "Hold at CP <Alpha> & 'Bravo' > \"North\"");

        let receipt = text.replace(r#"type="b-t-f""#, r#"type="b-t-f-d-d""#);
        assert!(parse_inbound_chat(receipt.as_bytes(), "abcdef0123456789").is_none());
    }
}
