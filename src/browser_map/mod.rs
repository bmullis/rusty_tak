//! Authenticated browser map projection, Operator Admin Console API, and SSE hub.
//!
//! Every HTTP route under `/map/*` and `/map/api/*` passes through
//! [`gate::MapHttpGate`] before any domain handler runs, enforcing mTLS peer
//! admission, optional admin-role verification, automatic same-origin JSON CSRF
//! checks on every mutating method, strict request decoding, and response
//! security headers. Long-lived `GET /map/api/events` streams are isolated
//! inside [`sse::SseHub`].
mod admin;
mod chat;
pub mod gate;
mod geofences;
mod history;
mod points;
pub mod sse;
mod tiles;
mod tracks;

pub use gate::{AccessAudit, AuthenticatedCtx, CsrfAudit, MapHttpGate, RoutePolicy};
pub use sse::{MAX_SSE_CLIENTS, SseHub, ViewerSnapshots};

use crate::{
    device::{Store, identity},
    https::{HandlerOutput, Request, Response},
    monitor::Monitor,
};
use std::{
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize},
    },
};

/// Authenticated browser map HTTP & SSE coordinator.
pub struct BrowserMap {
    stores: crate::store_registry::StoreRegistry,
    gate: MapHttpGate,
    sse: SseHub,
    assets: tiles::MapAssets,
    tracks: tracks::TrackProjection,
    chat: chat::ChatBuffer,
    monitor: Monitor,
    sessions: crate::relay::SessionRegistry,
    broadcaster: crate::relay::Broadcaster,
    ca_pem: Option<Vec<u8>>,
    udp_ingest_telemetry: Option<crate::udp_ingest::Telemetry>,
    federation_telemetry: Option<crate::federation::Telemetry>,
}

impl BrowserMap {
    pub fn open(
        stores: crate::store_registry::StoreRegistry,
        build: &Path,
        tiles: Option<&str>,
        basemap: Option<&Path>,
    ) -> io::Result<Self> {
        if stores.devices().is_none() {
            return Err(io::Error::other("browser map requires --device-store"));
        }
        let assets = tiles::MapAssets::load(build, tiles, basemap, stores.mbtiles().is_some())?;
        let gate = MapHttpGate::new(assets.csp.clone());
        Ok(Self {
            stores,
            gate,
            sse: SseHub::default(),
            assets,
            tracks: tracks::TrackProjection::default(),
            chat: chat::ChatBuffer::default(),
            monitor: Monitor::default(),
            sessions: crate::relay::SessionRegistry::default(),
            broadcaster: crate::relay::Broadcaster::default(),
            ca_pem: None,
            udp_ingest_telemetry: None,
            federation_telemetry: None,
        })
    }

    pub(super) fn devices(&self) -> &Store {
        self.stores
            .devices()
            .expect("BrowserMap requires a configured device store")
    }

    pub(super) fn viewer_receive_channels(&self, recipient: &str) -> io::Result<Vec<String>> {
        let viewer_grants = self.devices().viewer_grants(recipient)?;
        let mut receive_channels: Vec<String> = viewer_grants
            .grants
            .into_iter()
            .filter_map(|(ch, (_, receive))| receive.then_some(ch))
            .collect();
        receive_channels.sort();
        Ok(receive_channels)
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
        self.sse.set_stop(stop);
        self
    }

    /// Signal shutdown and immediately wake every active SSE stream so it sends
    /// TLS `close_notify` and records its `disconnected` audit event cleanly.
    pub fn shutdown(&self) {
        self.sse.shutdown();
    }

    /// Shareable counter of currently active authenticated SSE client streams.
    pub fn sse_clients(&self) -> Arc<AtomicUsize> {
        self.sse.active_clients()
    }

    /// Notify active SSE subscribers that map state changed.
    pub fn notify_change(&self) {
        self.sse.notify_change();
    }

    pub fn observe(&self, leaf: &[u8], event: &[u8]) -> io::Result<()> {
        self.observe_identity(&identity(leaf), event)
    }

