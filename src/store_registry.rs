//! Unified registry for optional SQLite stores and uniform health, status, and
//! Prometheus metric summaries.
//!
//! Concentrates store-presence checks, SQLite + WAL/SHM disk sizing, and
//! fail-closed summary queries in one place so `BrowserMap`, `MetricsRegistry`,
//! `EventSink`, and `server::ServeConfig` do not duplicate optional store field
//! lists or per-store query boilerplate.
use serde_json::{Value, json};
use std::{ffi::OsString, fs, path::Path, sync::Arc};

/// Failure returned by a configured SQLite store during a fail-closed admin
/// status or health query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoreUnavailable {
    /// Optional `audit_v1` event name to record with outcome `"unavailable"`.
    pub audit_event: Option<&'static str>,
    /// Sanitized operator-facing 503 error message (never includes host paths).
    pub message: &'static str,
}

/// One Prometheus store gauge pair (`rusty_tak_store_configured` /
/// `rusty_tak_store_items`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoreMetric {
    pub name: &'static str,
    pub configured: bool,
    pub items: u64,
}

/// Simple optional store count entry rendered in `/map/api/admin/status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimpleStoreCount {
    pub configured: bool,
    pub total: u64,
}

impl SimpleStoreCount {
    pub fn json(&self) -> Value {
        json!({
            "configured": self.configured,
            "total": self.total,
        })
    }
}

/// Video feed store summary rendered in `/map/api/admin/status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoStoreStatus {
    pub configured: bool,
    pub total: u64,
    pub active: u64,
}

impl VideoStoreStatus {
    pub fn json(&self) -> Value {
        json!({
            "configured": self.configured,
            "total": self.total,
            "active": self.active,
        })
    }
}

/// Track history store summary rendered in `/map/api/admin/status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryStoreStatus {
    pub configured: bool,
    pub total: u64,
    pub tracks: u64,
    pub retention_hours: Option<u32>,
}

impl HistoryStoreStatus {
    pub fn json(&self) -> Value {
        json!({
            "configured": self.configured,
            "total": self.total,
            "tracks": self.tracks,
            "retentionHours": self.retention_hours,
        })
    }
}

/// Optional store counts included under `counts` in `/map/api/admin/status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusSummary {
    pub missions: SimpleStoreCount,
    pub packages: SimpleStoreCount,
    pub profiles: SimpleStoreCount,
    pub plugins: SimpleStoreCount,
    pub videos: VideoStoreStatus,
    pub history: HistoryStoreStatus,
}

impl StatusSummary {
    /// Insert the optional store count summaries into the `/map/api/admin/status`
    /// `counts` JSON object.
    pub fn insert_into(&self, counts: &mut Value) {
        if let Some(obj) = counts.as_object_mut() {
            obj.insert("missions".into(), self.missions.json());
            obj.insert("packages".into(), self.packages.json());
            obj.insert("profiles".into(), self.profiles.json());
            obj.insert("plugins".into(), self.plugins.json());
            obj.insert("videos".into(), self.videos.json());
            obj.insert("history".into(), self.history.json());
        }
    }
}

/// Uniform per-store health record rendered under `stores` in
/// `/map/api/admin/health`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreHealth {
    pub configured: bool,
    pub size_bytes: Option<u64>,
    pub item_count: Option<u64>,
    pub active_count: Option<u64>,
    pub retention_hours: Option<u32>,
    pub max_age_secs: Option<u64>,
    pub shared_store: Option<&'static str>,
}

impl StoreHealth {
    /// Representation of an omitted optional store (`{ configured: false, ... }`).
    pub fn unconfigured() -> Self {
        Self {
            configured: false,
            size_bytes: None,
            item_count: None,
            active_count: None,
            retention_hours: None,
            max_age_secs: None,
            shared_store: None,
        }
    }

