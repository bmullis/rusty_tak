# Add DDIL offline basemaps, real-time push, observability, and tactical C2 rules for v0.3.0

[ADR-0001](0001-browser-map-workspace.md), [ADR-0002](0002-operator-admin-console.md), and [ADR-0003](0003-toc-cop-and-exercise-admin-roadmap.md) delivered the single-canvas Field Atlas browser map, the integrated `Map | Admin` Operator Admin Console, and the `v0.2.0` TOC/S6 exercise workflows. As Rusty TAK moves toward disconnected, intermittent, and limited-bandwidth (DDIL) field deployments and unattended TOC watch floors in `v0.3.0`, four operational gaps remain:

1. **Air-gapped map tile delivery and release velocity**: Offline map workflows currently require an external tile directory or remote tile URL rather than serving standard single-file `.mbtiles` archives directly over the existing mTLS map listener, and multi-arch GHCR container builds rely on slow QEMU emulation for `linux/arm64`.
2. **Sub-second situational awareness and standard telemetry scraping**: The browser map polls `/map/api/tracks` on a fixed timer rather than receiving push updates when CoT traffic arrives, and operations teams lack an opt-in Prometheus text endpoint for external alerting and dashboards.
3. **Unit readiness telemetry and TOC exception monitoring**: Track payloads omit CoT `<track speed course>` and `<status battery>` telemetry, forcing watch officers to scan the full track list manually for moving headings, low-battery radios, overdue units, and distance/bearing from the TOC.
4. **Automated perimeter monitoring**: Operators have no server-side, channel-scoped geofence engine to detect and audit polygon entry or exit breaches in real time.

## Zero new Cargo or npm dependencies

All four `v0.3.0` waves are designed to ship with **zero new Cargo or npm dependencies**, reusing the locked runtime already vetted in `v0.2.0`:

- **SQLite (`rusqlite` bundled)**: Read-only `.mbtiles` tile lookups (with TMS-to-XYZ row flipping and `metadata` table parsing) and the opt-in WAL `--geofence-store` persistence layer.
- **Async HTTP & broadcast (`tokio`, `http`, `httparse`, `serde_json`, `time`)**: Authenticated Server-Sent Events (`GET /map/api/events`), loopback-only Prometheus text exposition (`--metrics-bind <LOOPBACK:PORT>`), and real-time geofence breach fan-out.
- **CoT XML & TAK v1 (`roxmltree`, `quick-xml`, `prost`)**: Extracting `<track speed course>` and `<status battery>` attributes and emitting optional channel-scoped CoT geofence alert events.
- **Browser map (`@effect/ui`, MapLibre GL, pure TypeScript)**: Heading indicators, Inspector telemetry, pinned TOC Watchlist using the existing WGS84/geodesic math in [`mgrs.ts`](../../tools/browser-map/mgrs.ts), EventSource with automatic polling fallback, and geofence authoring/breach banners under [tokens.css](../../tools/browser-map/tokens.css).

## Preserved Field Atlas and security invariants

Every wave in `v0.3.0` preserves Rusty TAK's established transport, authorization, and UI guarantees:

- **Mandatory mTLS and directional channels**: Every browser map, tile, SSE, and geofence API request authenticates over mTLS. Read paths (including SSE streams, telemetry, and geofence breaches) strictly filter by the caller's live `receive` (`OUT`) grants; write paths and optional CoT alert broadcasts require an active `send` (`IN`) grant (or CLI-granted `admin_roles` for admin operations).
- **Immediate revocation and fail-closed stores**: SSE streams tear down immediately when a device is disabled, revoked, or loses channel access. Missing, unreadable, or corrupt `.mbtiles` or `--geofence-store` databases fail closed (`503` at runtime or startup refusal) without leaking metadata across channels.
- **Loopback-only operational surfaces**: `--metrics-bind <LOOPBACK:PORT>` rejects non-loopback addresses at startup (matching `--health-bind` and `--udp-ingest`) and omits device fingerprints, callsigns, coordinates, and secrets from Prometheus output.
- **Mutation and transport hardening**: All browser-map and geofence write endpoints enforce same-origin `Origin`, `Content-Type: application/json`, strict unknown-field rejection, `Cache-Control: no-store`, and the workspace Content Security Policy (CSP).
- **Sanitized auditing and ring-buffer hygiene**: Tile, SSE lifecycle, geofence CRUD, and breach events emit sanitized `audit_v1` records with zero secrets, PEM certificates, bearer tokens, or raw CoT payloads, while periodic read-only scrapes never evict the 500-entry in-memory audit ring.
- **Field Atlas low-light UI**: Square-corner surfaces and controls from [browser-map-design-system.md](../browser-map-design-system.md), accessible contrast ratios, tabular numerals for telemetry/range/bearing/timestamps, `44 px` minimum handheld targets, and visible keyboard focus rings.

## Staged delivery roadmap

1. **Wave 1 — [RT-40 · Built-in `.mbtiles` offline tile server and native ARM64 release builds](../tickets/40-mbtiles-offline-basemap-and-native-arm64-release.md)**: Add opt-in `--map-mbtiles <PATH>` read-only SQLite tile serving via existing `rusqlite` over the authenticated mTLS `/map/tiles/{z}/{x}/{y}` route (with TMS→XYZ `y` flip, raster/vector content-type and gzip handling, and `/map/tiles/metadata.json` bounds/attribution) and replace QEMU emulation in `.github/workflows/release.yml` with native `ubuntu-24.04` + `ubuntu-24.04-arm` image builds merged into a multi-arch GHCR manifest.
2. **Wave 2 — [RT-41 · Real-time SSE push and loopback Prometheus metrics](../tickets/41-realtime-sse-push-and-prometheus-metrics.md)**: Add authenticated `GET /map/api/events` Server-Sent Events with strict per-viewer `receive` (`OUT`) channel filtering, immediate stream teardown on device disable/revocation, and automatic frontend polling fallback, plus opt-in loopback-only `--metrics-bind <LOOPBACK:PORT>` serving `GET /metrics` in Prometheus text exposition format.
3. **Wave 3 — [RT-42 · Tactical Watchlist and CoT telemetry](../tickets/42-tactical-watchlist-and-cot-telemetry.md)**: Surface CoT `<track speed course>` and `<status battery>` telemetry in `/map/api/tracks`, render map heading indicators and Inspector telemetry readouts, and add a pinned TOC **Watchlist** with a configurable TOC anchor point, live geodesic range/bearing, low-battery warnings, and stale-overdue cues.
4. **Wave 4 — [RT-43 · Channel-scoped geofencing and alert rules engine](../tickets/43-channel-scoped-geofencing-and-alert-rules.md)**: Add opt-in `--geofence-store <PATH>` SQLite WAL channel-scoped polygon entry/exit rules filtered by CoT affiliation, real-time point-in-polygon evaluation on authorized tracks, TOC breach banners with acknowledge and breach history, optional channel-scoped TAK CoT alert broadcasts, and `RT-17` backup/restore integration.
