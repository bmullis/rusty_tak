# RT-35 · Persist active emergency alerts for late joiners and browser map

Ensure safety-critical TAK emergency alerts (`b-a-o-tbl` / `<emergency>` CoT) are not lost by clients who connect or reconnect after an alert is triggered, and surface active alerts clearly in the browser map without weakening Rusty TAK's mutual-TLS authentication or directional-channel isolation.

**Owner label** `ready-for-agent`
**Blocked by** [RT-08](08-persist-operator-managed-device-access.md), [RT-10](10-enforce-directional-channel-membership.md), [RT-15](15-record-operator-and-session-audit-events.md), and `RT-28e` ([browser map verification](../evidence/rt-28e-browser-map.md))
**External prerequisite** None for automated verification; live ATAK-CIV `5.5.1.8` emergency alert and cancellation QA is owned by the coordinator.

## Acceptance

- [x] Detect CoT emergency activation (`<emergency type="...">` without `cancel="true"`) and cancellation (`cancel="true"`) events on authorized mTLS streams and loopback UDP ingest (`--udp-ingest`), persisting active emergency state per `(uid, channel)` in a bounded SQLite store (or alongside shared state) that survives server restart with configurable staleness/expiry.
- [x] Automatically replay active emergencies for a client's authorized `receive` (`OUT`) channels upon mTLS connect and reconnect, and stop replaying immediately upon authorized cancellation, expiry, or channel revocation.
- [x] Enforce strict channel isolation and fail-closed authorization: an outsider without a `receive` grant on the emergency's channel never receives live or replayed emergency events, and an unauthorized device cannot cancel another channel's emergency.
- [x] Surface active authorized emergencies in `/map/api/tracks` (or `/map/api/emergencies`) and render a clear, accessible high-priority alert banner/indicator in the low-light browser map that dismisses cleanly when cancelled or expired.
- [x] Emit sanitized `audit_v1` records for emergency activation and cancellation without logging raw CoT payloads, and document emergency persistence and expiry semantics under `docs/` ([emergencies guide](../emergencies.md)).
- [ ] Cover live relay, late-joiner replay, restart persistence, cancellation, expiry, channel isolation, and browser-map rendering in automated Rust ([emergencies.rs](../../tests/emergencies.rs)) and browser tests, pass `cargo fmt --all --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` (all automated checks passing), and complete coordinator live ATAK-CIV `5.5.1.8` QA (pending coordinator verification).