    /// Record a track, emergency notification, or inbound GeoChat attributed
    /// directly to a verified 64-hex device identity (used by both mTLS
    /// sessions and the loopback UDP ingest bridge).
    pub fn observe_identity(&self, sender: &str, event: &[u8]) -> io::Result<()> {
        let (matched, changed) = self.tracks.observe(self.devices(), sender, event)?;
        if matched {
            if changed {
                self.notify_change();
            }
            return Ok(());
        }
        let (matched, changed) = self.chat.observe(self.devices(), sender, event)?;
        if matched {
            if changed {
                self.notify_change();
            }
            return Ok(());
        }
        if self.stores.emergencies().is_some() && crate::emergency::parse_cot(event).is_some() {
            self.notify_change();
        }
        Ok(())
    }

    /// Handle a buffered HTTP request through [`MapHttpGate`].
    pub fn handle(&self, request: Request) -> Response {
        let path = request.target.split('?').next().unwrap_or_default();
        let policy = self.policy_for(path);
        self.gate.dispatch(self.devices(), &request, policy, |ctx| {
            self.dispatch_authenticated(ctx)
        })
    }

    /// Streaming-capable HTTPS handler supporting `GET /map/api/events` (SSE)
    /// alongside all buffered browser map and Admin Console routes.
    pub fn handle_stream(self: &Arc<Self>, request: Request) -> HandlerOutput {
        let target = request.target.split('?').next().unwrap_or_default();
        if target == "/map/api/events" {
            let map = Arc::clone(self);
            return self.sse.handle_stream(
                self.devices().clone(),
                &self.gate,
                request,
                move |recipient| map.build_viewer_snapshots(recipient),
            );
        }
        HandlerOutput::Buffered(self.handle(request))
    }

    fn build_viewer_snapshots(&self, recipient: &str) -> Result<ViewerSnapshots, u16> {
        let tracks = tracks::build_tracks_snapshot(self, recipient)?.to_string();
        let chat = chat::build_chat_snapshot(self, recipient)?.to_string();
        let geofences =
            geofences::build_geofences_sse_snapshot(self, recipient)?.map(|v| v.to_string());
        Ok(ViewerSnapshots {
            tracks,
            chat,
            geofences,
        })
    }

    fn policy_for(&self, path: &str) -> RoutePolicy {
        if path == "/map/api/admin" || path.starts_with("/map/api/admin/") {
            return RoutePolicy {
                allowed_methods: &["GET", "POST", "PUT", "DELETE"],
                require_admin: true,
                html_error_body: false,
                access_audit: AccessAudit::OperatorAccess,
                csrf_audit: CsrfAudit::OperatorRequest,
            };
        }
        if path == "/map/api/geofences" || path.starts_with("/map/api/geofences/") {
            let csrf_audit = if path.starts_with("/map/api/geofences/breaches/")
                && path.ends_with("/acknowledge")
            {
                CsrfAudit::GeofenceAck
            } else {
                CsrfAudit::GeofenceRule
            };
            return RoutePolicy {
                allowed_methods: &["GET", "POST", "PUT", "PATCH", "DELETE"],
                require_admin: false,
                html_error_body: false,
                access_audit: AccessAudit::None,
                csrf_audit,
            };
        }
        if path == "/map/api/chat" {
            return RoutePolicy {
                allowed_methods: &["GET", "POST"],
                require_admin: false,
                html_error_body: false,
                access_audit: AccessAudit::None,
                csrf_audit: CsrfAudit::None,
            };
        }
        if self.stores.points().is_some() && points::is_write_path(path) {
            return RoutePolicy {
                allowed_methods: &["GET", "POST"],
                require_admin: false,
                html_error_body: false,
                access_audit: AccessAudit::None,
                csrf_audit: CsrfAudit::None,
            };
        }
        RoutePolicy {
            allowed_methods: &["GET"],
            require_admin: false,
            html_error_body: matches!(path, "/map" | "/map/"),
            access_audit: AccessAudit::None,
            csrf_audit: CsrfAudit::None,
        }
    }

