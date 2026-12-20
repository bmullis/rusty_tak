# RT-38 · TOC command & AAR playback (live breadcrumb trails, timeline scrubber, range rings & channel GeoChat)

Deliver Wave 3 of [ADR-0003](../adr/0003-toc-cop-and-exercise-admin-roadmap.md) so TOC leadership can visualize movement trails, scrub historical exercise tracks for After-Action Review (AAR) without interrupting live ingestion, overlay configurable range rings, and send channel-scoped TAK GeoChat broadcasts directly from the authenticated browser map.

**Owner label** `ready-for-agent`
**Blocked by** [RT-10](10-enforce-directional-channel-membership.md), [RT-15](15-record-operator-and-session-audit-events.md), [RT-33](33-cot-track-history-and-kml-export.md), [RT-36](36-toc-tactical-cop-essentials.md), and [ADR-0003](../adr/0003-toc-cop-and-exercise-admin-roadmap.md)
**External prerequisite** None for automated verification; live Pixel 9 ATAK-CIV `5.5.1.8` QA (browser GeoChat message received in ATAK chat) is owned by the coordinator.

## Acceptance

- [ ] Add toggleable **live breadcrumb trails** (`Off`, `15m`, `1h`, `4h`) on the browser map powered by `/map/api/history`, strictly filtered by the viewer's authorized `receive` (`OUT`) channels, with a clean disabled/unconfigured state when `--history-store` is omitted.
- [ ] Add an **Exercise / AAR timeline playback mode** featuring a bottom scrubber bar (`Play / Pause`, `1x / 2x / 10x` speed controls, time window picker, and tabular Zulu playback timestamp) that replays historical track positions across authorized channels without disrupting live server ingestion, plus a one-click return to Live mode.
- [ ] Add **Range Rings & tactical control measures** allowing operators to place and clear configurable concentric range rings (for example `500 m`, `1 km`, `5 km`) centered on a selected unit or clicked map point as a local C2 overlay or shared CoT graphic under existing Field Atlas tokens.
- [ ] Add authenticated **TOC Broadcast / Channel GeoChat** via `POST /map/api/chat` (mTLS, same-origin CSRF, strict unknown-field rejection, requiring a `send` (`IN`) grant on the target channel, bounded message length, and sanitized `audit_v1` logging) emitting standard TAK GeoChat CoT (`b-t-f`) to authorized channel receivers, paired with a compact channel chat feed in the browser map rail.
- [ ] Cover GeoChat channel authorization (`send`/`IN` and `receive`/`OUT` isolation, unauthorized rejection, message bounds, `audit_v1` sanitization) and history playback endpoints in Rust integration tests, verify breadcrumb trails, playback scrubber, range rings, and channel GeoChat in Playwright Chrome E2E across desktop (`1280×800`) and handheld (`390×844`) viewports with 0 console errors using synthetic data only, pass `cargo fmt --all --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked`, and complete coordinator live Pixel 9 ATAK-CIV `5.5.1.8` QA.
