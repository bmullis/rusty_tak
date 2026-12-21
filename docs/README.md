# Documentation

Documentation for operating, developing, and verifying Rusty TAK.

## Operator Guides

- [Deployment guide](deployment.md) — Prebuilt GitHub Release binaries (`SHA256SUMS`), multi-stage Docker image (`ghcr.io/bmullis/rusty_tak`), loopback-bound `compose.yml`, and readiness health checks.
- [Rusty TAK CLI and MCP](local-cli.md) — Local `./tak` launcher, isolated workspaces, JSON output, and stdio MCP integration.
- [Local device authorization](device-access.md) — SQLite device store setup, client certificate registration, disablement, and admin roles.
- [Local directional channels](channels.md) — Creating channels and assigning directional send/receive (`IN`/`OUT`) grants.
- [Loopback-only UDP CoT ingest](udp-ingest.md) — Opt-in loopback UDP sensor bridge bound to a device identity with per-datagram fail-closed channel authorization.
- [CoT track history & KML/GeoJSON export](track-history.md) — Opt-in SQLite WAL track history (`--history-store`), persisted retention, channel-scoped `/map/api/history` export, and CLI export/prune.
- [Channel-scoped video feed catalog (`/Marti/vcm`)](video-feeds.md) — Opt-in SQLite WAL video feed catalog (`--video-store`), mTLS `/Marti/vcm` ATAK discovery with directional channel isolation, Admin Console management, and CLI subcommands.
- [Persistent active emergency alerts](emergencies.md) — Opt-in SQLite WAL emergency persistence (`--emergency-store`, `--emergency-max-age-secs`), late-joiner mTLS replay, channel-scoped cancellation, `/map/api/emergencies`, and accessible browser map alert banner.
- [Channel-scoped geofencing & alert rules](geofences.md) — Opt-in SQLite WAL polygon geofence rules (`--geofence-store`), real-time point-in-polygon evaluation across mTLS XML/TAK v1/UDP ingest, SSE breach banners with acknowledgement, optional channel-scoped TAK `b-a-g` CoT alert broadcasts, and RT-17 backup support.
- [Operator Admin Console](browser-admin.md) — Integrated `Map | Admin` browser console (`@effect/ui`) with mTLS authentication and SQLite admin roles.
- [Authenticated browser map](../tools/browser-map/README.md) — Running the live browser map with your own devices, offline basemaps, and shared objects.
- [Certificate enrollment and renewal](enrollment.md) — Marti-compatible CSR signing, renewal, and one-time enrollment grants.
- [Missions](missions.md) — Mission creation, subscriptions, channel binding, and reconnect change sync.
- [Data packages](data-packages.md) — Content-addressed ZIP package upload, search, and authorized download.
- [ATAK plugin catalog](plugin-catalog.md) — Hosting channel-scoped ATAK plugin APKs and compatibility metadata.
- [Local durable state recovery](state-recovery.md) — Backing up and restoring SQLite stores and runtime state.
- [Local release rehearsal](local-release.md) — Rehearsing reproducible local builds and verification checks.
- [Rust client examples](../examples/) — Minimal mTLS CoT sender (`cargo run --locked --example cot_sender -- ...`) and receiver (`cargo run --locked --example cot_listener -- ...`) supporting XML and `--tak-v1` protobuf.

## Architecture & Design

- [ADR-0001: Browser map workspace](adr/0001-browser-map-workspace.md) — Map workspace layout, command bar, and resource inspector architecture.
- [ADR-0002: Operator Admin Console](adr/0002-operator-admin-console.md) — Integrated `Map | Admin` workspace, SQLite `admin_roles`, and `/map/api/admin/*` API surface.
- [ADR-0003: TOC COP and exercise admin roadmap](adr/0003-toc-cop-and-exercise-admin-roadmap.md) — Dual-persona TOC/S6 roadmap (`RT-36`–`RT-39`), zero-dependency `renderCotSymbol()` symbology seam, and Field Atlas security invariants.
- [ADR-0004: v0.3.0 DDIL, real-time, and C2 roadmap](adr/0004-v030-ddil-realtime-and-c2-roadmap.md) — Zero-dependency `v0.3.0` roadmap (`RT-40`–`RT-43`): built-in `.mbtiles` offline tiles & native ARM64 release builds, SSE push & loopback Prometheus metrics, tactical Watchlist & CoT telemetry, and channel-scoped geofencing.
- [Browser design system](browser-map-design-system.md) — Field atlas low-light palette, square-corner tokens, typography, and dark basemap rules.
- [Browser map milestones](browser-map-plan.md) — Milestone plan for team overview, shared points, and shared geometry objects.
- [Repository CI](ci.md) — Continuous integration jobs, pinned toolchains, and frozen dependency verification.

## Interoperability & Governance

- [Server parity](parity.md) — Tested TAK client versions (ATAK-CIV `5.5.1.8`), reference server comparisons, and protocol evidence.
- [Government requirements](government.md) — Deferred federal baseline scoping (NIST SP 800-53/800-171, FIPS 140-3) and engineering evidence boundaries.
- [Delivery roadmap](roadmap.md) — Milestone progression and current project priorities.
- [Local backlog](backlog.md) — Active task tracker with observable completion criteria.
- [Local OpenTAKServer reference](reference-server.md) — Disposable local OpenTAKServer reference setup for side-by-side protocol checks.