    /// Serialize to the exact `/map/api/admin/health` per-store JSON schema.
    pub fn json(&self) -> Value {
        json!({
            "configured": self.configured,
            "sizeBytes": self.size_bytes,
            "itemCount": self.item_count,
            "activeCount": self.active_count,
            "retentionHours": self.retention_hours,
            "maxAgeSecs": self.max_age_secs,
            "sharedStore": self.shared_store,
        })
    }
}

/// Complete `stores` summary rendered by `/map/api/admin/health`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HealthSummary {
    pub devices: StoreHealth,
    pub history: StoreHealth,
    pub videos: StoreHealth,
    pub emergencies: StoreHealth,
    pub geofences: StoreHealth,
    pub missions: StoreHealth,
    pub packages: StoreHealth,
    pub profiles: StoreHealth,
    pub plugins: StoreHealth,
}

impl HealthSummary {
    /// Serialize to the exact `stores` JSON object in `/map/api/admin/health`.
    pub fn json(&self) -> Value {
        json!({
            "devices": self.devices.json(),
            "history": self.history.json(),
            "videos": self.videos.json(),
            "emergencies": self.emergencies.json(),
            "geofences": self.geofences.json(),
            "missions": self.missions.json(),
            "packages": self.packages.json(),
            "profiles": self.profiles.json(),
            "plugins": self.plugins.json(),
        })
    }
}

/// Registry owning all optional SQLite store handles for a Rusty TAK server.
#[derive(Clone, Default)]
pub struct StoreRegistry {
    devices: Option<crate::device::Store>,
    points: Option<Arc<crate::shared_point::Points>>,
    missions: Option<crate::mission::Missions>,
    packages: Option<crate::package::Store>,
    profiles: Option<crate::profile::Store>,
    plugins: Option<crate::plugin::Store>,
    history: Option<crate::history::Store>,
    videos: Option<crate::video::Store>,
    emergencies: Option<Arc<crate::emergency::Store>>,
    geofences: Option<Arc<crate::geofence::Store>>,
    mbtiles: Option<Arc<crate::mbtiles::MbTiles>>,
}

impl StoreRegistry {
    /// Construct a registry seeded with the managed device/channel/enrollment store.
    pub fn from_devices(devices: crate::device::Store) -> Self {
        Self::default().with_devices(Some(devices))
    }

    pub fn with_devices(mut self, devices: Option<crate::device::Store>) -> Self {
        self.devices = devices;
        self
    }

    pub fn with_points(mut self, points: Option<Arc<crate::shared_point::Points>>) -> Self {
        self.points = points;
        self
    }

    pub fn with_missions(mut self, missions: Option<crate::mission::Missions>) -> Self {
        self.missions = missions;
        self
    }

    pub fn with_packages(mut self, packages: Option<crate::package::Store>) -> Self {
        self.packages = packages;
        self
    }

    pub fn with_profiles(mut self, profiles: Option<crate::profile::Store>) -> Self {
        self.profiles = profiles;
        self
    }

    pub fn with_plugins(mut self, plugins: Option<crate::plugin::Store>) -> Self {
        self.plugins = plugins;
        self
    }

    pub fn with_history(mut self, history: Option<crate::history::Store>) -> Self {
        self.history = history;
        self
    }

    pub fn with_videos(mut self, videos: Option<crate::video::Store>) -> Self {
        self.videos = videos;
        self
    }

    pub fn with_emergencies(mut self, emergencies: Option<Arc<crate::emergency::Store>>) -> Self {
        self.emergencies = emergencies;
        self
    }

    pub fn with_geofences(mut self, geofences: Option<Arc<crate::geofence::Store>>) -> Self {
        self.geofences = geofences;
        self
    }

    pub fn with_mbtiles(mut self, mbtiles: Option<Arc<crate::mbtiles::MbTiles>>) -> Self {
        self.mbtiles = mbtiles;
        self
    }

    pub fn devices(&self) -> Option<&crate::device::Store> {
        self.devices.as_ref()
    }