    fn dispatch_authenticated(&self, ctx: &AuthenticatedCtx<'_>) -> Response {
        let target = ctx.path();
        if target == "/map/api/admin" || target.starts_with("/map/api/admin/") {
            return admin::handle(self, ctx);
        }
        if target == "/map/api/geofences" || target.starts_with("/map/api/geofences/") {
            return geofences::handle(self, ctx);
        }
        if target == "/map/api/chat" {
            return chat::handle(self, ctx);
        }
        if ctx.method() == "POST" && self.stores.points().is_some() && points::is_write_path(target)
        {
            return points::handle_write(self, ctx);
        }
        if target == "/map/api/history" {
            return history::handle(self, ctx);
        }
        if target == "/map/api/emergencies" {
            return tracks::handle_emergencies(self, ctx);
        }
        if target == "/map/api/videos" {
            return tracks::handle_videos(self, ctx);
        }
        if target == "/map/api/tracks" {
            return tracks::handle_tracks(self, ctx);
        }
        if target == "/map/tiles/metadata.json" {
            return tiles::handle_mbtiles_metadata(self);
        }
        if target.starts_with("/map/tiles/") {
            return tiles::handle_mbtiles_tile(self, ctx);
        }
        tiles::handle_basemap_or_asset(self, ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store_registry::StoreRegistry;
    use serde_json::{Value, json};
    use std::fs;

    fn test_map_fixture() -> (tempfile::TempDir, BrowserMap, Vec<u8>, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let build = dir.path().join("dist");
        fs::create_dir_all(build.join("assets")).unwrap();
        fs::write(
            build.join("index.html"),
            "<!doctype html><title>map</title>",
        )
        .unwrap();
        fs::write(build.join("assets/app.js"), "console.log('ok');").unwrap();
        fs::write(build.join("assets/app.css"), "body{}").unwrap();

        let devices = Store::init(&dir.path().join("devices.sqlite")).unwrap();
        let viewer_leaf = b"viewer-leaf-der".to_vec();
        let viewer_id = identity(&viewer_leaf);
        devices
            .connect(true)
            .unwrap()
            .execute(
                "INSERT INTO devices(id, enabled) VALUES (?1, 1)",
                [&viewer_id],
            )
            .unwrap();

        let admin_leaf = b"admin-leaf-der".to_vec();
        let admin_id = identity(&admin_leaf);
        devices
            .connect(true)
            .unwrap()
            .execute(
                "INSERT INTO devices(id, enabled) VALUES (?1, 1)",
                [&admin_id],
            )
            .unwrap();
        devices.set_admin(&admin_id, true).unwrap();

        crate::channel::create(&devices, "ops").unwrap();
        crate::channel::set(&devices, "ops", &viewer_id, "both").unwrap();
        crate::channel::set(&devices, "ops", &admin_id, "both").unwrap();

        let points_path = dir.path().join("points.sqlite");
        crate::shared_point::Points::init(&points_path).unwrap();
        let points =
            Arc::new(crate::shared_point::Points::open(&points_path, devices.clone()).unwrap());
        let geofences = Arc::new(
            crate::geofence::Store::open_or_init(&dir.path().join("geofences.sqlite")).unwrap(),
        );

        let registry = StoreRegistry::from_devices(devices)
            .with_points(Some(points))
            .with_geofences(Some(geofences));
        let map = BrowserMap::open(registry, &build, None, None).unwrap();
        (dir, map, viewer_leaf, admin_leaf)
    }

    fn header<'a>(resp: &'a Response, name: &str) -> Option<&'a str> {
        resp.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn req(
        method: &str,
        target: &str,
        headers: Vec<(&str, &str)>,
        body: &[u8],
        leaf: Option<&[u8]>,
    ) -> Request {
        Request {
            method: method.into(),
            target: target.into(),
            headers: headers
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
            body: body.to_vec(),
            verified_client_leaf: leaf.map(|b| b.to_vec()),
        }
    }

    #[test]
    fn write_point_chat_geofence_and_admin_mutating_routes_enforce_csrf_before_stores() {
        let (_dir, map, viewer_leaf, admin_leaf) = test_map_fixture();

        let cases: &[(&str, &str, &[u8], &[u8])] = &[
            (
                "POST",
                "/map/api/points",
                br#"{"channel":"ops","label":"CP1","latitude":35.0,"longitude":-110.0,"color":"green"}"#,
                &viewer_leaf,
            ),
            (
                "POST",
                "/map/api/objects",
                br#"{"kind":"location","channel":"ops","label":"L1","latitude":35.0,"longitude":-110.0}"#,
                &viewer_leaf,
            ),
            (
                "POST",
                "/map/api/chat",
                br#"{"channel":"ops","message":"hello"}"#,
                &viewer_leaf,
            ),
            (
                "POST",
                "/map/api/geofences",
                br#"{"name":"Zone","channel":"ops","triggerMode":"enter","vertices":[[35.0,-110.0],[35.1,-110.0],[35.1,-109.9]]}"#,
                &viewer_leaf,
            ),
            (
                "POST",
                "/map/api/admin/channels",
                br#"{"name":"bravo"}"#,
                &admin_leaf,
            ),
        ];

        for (method, path, body, leaf) in cases {
            // Missing Origin -> 403 before touching any store
            let resp = map.handle(req(
                method,
                path,
                vec![
                    ("Host", "localhost:8444"),
                    ("Content-Type", "application/json"),
                ],
                body,
                Some(leaf),
            ));
            assert_eq!(resp.status, 403, "{method} {path} missing Origin");
            assert_eq!(header(&resp, "Cache-Control"), Some("no-store"));

            // Cross-origin Origin -> 403 before touching any store
            let resp = map.handle(req(
                method,
                path,
                vec![
                    ("Host", "localhost:8444"),
                    ("Origin", "https://attacker.invalid"),
                    ("Content-Type", "application/json"),
                ],
                body,
                Some(leaf),
            ));
            assert_eq!(resp.status, 403, "{method} {path} mismatched Origin");

            // Wrong Content-Type -> 403 before touching any store
            let resp = map.handle(req(
                method,
                path,
                vec![
                    ("Host", "localhost:8444"),
                    ("Origin", "https://localhost:8444"),
                    ("Content-Type", "text/plain"),
                ],
                body,
                Some(leaf),
            ));
            assert_eq!(resp.status, 403, "{method} {path} wrong Content-Type");
        }

        // Verify ZERO side effects happened in any store after all rejected CSRF probes
        let tracks = map.handle(req(
            "GET",
            "/map/api/tracks",
            vec![],
            b"",
            Some(&viewer_leaf),
        ));
        assert_eq!(tracks.status, 200);
        assert_eq!(header(&tracks, "Cache-Control"), Some("no-store"));
        let tracks_json: Value = serde_json::from_slice(&tracks.body).unwrap();
        assert_eq!(tracks_json["sharing"]["points"], json!([]));

        let chat = map.handle(req("GET", "/map/api/chat", vec![], b"", Some(&viewer_leaf)));
        assert_eq!(chat.status, 200);
        let chat_json: Value = serde_json::from_slice(&chat.body).unwrap();
        assert_eq!(chat_json["messages"], json!([]));

        let geos = map.handle(req(
            "GET",
            "/map/api/geofences",
            vec![],
            b"",
            Some(&viewer_leaf),
        ));
        assert_eq!(geos.status, 200);
        let geos_json: Value = serde_json::from_slice(&geos.body).unwrap();
        assert_eq!(geos_json["rules"], json!([]));

        let channels = map.handle(req(
            "GET",
            "/map/api/admin/channels",
            vec![],
            b"",
            Some(&admin_leaf),
        ));
        assert_eq!(channels.status, 200);
        let channels_json: Value = serde_json::from_slice(&channels.body).unwrap();
        assert_eq!(channels_json["channels"].as_array().unwrap().len(), 1);

        // Same-origin JSON succeeds on write_point, and withdraw also enforces CSRF automatically
        let expires_at = (crate::shared_point::now_ms() / 1000) + 3600;
        let point_body = json!({
            "channel": "ops",
            "name": "CP1",
            "latitude": 35.0,
            "longitude": -110.0,
            "expiresAt": expires_at,
        })
        .to_string();
        let created = map.handle(req(
            "POST",
            "/map/api/points",
            vec![
                ("Host", "localhost:8444"),
                ("Origin", "https://localhost:8444"),
                ("Content-Type", "application/json"),
            ],
            point_body.as_bytes(),
            Some(&viewer_leaf),
        ));
        assert_eq!(created.status, 201);
        let created_json: Value = serde_json::from_slice(&created.body).unwrap();
        let uid = created_json["uid"].as_str().unwrap();

        let withdraw_path = format!("/map/api/points/{uid}/withdraw");
        let csrf_blocked = map.handle(req(
            "POST",
            &withdraw_path,
            vec![
                ("Host", "localhost:8444"),
                ("Content-Type", "application/json"),
            ],
            b"{}",
            Some(&viewer_leaf),
        ));
        assert_eq!(csrf_blocked.status, 403);

        let withdrawn = map.handle(req(
            "POST",
            &withdraw_path,
            vec![
                ("Host", "localhost:8444"),
                ("Origin", "https://localhost:8444"),
                ("Content-Type", "application/json"),
            ],
            b"{}",
            Some(&viewer_leaf),
        ));
        assert_eq!(withdrawn.status, 200);
    }
}
