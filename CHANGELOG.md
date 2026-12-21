# Changelog

All notable changes to Rusty TAK are documented in this file.

## [0.3.0] - 2026-12-21

### Added
- **Built-in `.mbtiles` offline tile server & native ARM64 release builds (`RT-40`):** Read-only single-file SQLite `.mbtiles` basemap serving (`--map-mbtiles`) over the authenticated mTLS browser map listener, plus parallel native `ubuntu-24.04` and `ubuntu-24.04-arm` multi-arch OCI container builds and ARM64 release archives.
- **Real-time SSE push & loopback Prometheus `/metrics` (`RT-41`):** Authenticated, channel-scoped `/map/api/events` Server-Sent Events stream for live browser map updates (with clean `SIGTERM` drain, overflow handling, and polling fallback) and a strictly loopback-only `--metrics-bind` Prometheus `/metrics` endpoint exporting aggregate readiness, session, delivery, SSE, UDP ingest, federation, and store counters without exposing peer identifiers or coordinates.
- **CoT track/status telemetry, heading indicators & TOC Watchlist (`RT-42`):** Parsed CoT `<track>` (speed, course) and `<status>` (battery) telemetry in the browser map and Track Inspector, directional heading indicators for moving tracks, and a TOC Watchlist & TOC Anchor for monitoring priority tracks with distance and bearing readouts.
- **Channel-scoped geofencing & alert rules engine (`RT-43`):** Opt-in SQLite WAL polygon geofence store (`--geofence-store`) evaluating live mTLS XML, TAK Protocol v1, and loopback UDP tracks by channel and CoT affiliation, pushing live acknowledgeable breach banners over SSE, optionally broadcasting channel-scoped TAK `b-a-g` CoT alerts, and providing fail-closed browser map/Admin Console and CLI management.

### Changed
- **Architecture & documentation (`ADR-0004`):** Recorded the v0.3.0 DDIL offline basemaps, real-time push, observability, and tactical C2 rules architecture decision (`ADR-0004`) and refreshed dark-mode browser map and Operator Admin Console screenshots in `README.md`.

## [0.2.0] - 2026-12-20

### Added
- **Docker, Compose & prebuilt releases (`RT-32`):** Multi-stage OCI `Dockerfile`, Docker Compose stack (`compose.yml`), loopback `/readyz` readiness probe, and GitHub Release workflow publishing checksummed archives (`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`).
- **CoT track history & KML/GeoJSON export (`RT-33`):** Opt-in SQLite WAL track history store (`--history-store`, `--history-retention-hours`) with bounded retention, channel-scoped `/map/api/history` KML/GeoJSON/JSON export, Admin Console summary/prune controls, and CLI export/prune subcommands.
- **Channel-scoped video feed catalog (`RT-34`):** Opt-in SQLite WAL video store (`--video-store`) serving ATAK-compatible `/Marti/vcm` XML over mTLS with directional channel isolation, URL/credential validation, Admin Console CRUD, and CLI subcommands.
- **Persistent active emergency alerts (`RT-35`):** Opt-in SQLite WAL emergency store (`--emergency-store`, `--emergency-max-age-secs`) persisting active `<emergency>` CoT alerts across restarts, replaying to late-joining authorized mTLS clients, enforcing channel-scoped cancellation, and displaying an accessible alert banner in the browser map.
- **TOC Tactical COP & MIL-STD-2525D/E symbology (`RT-36`, `RT-38`, `RT-39`):** Integrated `@mil-std-icons/core` into `CotSymbolRenderer` (low-light theme with safe DOM construction), plus MGRS coordinates, distance/bearing ruler, range rings, Zulu clock, affiliation/status filters, Big Board mode, breadcrumb trails, AAR playback, channel GeoChat, Map Video Feeds drawer, and Admin Federation & Ingest Health view.
- **S6 Exercise Admin operations (`RT-37`):** Live session roster with force-disconnect, atomic bulk device grants and status updates (with self-disable rollback protection), channel templates, batch enrollment with ATAK onboarding ZIP generation, certificate/enrollment expiry radar, and JSONL/CSV `audit_v1` export.

### Removed
- Removed the legacy standalone `src/admin` listener in favor of the integrated `Map | Admin` Operator Admin Console.

### Fixed
- Synchronized access to the shared in-memory `audit` ring buffer across integration tests in `tests/s6_admin.rs` to eliminate intermittent parallel-test CI flakes.

## [0.1.0] - 2026-12-16

- Initial `crates.io` and `docs.rs` release of Rusty TAK: mTLS CoT XML & TAK Protocol v1 relay, directional SQLite channels, certificate enrollment & renewal, optional LDAP admission, Missions & Data Sync, Data Packages, Device Profiles, ATAK Plugin catalog, Federation v2, loopback UDP CoT ingest, low-light browser map & Operator Admin Console, local `./tak` CLI, and stdio MCP server.