    pub fn points(&self) -> Option<&Arc<crate::shared_point::Points>> {
        self.points.as_ref()
    }

    pub fn missions(&self) -> Option<&crate::mission::Missions> {
        self.missions.as_ref()
    }

    pub fn packages(&self) -> Option<&crate::package::Store> {
        self.packages.as_ref()
    }

    pub fn profiles(&self) -> Option<&crate::profile::Store> {
        self.profiles.as_ref()
    }

    pub fn plugins(&self) -> Option<&crate::plugin::Store> {
        self.plugins.as_ref()
    }

    pub fn history(&self) -> Option<&crate::history::Store> {
        self.history.as_ref()
    }

    pub fn videos(&self) -> Option<&crate::video::Store> {
        self.videos.as_ref()
    }

    pub fn emergencies(&self) -> Option<&Arc<crate::emergency::Store>> {
        self.emergencies.as_ref()
    }

    pub fn geofences(&self) -> Option<&Arc<crate::geofence::Store>> {
        self.geofences.as_ref()
    }

    pub fn mbtiles(&self) -> Option<&Arc<crate::mbtiles::MbTiles>> {
        self.mbtiles.as_ref()
    }

    /// Collect Prometheus `rusty_tak_store_configured` and `rusty_tak_store_items`
    /// snapshots across all ten metric-tracked stores without touching the audit ring.
    pub fn prometheus_metrics(&self) -> [StoreMetric; 10] {
        [
            StoreMetric {
                name: "devices",
                configured: self.devices.is_some(),
                items: self
                    .devices
                    .as_ref()
                    .and_then(|s| s.count().ok())
                    .map_or(0, non_negative_u64),
            },
            StoreMetric {
                name: "points",
                configured: self.points.is_some(),
                items: self
                    .points
                    .as_ref()
                    .and_then(|s| s.active_count().ok())
                    .map_or(0, non_negative_u64),
            },
            StoreMetric {
                name: "history",
                configured: self.history.is_some(),
                items: self
                    .history
                    .as_ref()
                    .and_then(|s| s.status().ok())
                    .map_or(0, |s| s.record_count),
            },
            StoreMetric {
                name: "videos",
                configured: self.videos.is_some(),
                items: self
                    .videos
                    .as_ref()
                    .and_then(|s| s.status().ok())
                    .map_or(0, |s| s.total),
            },
            StoreMetric {
                name: "emergencies",
                configured: self.emergencies.is_some(),
                items: self
                    .emergencies
                    .as_ref()
                    .and_then(|s| s.status().ok())
                    .map_or(0, |(active, _)| active),
            },
            StoreMetric {
                name: "geofences",
                configured: self.geofences.is_some(),
                items: self
                    .geofences
                    .as_ref()
                    .and_then(|s| s.status().ok())
                    .map_or(0, |s| s.rule_count),
            },
            StoreMetric {
                name: "missions",
                configured: self.missions.is_some(),
                items: self
                    .missions
                    .as_ref()
                    .and_then(|s| s.count().ok())
                    .map_or(0, non_negative_u64),
            },
            StoreMetric {
                name: "packages",
                configured: self.packages.is_some(),
                items: self
                    .packages
                    .as_ref()
                    .and_then(|s| s.count().ok())
                    .map_or(0, non_negative_u64),
            },
            StoreMetric {
                name: "profiles",
                configured: self.profiles.is_some(),
                items: self
                    .profiles
                    .as_ref()
                    .and_then(|s| s.count().ok())
                    .map_or(0, non_negative_u64),
            },
            StoreMetric {
                name: "plugins",
                configured: self.plugins.is_some(),
                items: self
                    .plugins
                    .as_ref()
                    .and_then(|s| s.count().ok())
                    .map_or(0, non_negative_u64),
            },
        ]
    }

