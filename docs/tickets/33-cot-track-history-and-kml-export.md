# RT-33 · Persist CoT track history with retention and KML/GeoJSON export

Enable after-action review (AAR), offline GIS export, and historical track inspection—addressing `G12` retention in the [capability inventory](../rt-28-capability-inventory.md) and closing the track-recording gap with FreeTAKServer—without weakening Rusty TAK's mutual-TLS authentication, directional channel isolation, or bounded storage guarantees.

**Owner label** `ready-for-agent`
**Blocked by** [RT-08](08-persist-operator-managed-device-access.md), [RT-10](10-enforce-directional-channel-membership.md), [RT-15](15-record-operator-and-session-audit-events.md), [RT-17](17-restore-durable-server-state.md), and `RT-28e` ([browser map verification](../evidence/rt-28e-browser-map.md))
**External prerequisite** None for automated verification; optional live ATAK-CIV `5.5.1.8` track capture and KML import QA is owned by the coordinator.

## Acceptance

- [ ] Add an opt-in SQLite track/CoT history store (`--history-store <PATH>`) with a configurable retention window (`--history-retention-hours`, bounded and persisted/enforced across server restarts) and bounded storage/prune cadence.
- [ ] Record authorized CoT position and track updates tagged with source channel(s) and UTC timestamps in SQLite WAL mode, failing closed if the store is corrupted or unavailable.
- [ ] Expose authenticated HTTPS export endpoints (`/map/api/history` supporting JSON/GeoJSON and KML export) strictly filtered by the requesting client's current `receive` (`OUT`) channel grants and time window; revoked, disabled, or unauthorized viewers receive zero history records from restricted channels.
- [ ] Provide CLI export and prune subcommands (`history export --format kml|geojson`, `history prune`) and surface history status counts and an export trigger in the browser map and Operator Admin Console (with a clean unconfigured state when `--history-store` is omitted).
- [ ] Maintain backup/restore compatibility with [RT-17](17-restore-durable-server-state.md) in [docs/state-recovery.md](../state-recovery.md), emit sanitized `audit_v1` records for exports, prunes, and store failures without logging raw CoT payloads, and document operator usage under `docs/`.
- [ ] Cover channel isolation, revocation, retention expiry, restart persistence, fail-closed corruption handling, and KML/GeoJSON validity in integration tests, and pass `cargo fmt --all --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked`.
