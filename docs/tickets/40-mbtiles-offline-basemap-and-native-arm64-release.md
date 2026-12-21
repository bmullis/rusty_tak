# RT-40 · Built-in `.mbtiles` offline tile server and native ARM64 release builds

Deliver Wave 1 of [ADR-0004](../adr/0004-v030-ddil-realtime-and-c2-roadmap.md) so DDIL and air-gapped deployments can serve single-file `.mbtiles` basemaps directly from `rusty-tak` over the existing mTLS map listener—with zero new Cargo or npm dependencies—and so `v*` container releases build natively on `amd64` and `arm64` runners instead of slow QEMU emulation.

**Owner label** `ready-for-agent`
**Blocked by** `RT-28e` ([browser map verification](../evidence/rt-28e-browser-map.md)), [RT-32](32-docker-and-release-binaries.md), and [ADR-0004](../adr/0004-v030-ddil-realtime-and-c2-roadmap.md)
**External prerequisite** None for local `.mbtiles` server tests, Playwright Chrome E2E, and workflow validation; publishing native multi-arch GHCR manifests runs on a maintainer `v*` tag push with GitHub Actions `packages: write` permission.

## Acceptance

- [ ] Add opt-in `--map-mbtiles <PATH>` using the existing bundled `rusqlite` crate in read-only mode (`SQLITE_OPEN_READ_ONLY` / immutable-safe handling), validating the `metadata` and `tiles` tables at startup and failing closed if the file is missing, unreadable, or corrupt.
- [ ] Serve tiles over the existing mTLS map listener at `GET /map/tiles/{z}/{x}/{y}` (with TMS-to-XYZ row flip `tms_y = (1 << z) - 1 - y`), returning accurate `Content-Type` (PNG, JPEG, WebP, or `application/vnd.mapbox-vector-tile` with `Content-Encoding: gzip` when detected), bounded zoom/coordinate validation, `404` on missing tiles, and `Cache-Control: private, max-age=300` (no unauthenticated access and no cross-origin leakage).
- [ ] Expose authenticated tile metadata (bounds, center, minzoom, maxzoom, format, attribution) so the browser map Layers switcher automatically offers the configured offline `.mbtiles` basemap with proper bounds/attribution and falls back cleanly when `--map-mbtiles` is omitted.
- [ ] Emit sanitized `audit_v1` records for `.mbtiles` configuration/failure states without logging host filesystem paths or flooding the 500-entry in-memory audit ring on tile fetches.
- [ ] Replace QEMU emulation in [`.github/workflows/release.yml`](../../.github/workflows/release.yml) with parallel native `ubuntu-24.04` (`linux/amd64`) and `ubuntu-24.04-arm` (`linux/arm64`) Docker image builds pushed by digest and merged into a single multi-arch GHCR manifest (`ghcr.io/bmullis/rusty_tak`), keeping all GitHub Actions SHA-pinned and updating [`docs/deployment.md`](../deployment.md) and [`tools/browser-map/README.md`](../../tools/browser-map/README.md).
- [ ] Cover `.mbtiles` TMS→XYZ flipping, raster/vector headers, fail-closed startup/runtime errors, and mTLS enforcement in Rust integration tests using synthetic fixtures, verify offline `.mbtiles` basemap rendering in Playwright Chrome E2E across desktop (`1280×800`) and handheld (`390×844`) viewports with 0 console errors, add zero new Cargo or npm dependencies, and pass `cargo fmt --all --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked`.