    /// Collect fail-closed optional store counts for `/map/api/admin/status`.
    pub fn status_counts(&self) -> Result<StatusSummary, StoreUnavailable> {
        let missions = simple_optional_count(self.missions.as_ref().map(|m| m.count()))?;
        let packages = simple_optional_count(self.packages.as_ref().map(|p| p.count()))?;
        let profiles = simple_optional_count(self.profiles.as_ref().map(|p| p.count()))?;
        let plugins = simple_optional_count(self.plugins.as_ref().map(|p| p.count()))?;
        let history = match &self.history {
            None => HistoryStoreStatus {
                configured: false,
                total: 0,
                tracks: 0,
                retention_hours: None,
            },
            Some(store) => {
                let summary = store.status().map_err(|_| StoreUnavailable {
                    audit_event: Some("history_store"),
                    message: "Track history store is temporarily unavailable.",
                })?;
                HistoryStoreStatus {
                    configured: true,
                    total: summary.record_count,
                    tracks: summary.track_count,
                    retention_hours: Some(summary.retention_hours),
                }
            }
        };
        let videos = match &self.videos {
            None => VideoStoreStatus {
                configured: false,
                total: 0,
                active: 0,
            },
            Some(store) => {
                let summary = store.status().map_err(|_| StoreUnavailable {
                    audit_event: Some("video_store"),
                    message: "Video feed store is temporarily unavailable.",
                })?;
                VideoStoreStatus {
                    configured: true,
                    total: summary.total,
                    active: summary.active,
                }
            }
        };
        Ok(StatusSummary {
            missions,
            packages,
            profiles,
            plugins,
            videos,
            history,
        })
    }

