# RT-34 · Serve a channel-scoped video feed catalog (`/Marti/vcm`)

Allow ATAK, WinTAK, and iTAK clients and operators to discover and manage live video stream endpoints (RTSP, HLS, RTMP, SRT, or external MediaMTX relays) through Marti's Video Connection Manager (`/Marti/vcm`) without embedding a media relay inside Rusty TAK, advancing `G06` in the [capability inventory](../rt-28-capability-inventory.md) under Rusty TAK's mutual-TLS and directional-channel security model.

**Owner label** `ready-for-agent`
**Blocked by** [RT-08](08-persist-operator-managed-device-access.md), [RT-10](10-enforce-directional-channel-membership.md), [RT-15](15-record-operator-and-session-audit-events.md), and [RT-28c](28c-administer-local-users-in-a-browser.md)
**External prerequisite** None for automated verification; live ATAK-CIV `5.5.1.8` video-list discovery QA is owned by the coordinator.

## Acceptance

- [x] Add an opt-in SQLite video feed catalog store (`--video-store <PATH>`) in WAL mode storing feed metadata (UID, alias, protocol, URL/host/port/path, active flag, assigned channel, timestamps) with strict scheme/URL/input validation, fail-closed startup on store errors, and zero embedded credentials leaked in logs or audit records.
- [x] Serve authenticated Marti `/Marti/vcm` endpoints (`GET` list, `POST`/`PUT` create/update, `DELETE` remove) over mTLS enforcing directional channel grants: only devices with a `receive` (`OUT`) grant on a feed's channel can list or discover it, and only authorized senders (`send` / `IN` on that channel) or CLI-designated admins can register, modify, or remove feeds.
- [x] Integrate video feed management into the Operator Admin Console (`/map/api/admin/videos` and the Content & Audit tab) so CLI-designated admins can list, add, toggle active status, and remove feeds with CSRF protection, unknown-field rejection, clean `configured: false` handling when `--video-store` is omitted, and sanitized `audit_v1` logging.
- [x] Document operator configuration, supported URL schemes, and channel scoping under `docs/` ([video feeds guide](../video-feeds.md)), and cover channel isolation (outsider cannot discover, modify, or delete restricted feeds), revocation, malformed XML/URL rejection, and admin API authorization in integration tests ([video_catalog.rs](../../tests/video_catalog.rs)).
- [ ] Pass `cargo fmt --all --check`, `cargo clippy --locked --all-targets -- -D warnings`, frontend build checks, and `cargo test --locked` (all automated checks passing), and complete coordinator live ATAK-CIV `5.5.1.8` video-list discovery QA with synthetic feeds (pending coordinator verification).
