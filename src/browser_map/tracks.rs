//! Live track projection, CoT telemetry parsing, and read-only map snapshot,
//! emergency, and video listing endpoints (`/map/api/tracks`,
//! `/map/api/emergencies`, `/map/api/videos`).
use super::{
    BrowserMap, admin,
    gate::{AuthenticatedCtx, error_response, json_response},
};
use crate::{device::identity, https::Response};
use roxmltree::Document;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    io,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const MAX_TRACKS: usize = 512;
const CURRENT_FOR: Duration = Duration::from_secs(120);
/// Provisional: how long a last report stays listed is an open product decision.
const RETAIN_FOR: Duration = Duration::from_secs(60 * 60);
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

#[derive(Default)]
pub(super) struct TrackProjection {
    tracks: Mutex<BTreeMap<(String, String), Arc<Publication>>>,
}

impl TrackProjection {
    /// Observe an inbound CoT event. Returns `Ok(true)` if the event was a valid
    /// `a-*` track event (whether newly stored, updated, or ignored as older/unauthorized).
    pub(super) fn observe(
        &self,
        devices: &crate::device::Store,
        sender: &str,
        event: &[u8],
    ) -> io::Result<(bool, bool)> {
        let Some(track) = Track::parse(event) else {
            return Ok((false, false));
        };
        let channels = devices.publication_channels(sender)?;
        if channels.is_empty() {
            return Ok((true, false));
        }
        let key = (sender.to_owned(), track.uid.clone());
        let mut tracks = self.tracks.lock().unwrap();
        tracks.retain(|_, publication| publication.retained());
        if tracks
            .get(&key)
            .is_some_and(|p| p.track.updated >= track.updated)
        {
            return Ok((true, false));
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
        Ok((true, true))
    }

    fn retained_snapshot(&self) -> Vec<((String, String), Arc<Publication>)> {
        self.tracks
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, event)| event.retained())
            .map(|(key, event)| (key.clone(), event.clone()))
            .collect()
    }
}

pub(super) fn build_tracks_snapshot(map: &BrowserMap, recipient: &str) -> Result<Value, u16> {
    let Ok(is_admin) = map.devices().is_admin(recipient) else {
        return Err(503);
    };
    let Ok(receive_channels) = map.viewer_receive_channels(recipient) else {
        return Err(503);
    };
    let tracks = map.tracks.retained_snapshot();
    let publishers = tracks
        .iter()
        .map(|((sender, _), _)| sender.as_str())
        .collect::<HashSet<_>>();
    let Ok(current) = map.devices().map_publishers(recipient, &publishers) else {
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
    let emergencies = if let Some(store) = map.stores.emergencies() {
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
    let basemap = map
        .assets
        .client_basemap(map.stores.mbtiles().map(Arc::as_ref));
    let mut body = json!({
        "tracks": tracks,
        "channels": receive_channels,
        "emergencies": emergencies,
        "tiles": map.assets.tiles,
        "basemap": basemap,
        "sharing": null,
        "isAdmin": is_admin,
        "historyConfigured": map.stores.history().is_some(),
        "videoConfigured": map.stores.videos().is_some(),
        "geofenceConfigured": map.stores.geofences().is_some(),
    });
    if let Some(points) = map.stores.points() {
        match points.view(recipient) {
            Ok(view) => body["sharing"] = view,
            Err(_) => return Err(503),
        }
    }
    Ok(body)
}

pub(super) fn handle_tracks(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    match build_tracks_snapshot(map, ctx.actor()) {
        Ok(body) => json_response(200, body),
        Err(status) => Response::empty(status),
    }
}

/// Authenticated, channel-scoped active emergencies listing (`GET /map/api/emergencies`).
pub(super) fn handle_emergencies(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let Some(store) = map.stores.emergencies() else {
        return json_response(
            404,
            json!({
                "configured": false,
                "emergencies": [],
            }),
        );
    };
    let Ok(receive_channels) = map.viewer_receive_channels(ctx.actor()) else {
        return error_response(503, "Rusty TAK authorization is temporarily unavailable.");
    };
    match store.list_active_for_channels(&receive_channels) {
        Ok((max_age_secs, active)) => json_response(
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
            error_response(503, "Emergency alert store is temporarily unavailable.")
        }
    }
}

/// Authenticated, channel-scoped active video feed listing (`GET /map/api/videos`).
pub(super) fn handle_videos(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let Some(store) = map.stores.videos() else {
        return json_response(
            200,
            json!({
                "configured": false,
                "feeds": [],
            }),
        );
    };
    let Ok(receive_channels) = map.viewer_receive_channels(ctx.actor()) else {
        return error_response(503, "Rusty TAK authorization is temporarily unavailable.");
    };
    match store.list_active_for_channels(&receive_channels) {
        Ok(feeds) => {
            let items: Vec<Value> = feeds.into_iter().map(admin::video_feed_json).collect();
            json_response(
                200,
                json!({
                    "configured": true,
                    "feeds": items,
                }),
            )
        }
        Err(_) => {
            crate::audit::record("video_store", "unavailable", None, None);
            error_response(503, "Video feed store is temporarily unavailable.")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
