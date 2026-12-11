//! Read-only map projection of authenticated local CoT publications.
use crate::{
    device::{Store, identity},
    https::{Request, Response},
};
use roxmltree::Document;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs, io,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const MAX_TRACKS: usize = 512;
const MAX_TRACK_AGE: Duration = Duration::from_secs(120);
const MAX_ASSET_BYTES: u64 = 8 * 1024 * 1024;

struct Track {
    uid: String,
    label: String,
    latitude: f64,
    longitude: f64,
    updated: OffsetDateTime,
    stale: OffsetDateTime,
}

impl Track {
    fn parse(event: &[u8]) -> Option<Self> {
        let document = Document::parse(std::str::from_utf8(event).ok()?).ok()?;
        let event = document.root_element();
        if !event.has_tag_name("event") || !event.attribute("type")?.starts_with("a-") {
            return None;
        }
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
        let label = event
            .children()
            .find(|n| n.has_tag_name("detail"))
            .and_then(|detail| detail.children().find(|n| n.has_tag_name("contact")))
            .and_then(|contact| contact.attribute("callsign"))
            .filter(|label| !label.trim().is_empty())
            .unwrap_or(uid)
            .chars()
            .filter(|c| !c.is_control())
            .take(96)
            .collect();
        Some(Self {
            uid: uid.into(),
            label,
            latitude,
            longitude,
            updated,
            stale,
        })
    }
}

struct Publication {
    channels: BTreeSet<String>,
    received: Instant,
    track: Track,
}

impl Publication {
    fn fresh(&self, now: OffsetDateTime) -> bool {
        self.received.elapsed() < MAX_TRACK_AGE && self.track.stale > now
    }

    fn json(&self, key: &str) -> Value {
        let timestamp = |time: OffsetDateTime| time.unix_timestamp_nanos() as f64 / 1e9;
        json!({
            "id": key,
            "uid": self.track.uid,
            "label": self.track.label,
            "latitude": self.track.latitude,
            "longitude": self.track.longitude,
            "updatedAt": timestamp(self.track.updated),
        })
    }
}

pub struct BrowserMap {
    devices: Store,
    assets: HashMap<String, (&'static str, Vec<u8>)>,
    tracks: Mutex<BTreeMap<(String, String), Arc<Publication>>>,
    tiles: Option<String>,
    csp: String,
}

impl BrowserMap {
    pub fn open(devices: Store, build: &Path, tiles: Option<&str>) -> io::Result<Self> {
        let origin = tiles.map(tile_origin).transpose()?;
        let origin = origin
            .as_deref()
            .map(|origin| format!(" {origin}"))
            .unwrap_or_default();
        let csp = format!(
            "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:{origin}; connect-src 'self'{origin}; worker-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
        );
        let mut assets = HashMap::from([(
            "/map/".into(),
            (
                "text/html; charset=utf-8",
                load_file(&build.join("index.html"))?,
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
                let asset = load_file(&file.path())?;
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
            tiles: tiles.map(str::to_owned),
            csp,
        })
    }

    pub fn observe(&self, leaf: &[u8], event: &[u8]) -> io::Result<()> {
        let Some(track) = Track::parse(event) else {
            return Ok(());
        };
        let sender = identity(leaf);
        let channels = self.devices.publication_channels(&sender)?;
        if channels.is_empty() {
            return Ok(());
        }
        let key = (sender, track.uid.clone());
        let mut tracks = self.tracks.lock().unwrap();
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
                track,
            }),
        );
        Ok(())
    }

    pub fn handle(&self, request: Request) -> Response {
        let mut response = self.route(request);
        response.headers.extend([
            ("X-Content-Type-Options", "nosniff".into()),
            ("Content-Security-Policy", self.csp.clone()),
            ("Referrer-Policy", "no-referrer".into()),
        ]);
        response
    }

    fn route(&self, request: Request) -> Response {
        if request.method != "GET" {
            return Response::empty(405);
        }
        let target = request.target.split('?').next().unwrap_or_default();
        let html = matches!(target, "/map" | "/map/");
        let recipient = match request.authorized_device(&self.devices) {
            Ok(id) => id,
            Err(err) => {
                let (status, message) = if request.verified_client_leaf.is_none() {
                    (
                        401,
                        "Select an enrolled Rusty TAK client certificate in your browser.",
                    )
                } else if err.kind() == io::ErrorKind::PermissionDenied {
                    (403, "This certificate does not have access to Rusty TAK.")
                } else {
                    (503, "Rusty TAK authorization is temporarily unavailable.")
                };
                let mut response = Response::empty(status);
                if html {
                    response.body = message.as_bytes().to_vec();
                }
                return response;
            }
        };
        if target == "/map/api/tracks" {
            let now = OffsetDateTime::now_utc();
            let tracks: Vec<_> = self
                .tracks
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, event)| event.fresh(now))
                .map(|(key, event)| (key.clone(), event.clone()))
                .collect();
            let publishers = tracks
                .iter()
                .map(|((sender, _), _)| sender.as_str())
                .collect::<HashSet<_>>();
            let Ok(current) = self.devices.map_publishers(&recipient, &publishers) else {
                return Response::empty(503);
            };
            let now = OffsetDateTime::now_utc();
            let tracks: Vec<_> = tracks
                .iter()
                .filter(|((sender, _), event)| {
                    event.fresh(now)
                        && current
                            .get(sender)
                            .is_some_and(|channels| !channels.is_disjoint(&event.channels))
                })
                .map(|((sender, uid), event)| {
                    event.json(&identity(format!("{sender}:{uid}").as_bytes()))
                })
                .collect();
            return Response {
                status: 200,
                content_type: "application/json",
                body: json!({"tracks": tracks, "tiles": self.tiles})
                    .to_string()
                    .into_bytes(),
                headers: vec![],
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

fn load_file(path: &Path) -> io::Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.len() > MAX_ASSET_BYTES {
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
