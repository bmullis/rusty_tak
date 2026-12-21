# RT-42 · Tactical Watchlist and CoT telemetry

Deliver Wave 3 of [ADR-0004](../adr/0004-v030-ddil-realtime-and-c2-roadmap.md) so TOC watch officers can read CoT speed, course, and battery telemetry directly on the map and in the Inspector, and pin priority units into a live TOC **Watchlist** anchored to a configurable TOC reference point—with zero new Cargo or npm dependencies.

**Owner label** `ready-for-agent`
**Blocked by** [RT-36](36-toc-tactical-cop-essentials.md), [RT-41](41-realtime-sse-push-and-prometheus-metrics.md), and [ADR-0004](../adr/0004-v030-ddil-realtime-and-c2-roadmap.md)
**External prerequisite** None for automated verification; live Pixel 9 ATAK-CIV `5.5.1.8` QA is owned by the coordinator.

## Acceptance

- [x] Parse CoT `<track speed="..." course="..."/>` and `<status battery="..."/>` from inbound XML and TAK Protocol v1 messages (validating finite bounds and ignoring malformed attributes safely) and expose optional `speedMps`, `courseDeg`, and `batteryPct` fields per authorized track in `/map/api/tracks` and `GET /map/api/events` SSE payloads without relaxing `receive` (`OUT`) channel filtering.
- [x] Render crisp, low-light heading indicators on moving map track markers when valid course and non-zero speed are present, preserving MIL-STD-2525D/E and fallback `renderCotSymbol()` legibility and clean marker lifecycle.
- [x] Display tabular telemetry readouts in the Track Inspector: speed (m/s and km/h or kt), course (true degrees and `6400` NATO mils), and battery percentage with an accessible low-battery warning badge when below threshold (default `<= 20%`), omitting absent telemetry cleanly.
- [x] Add a pinned **TOC Watchlist** panel/tab in the browser map rail with a configurable **TOC Anchor Point** (set from map click, selected unit, or MGRS/Lat-Lon input), showing each pinned unit's live geodesic range and bearing from the TOC anchor (reusing [`mgrs.ts`](../../tools/browser-map/mgrs.ts)), battery warning state, and stale/overdue cue in Field Atlas square-corner low-light styling with `44 px` handheld targets and tabular numerals.
- [x] Ensure pinned Watchlist entries immediately respect channel revocation and COP visibility (never retaining or displaying tracks after a viewer loses `receive` authorization).
- [ ] Cover CoT telemetry parsing (XML and TAK v1, valid and malformed values) and channel-filtered `/map/api/tracks` + SSE serialization in Rust integration tests (`tests/telemetry.rs`), add pure-TS unit tests for telemetry formatting and watchlist range/bearing calculations in [`cop.test.ts`](../../tools/browser-map/cop.test.ts), verify heading indicators, Inspector telemetry, TOC anchor placement, and Watchlist low-battery/overdue cues in Playwright Chrome E2E (`tools/browser-map/check_watchlist.py`) across desktop (`1280×800`) and handheld (`390×844`) viewports with 0 console errors using synthetic fixtures, add zero new Cargo or npm dependencies, pass `cargo fmt --all --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked`. Remaining: coordinator live Pixel 9 ATAK-CIV `5.5.1.8` QA.