    /// Collect fail-closed per-store health and disk-byte summaries for
    /// `/map/api/admin/health`.
    pub fn health_summary(&self) -> Result<HealthSummary, StoreUnavailable> {
        let devices = match &self.devices {
            None => StoreHealth::unconfigured(),
            Some(store) => {
                let db = store.connect(false).map_err(|_| StoreUnavailable {
                    audit_event: None,
                    message: "Device store is temporarily unavailable.",
                })?;
                let (total_devices, enabled_devices) = (|| -> rusqlite::Result<(i64, i64)> {
                    let total: i64 =
                        db.query_row("SELECT COUNT(*) FROM devices", [], |r| r.get(0))?;
                    let enabled: i64 =
                        db.query_row("SELECT COUNT(*) FROM devices WHERE enabled = 1", [], |r| {
                            r.get(0)
                        })?;
                    Ok((total, enabled))
                })()
                .map_err(|_| StoreUnavailable {
                    audit_event: None,
                    message: "Device store is temporarily unavailable.",
                })?;
                StoreHealth {
                    configured: true,
                    size_bytes: sqlite_disk_bytes(store.path()),
                    item_count: Some(non_negative_u64(total_devices)),
                    active_count: Some(non_negative_u64(enabled_devices)),
                    retention_hours: None,
                    max_age_secs: None,
                    shared_store: None,
                }
            }
        };

        let history = match &self.history {
            None => StoreHealth::unconfigured(),
            Some(store) => {
                let summary = store.status().map_err(|_| StoreUnavailable {
                    audit_event: Some("history_store"),
                    message: "Track history store is temporarily unavailable.",
                })?;
                StoreHealth {
                    configured: true,
                    size_bytes: sqlite_disk_bytes(store.path()),
                    item_count: Some(summary.record_count),
                    active_count: Some(summary.track_count),
                    retention_hours: Some(summary.retention_hours),
                    max_age_secs: None,
                    shared_store: None,
                }
            }
        };

        let videos = match &self.videos {
            None => StoreHealth::unconfigured(),
            Some(store) => {
                let summary = store.status().map_err(|_| StoreUnavailable {
                    audit_event: Some("video_store"),
                    message: "Video feed store is temporarily unavailable.",
                })?;
                StoreHealth {
                    configured: true,
                    size_bytes: sqlite_disk_bytes(store.path()),
                    item_count: Some(summary.total),
                    active_count: Some(summary.active),
                    retention_hours: None,
                    max_age_secs: None,
                    shared_store: None,
                }
            }
        };

        let emergencies = match &self.emergencies {
            None => StoreHealth::unconfigured(),
            Some(store) => {
                let (active_count, max_age_secs) =
                    store.status().map_err(|_| StoreUnavailable {
                        audit_event: Some("emergency_store"),
                        message: "Emergency alert store is temporarily unavailable.",
                    })?;
                StoreHealth {
                    configured: true,
                    size_bytes: sqlite_disk_bytes(store.path()),
                    item_count: Some(active_count),
                    active_count: Some(active_count),
                    retention_hours: None,
                    max_age_secs: Some(max_age_secs),
                    shared_store: None,
                }
            }
        };

        let geofences = match &self.geofences {
            None => StoreHealth::unconfigured(),
            Some(store) => {
                let summary = store.status().map_err(|_| StoreUnavailable {
                    audit_event: Some("geofence_store"),
                    message: "Geofence store is temporarily unavailable.",
                })?;
                StoreHealth {
                    configured: true,
                    size_bytes: sqlite_disk_bytes(store.path()),
                    item_count: Some(summary.rule_count),
                    active_count: Some(summary.breach_count),
                    retention_hours: None,
                    max_age_secs: None,
                    shared_store: None,
                }
            }
        };

        let missions = match &self.missions {
            None => StoreHealth::unconfigured(),
            Some(store) => {
                let total = store.count().map_err(|_| StoreUnavailable {
                    audit_event: None,
                    message: "Mission store is temporarily unavailable.",
                })?;
                StoreHealth {
                    configured: true,
                    size_bytes: None,
                    item_count: Some(non_negative_u64(total)),
                    active_count: None,
                    retention_hours: None,
                    max_age_secs: None,
                    shared_store: Some("devices"),
                }
            }
        };

        let packages = match &self.packages {
            None => StoreHealth::unconfigured(),
            Some(store) => {
                let total = store.count().map_err(|_| StoreUnavailable {
                    audit_event: None,
                    message: "Data package store is temporarily unavailable.",
                })?;
                StoreHealth {
                    configured: true,
                    size_bytes: sqlite_disk_bytes(store.path()),
                    item_count: Some(non_negative_u64(total)),
                    active_count: None,
                    retention_hours: None,
                    max_age_secs: None,
                    shared_store: None,
                }
            }
        };

        let profiles = match &self.profiles {
            None => StoreHealth::unconfigured(),
            Some(store) => {
                let total = store.count().map_err(|_| StoreUnavailable {
                    audit_event: None,
                    message: "Device profile store is temporarily unavailable.",
                })?;
                StoreHealth {
                    configured: true,
                    size_bytes: sqlite_disk_bytes(store.path()),
                    item_count: Some(non_negative_u64(total)),
                    active_count: None,
                    retention_hours: None,
                    max_age_secs: None,
                    shared_store: None,
                }
            }
        };

        let plugins = match &self.plugins {
            None => StoreHealth::unconfigured(),
            Some(store) => {
                let total = store.count().map_err(|_| StoreUnavailable {
                    audit_event: None,
                    message: "Plugin store is temporarily unavailable.",
                })?;
                StoreHealth {
                    configured: true,
                    size_bytes: sqlite_disk_bytes(store.path()),
                    item_count: Some(non_negative_u64(total)),
                    active_count: None,
                    retention_hours: None,
                    max_age_secs: None,
                    shared_store: None,
                }
            }
        };

        Ok(HealthSummary {
            devices,
            history,
            videos,
            emergencies,
            geofences,
            missions,
            packages,
            profiles,
            plugins,
        })
    }
}

fn non_negative_u64(n: i64) -> u64 {
    u64::try_from(n).unwrap_or(0)
}

