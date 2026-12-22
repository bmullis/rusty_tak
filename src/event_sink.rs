//! Unified CoT event observation fan-out seam across mTLS client, loopback UDP
//! ingest, and pinned federation peer ingress.
//!
//! Replaces the three duplicated observation closures previously wired in
//! `src/main.rs` while preserving mission snapshots, browser map updates, track
//! history persistence, channel-scoped geofence evaluation, non-looping `b-a-g`
//! CoT alert broadcast, and SSE change notifications.
use crate::{browser_map::BrowserMap, device, relay::Broadcaster, store_registry::StoreRegistry};
use std::sync::Arc;

/// Ingress source of an accepted CoT event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventSource {
    /// Authenticated local mTLS CoT client session (XML or decoded TAK v1).
    MtlsClient,
    /// Authenticated loopback-only UDP CoT ingest datagram.
    UdpIngest,
    /// Authenticated pinned federation peer session (strictly channel-scoped).
    FederationPeer,
}

/// Single CoT observation dispatcher shared across all relay ingress paths.
#[derive(Clone, Default)]
pub struct EventSink {
    stores: StoreRegistry,
    map: Option<Arc<BrowserMap>>,
    broadcaster: Option<Broadcaster>,
    federation_scope: Option<(String, String)>,
    log_accepted: bool,
}

impl EventSink {
    /// Create a new fan-out sink backed by the configured `StoreRegistry`.
    pub fn new(stores: StoreRegistry) -> Self {
        Self {
            stores,
            map: None,
            broadcaster: None,
            federation_scope: None,
            log_accepted: false,
        }
    }

    /// Attach the browser map projection for live tracks, GeoChat, and SSE wakeups.
    pub fn with_map(mut self, map: Option<Arc<BrowserMap>>) -> Self {
        self.map = map;
        self
    }

    /// Attach the relay channel broadcaster for optional geofence `b-a-g` CoT alerts.
    pub fn with_broadcaster(mut self, broadcaster: Option<Broadcaster>) -> Self {
        self.broadcaster = broadcaster;
        self
    }

    /// Pin federation peer geofence evaluation strictly to `(peer_identity, channel)`.
    pub fn with_federation_scope(mut self, scope: Option<(String, String)>) -> Self {
        self.federation_scope = scope;
        self
    }

    /// Emit `Accepted CoT event (<N> bytes)` on stdout for local mTLS and UDP ingress.
    pub fn with_accepted_logging(mut self, enabled: bool) -> Self {
        self.log_accepted = enabled;
        self
    }

    /// Dispatch an accepted CoT frame attributed to a verified client leaf DER.
    pub fn observe_leaf(&self, source: EventSource, leaf: &[u8], event: &[u8]) {
        let sender_id = device::identity(leaf);
        self.observe_identity(source, &sender_id, event);
    }

    /// Dispatch an accepted CoT frame attributed to a verified 64-hex device identity.
    pub fn observe_identity(&self, source: EventSource, sender_id: &str, event: &[u8]) {
        match source {
            EventSource::MtlsClient | EventSource::UdpIngest => {
                if let Some(missions) = self.stores.missions()
                    && missions.observe_identity(sender_id, event).is_err()
                {
                    eprintln!("Mission event snapshot failed");
                }
                if let Some(map) = &self.map {
                    let _ = map.observe_identity(sender_id, event);
                }
                if let (Some(history), Some(devices)) =
                    (self.stores.history(), self.stores.devices())
                    && history.observe_identity(devices, sender_id, event).is_err()
                {
                    eprintln!("Track history recording failed");
                }
                self.evaluate_geofences(source, sender_id, event);
                if self.log_accepted {
                    println!("Accepted CoT event ({} bytes)", event.len());
                }
            }
            EventSource::FederationPeer => {
                // Pinned federation peers only trigger strictly channel-scoped
                // geofence evaluation and fail closed unless federation_scope
                // matches sender_id; unscoped local snapshots are never run.
                self.evaluate_geofences(source, sender_id, event);
            }
        }
    }

    fn evaluate_geofences(&self, source: EventSource, sender_id: &str, event: &[u8]) {
        let (Some(geofences), Some(devices)) = (self.stores.geofences(), self.stores.devices())
        else {
            return;
        };
        let channel_scope = self
            .federation_scope
            .as_ref()
            .filter(|(peer_id, _)| peer_id == sender_id)
            .map(|(_, ch)| ch.as_str());
        if source == EventSource::FederationPeer && channel_scope.is_none() {
            return;
        }
        match geofences.evaluate_identity(devices, sender_id, channel_scope, event, None) {
            Ok(breaches) if !breaches.is_empty() => {
                if let Some(broadcaster) = &self.broadcaster {
                    for triggered in &breaches {
                        if triggered.broadcast_cot {
                            let cot = crate::geofence::build_alert_cot(&triggered.breach);
                            broadcaster.publish_channel(
                                devices,
                                &triggered.breach.channel,
                                Arc::new(cot),
                            );
                        }
                    }
                }
                if let Some(map) = &self.map {
                    map.notify_change();
                }
            }
            Ok(_) => {}
            Err(_) => eprintln!("Geofence evaluation failed"),
        }
    }
}
