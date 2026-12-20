# RT-39 · TOC video feed drawer and Admin federation/ingest health

Deliver Wave 4 of [ADR-0003](../adr/0003-toc-cop-and-exercise-admin-roadmap.md) so TOC operators can access authorized channel video feeds directly from the browser map workspace and S6 administrators can inspect live federation peer status, loopback UDP ingest counters, and optional store retention/size health from the Operator Admin Console.

**Owner label** `ready-for-agent`
**Blocked by** [RT-10](10-enforce-directional-channel-membership.md), [RT-16](16-expose-readiness-and-resource-counts.md), [RT-27](27-relay-between-authorized-federation-peers.md), [RT-31](31-udp-cot-ingest-bridge.md), [RT-34](34-channel-scoped-video-feed-catalog.md), [RT-36](36-toc-tactical-cop-essentials.md), [RT-37](37-s6-exercise-admin-operations.md), and [ADR-0003](../adr/0003-toc-cop-and-exercise-admin-roadmap.md)
**External prerequisite** None for automated verification; live Pixel 9 QA is owned by the coordinator.

## Acceptance

- [x] Expose authenticated `GET /map/api/videos` strictly filtered by the caller's current `receive` (`OUT`) channel grants with `Cache-Control: no-store` and clean `{ configured: false }` handling when `--video-store` is omitted, ensuring revoked or unauthorized viewers never see restricted feed metadata.
- [x] Add a **Map Video Feeds drawer** in the browser map workspace surfacing authorized channel feeds with copyable RTSP/SRT/RTMP URLs, optional browser-playable HLS/HTTP preview where supported without weakening the workspace Content Security Policy (CSP), and a clean unconfigured fallback when `--video-store` is omitted.
- [x] Add an **Admin Federation & Ingest Health** view backed by `GET /map/api/admin/health` (or `GET /map/api/admin/telemetry`) surfacing live federation peer configuration and link state, `--udp-ingest` bind/identity and accepted/denied counters, and configured optional store sizes and retention summaries (devices, history, videos, emergencies, missions, packages, profiles, plugins).
- [x] Ensure read-only health/telemetry polls emit `audit_v1` records to stderr only without re-buffering so periodic Admin Console refreshes never evict mutations, denials, or session lifecycle events from the 500-entry in-memory audit ring.
- [ ] Cover `/map/api/videos` channel isolation and revocation, `/map/api/admin/health` telemetry accuracy and non-admin `403` rejection, and stderr-only poll auditing in Rust integration tests, verify both the Map Video Feeds drawer and Admin Health view (configured and unconfigured states) in Playwright Chrome E2E across desktop (`1280×800`) and handheld (`390×844`) viewports with 0 console errors using synthetic fixtures, pass `cargo fmt --all --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked`, and complete coordinator live Pixel 9 QA. *(Automated Rust, Node, and Playwright Chrome verification complete; live Pixel 9 QA owned by coordinator.)*