fn simple_optional_count(
    result: Option<std::io::Result<i64>>,
) -> Result<SimpleStoreCount, StoreUnavailable> {
    match result {
        None => Ok(SimpleStoreCount {
            configured: false,
            total: 0,
        }),
        Some(Ok(total)) => Ok(SimpleStoreCount {
            configured: true,
            total: non_negative_u64(total),
        }),
        Some(Err(_)) => Err(StoreUnavailable {
            audit_event: None,
            message: "Optional store is temporarily unavailable.",
        }),
    }
}

/// Sum on-disk sizes of a SQLite database file and any adjacent `-wal` / `-shm`
/// files without ever returning host filesystem paths.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_registry_reports_all_stores_unconfigured() {
        let registry = StoreRegistry::default();
        let metrics = registry.prometheus_metrics();
        assert_eq!(metrics.len(), 10);
        for metric in metrics {
            assert!(
                !metric.configured,
                "store {} must be unconfigured",
                metric.name
            );
            assert_eq!(metric.items, 0, "store {} items must be 0", metric.name);
        }

        let status = registry.status_counts().unwrap();
        assert!(!status.missions.configured);
        assert!(!status.packages.configured);
        assert!(!status.profiles.configured);
        assert!(!status.plugins.configured);
        assert!(!status.videos.configured);
        assert!(!status.history.configured);
        assert_eq!(status.history.retention_hours, None);

        let health = registry.health_summary().unwrap();
        let json = health.json();
        for name in [
            "devices",
            "history",
            "videos",
            "emergencies",
            "geofences",
            "missions",
            "packages",
            "profiles",
            "plugins",
        ] {
            assert_eq!(json[name]["configured"], false, "{name}");
            assert!(json[name]["sizeBytes"].is_null(), "{name}");
            assert!(json[name]["itemCount"].is_null(), "{name}");
            assert!(json[name]["activeCount"].is_null(), "{name}");
            assert!(json[name]["retentionHours"].is_null(), "{name}");
            assert!(json[name]["maxAgeSecs"].is_null(), "{name}");
            assert!(json[name]["sharedStore"].is_null(), "{name}");
        }
    }

    #[test]
    fn configured_registry_reports_accurate_counts_health_and_fail_closed_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let devices = crate::device::Store::init(&dir.path().join("devices.sqlite")).unwrap();
        let cert = rcgen::generate_simple_self_signed(vec!["unit-1.local".into()]).unwrap();
        let cert_path = dir.path().join("unit-1.pem");
        fs::write(&cert_path, cert.cert.pem()).unwrap();
        devices.create(&cert_path).unwrap();
        let history =
            crate::history::Store::open_or_init(&dir.path().join("history.sqlite"), Some(24))
                .unwrap();
        let videos = crate::video::Store::open_or_init(&dir.path().join("videos.sqlite")).unwrap();
        let emergencies = Arc::new(
            crate::emergency::Store::open_or_init(
                &dir.path().join("emergencies.sqlite"),
                Some(3600),
            )
            .unwrap(),
        );
        let geofences = Arc::new(
            crate::geofence::Store::open_or_init(&dir.path().join("geofences.sqlite")).unwrap(),
        );
        let missions = crate::mission::Missions::init(devices.clone()).unwrap();
        let packages = crate::package::Store::init(&dir.path().join("packages.sqlite")).unwrap();
        let profiles = crate::profile::Store::init(&dir.path().join("profiles.sqlite")).unwrap();
        let plugins = crate::plugin::Store::init(&dir.path().join("plugins.sqlite")).unwrap();
        let points_path = dir.path().join("points.sqlite");
        crate::shared_point::Points::init(&points_path).unwrap();
        let points =
            Arc::new(crate::shared_point::Points::open(&points_path, devices.clone()).unwrap());

        let registry = StoreRegistry::from_devices(devices)
            .with_points(Some(points))
            .with_history(Some(history))
            .with_videos(Some(videos))
            .with_emergencies(Some(emergencies))
            .with_geofences(Some(geofences))
            .with_missions(Some(missions))
            .with_packages(Some(packages))
            .with_profiles(Some(profiles))
            .with_plugins(Some(plugins));

        let metrics = registry.prometheus_metrics();
        assert!(metrics.iter().all(|m| m.configured));
        assert_eq!(
            metrics[0],
            StoreMetric {
                name: "devices",
                configured: true,
                items: 1,
            }
        );

        let status = registry.status_counts().unwrap();
        assert!(status.missions.configured);
        assert!(status.packages.configured);
        assert!(status.profiles.configured);
        assert!(status.plugins.configured);
        assert!(status.videos.configured);
        assert!(status.history.configured);
        assert_eq!(status.history.retention_hours, Some(24));

        let mut counts = json!({});
        status.insert_into(&mut counts);
        assert_eq!(counts["history"]["retentionHours"], 24);
        assert_eq!(counts["videos"]["configured"], true);
        assert_eq!(counts["missions"]["configured"], true);

        let health = registry.health_summary().unwrap();
        assert!(health.devices.configured);
        assert_eq!(health.devices.item_count, Some(1));
        assert_eq!(health.devices.active_count, Some(1));
        assert!(health.devices.size_bytes.unwrap_or(0) > 0);
        assert_eq!(health.history.retention_hours, Some(24));
        assert_eq!(health.emergencies.max_age_secs, Some(3600));
        assert_eq!(health.missions.shared_store, Some("devices"));
        assert_eq!(health.missions.size_bytes, None);

        // Runtime corruption of history store fails closed with history_store audit tag
        fs::write(dir.path().join("history.sqlite"), b"corrupt-sqlite").unwrap();
        let err = registry.status_counts().unwrap_err();
        assert_eq!(err.audit_event, Some("history_store"));
        let health_err = registry.health_summary().unwrap_err();
        assert_eq!(health_err.audit_event, Some("history_store"));

        // Prometheus metrics scrape never panics or fails on store corruption (reports 0 items)
        let degraded = registry.prometheus_metrics();
        let hist_metric = degraded.iter().find(|m| m.name == "history").unwrap();
        assert!(hist_metric.configured);
        assert_eq!(hist_metric.items, 0);
    }

    #[test]
    fn health_summary_reports_per_store_audit_events_on_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let videos = crate::video::Store::open_or_init(&dir.path().join("videos.sqlite")).unwrap();
        let emergencies = Arc::new(
            crate::emergency::Store::open_or_init(
                &dir.path().join("emergencies.sqlite"),
                Some(600),
            )
            .unwrap(),
        );
        let geofences = Arc::new(
            crate::geofence::Store::open_or_init(&dir.path().join("geofences.sqlite")).unwrap(),
        );

        let video_reg = StoreRegistry::default().with_videos(Some(videos));
        fs::write(dir.path().join("videos.sqlite"), b"corrupt").unwrap();
        assert_eq!(
            video_reg.health_summary().unwrap_err().audit_event,
            Some("video_store")
        );
        assert_eq!(
            video_reg.status_counts().unwrap_err().audit_event,
            Some("video_store")
        );

        let em_reg = StoreRegistry::default().with_emergencies(Some(emergencies));
        fs::write(dir.path().join("emergencies.sqlite"), b"corrupt").unwrap();
        assert_eq!(
            em_reg.health_summary().unwrap_err().audit_event,
            Some("emergency_store")
        );

        let geo_reg = StoreRegistry::default().with_geofences(Some(geofences));
        fs::write(dir.path().join("geofences.sqlite"), b"corrupt").unwrap();
        assert_eq!(
            geo_reg.health_summary().unwrap_err().audit_event,
            Some("geofence_store")
        );
    }
}
