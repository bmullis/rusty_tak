# Persistent Active Emergency Alerts

Rusty TAK can optionally persist active Cursor on Target (CoT) emergency alerts (`<detail><emergency ...>`) in a bounded SQLite WAL store so late-joining and reconnecting TAK clients—as well as authenticated browser map viewers—immediately see active emergencies without weakening mutual-TLS authentication or directional channel isolation.

## Enabling emergency persistence

Pass `--emergency-store <PATH>` alongside `--device-store <PATH>` when starting `rusty-tak`:

```sh
rusty-tak \
  --bind 127.0.0.1:8089 \
  --cert /path/to/server.pem \
  --key /path/to/server.key \
  --client-ca /path/to/client-ca.pem \
  --device-store /path/to/devices.sqlite \
  --emergency-store /path/to/emergencies.sqlite \
  --emergency-max-age-secs 86400
```

### Configuration flags and persistence

| Flag | Requirement | Bounds / Default | Behavior |
| --- | --- | --- | --- |
| `--emergency-store <PATH>` | Requires `--device-store` | Regular file path | Opens an existing SQLite WAL emergency store or initializes a new one. Fails closed on startup if the path is not a regular file, fails SQLite integrity checks, or has an unsupported schema. |
| `--emergency-max-age-secs <SECS>` | Requires `--emergency-store` | `60..=604800` (default `86400` = 24 hours) | Upper bound on how long an active emergency remains stored without refresh. Persisted in `emergency_meta` across restarts; omitting the flag on subsequent starts preserves the persisted value, while passing it updates the persisted value. |

### Bounds and fail-closed guarantees

- **SQLite WAL & read safety:** Connections use WAL mode, `busy_timeout` (`5s` writes, `2s` reads), and `PRAGMA query_only = ON` for all read queries.
- **Bounded capacity:** At most `256` active `(uid, channel)` emergency rows are retained (`MAX_ACTIVE_EMERGENCIES = 256`). Expired rows are pruned before enforcing the cap; updating an existing `(uid, channel)` does not consume a new slot. If the store is at capacity, new emergency activations are not stored and a sanitized `emergency outcome=capacity_exceeded` audit event is emitted.
- **Bounded raw CoT payload:** Stored raw CoT XML frames are capped at `64 KiB` (`MAX_RAW_COT_BYTES = 65536`).
- **Fail-closed startup and runtime errors:** A missing, unreadable, or corrupted store aborts startup. If the store becomes corrupted at runtime, `/map/api/emergencies` and `/map/api/tracks` fail closed with HTTP `503` and emit `audit_v1 event=emergency_store outcome=unavailable actor=server`.

## CoT activation and cancellation detection

Rusty TAK inspects CoT events arriving on **both** authorized mTLS streams (XML and decoded TAK Protocol v1 protobuf) and the optional loopback `--udp-ingest` bridge:

- **Activation:** Any valid CoT `<event>` containing `<detail><emergency ...>` where the `cancel` attribute is absent or not `"true"` / `"1"` (case-insensitive), with valid finite `<point lat="..." lon="...">` coordinates and total XML size `<= 64 KiB`.
  - `emergency_type` is extracted from `<emergency type="...">` (defaulting to `"Emergency"` if omitted or blank).
  - `callsign` is extracted from `<detail><contact callsign="...">`, falling back to the text inside `<emergency>...</emergency>` and then the event `uid`.
  - Stored per `(uid, channel)` for every channel where the sender currently holds a `send` (`IN`) grant (and within the pinned channel for federated peers).
- **Expiry:** Each persisted row stores `expires_at_ms = min(CoT stale, now + max_age_secs)` whenever the event carries a valid future RFC 3339 `stale` timestamp. Events without a valid `stale` timestamp use `now + max_age_secs`. Events whose `stale` timestamp is already in the past (`<= now`) are ignored. Expired rows are automatically excluded from all queries and replays and pruned on startup and writes.
- **Cancellation:** Any CoT `<event>` containing `<detail><emergency cancel="true"/>` or `cancel="1"` (case-insensitive) removes matching active `(uid, channel)` rows **only** for channels where the cancelling device currently holds a `send` (`IN`) grant.
  - An unauthorized device (or a sender whose `send` grant is only on another channel) **cannot** cancel another channel's active emergency; attempting to do so leaves the other channel's alert intact and emits `audit_v1 event=emergency outcome=cancel_denied`.

## Late-joiner replay and directional channel isolation

- When an authorized mTLS client connects or reconnects, Rusty TAK snapshots all active non-expired emergencies whose `channel` is in the connecting client's current `receive` (`OUT`) grants and replays the original CoT XML frames (automatically encoded to TAK Protocol v1 if negotiated) over the existing bounded session delivery pipeline.
- Before writing each replayed frame to the socket, the session writer re-verifies the recipient's current `receive` (`OUT`) grant and confirms the `(uid, channel)` alert is still active and non-expired.
- Replay stops immediately upon authorized cancellation, expiry, or channel revocation.
- An outsider without a `receive` (`OUT`) grant on the emergency's channel never receives live or replayed emergency events and never sees them in the browser map API.

## Browser map API and alert banner

### `GET /map/api/tracks`

Includes an `emergencies` array containing active non-expired alerts filtered strictly by the authenticated caller's current `receive` (`OUT`) grants (or `[]` when `--emergency-store` is omitted). Each entry includes `uid`, `channel`, `callsign`, `emergencyType`, `cotType`, `latitude`, `longitude`, `activatedAt`, and `expiresAt` (Unix seconds).

### `GET /map/api/emergencies`

Authenticated mTLS endpoint with `Cache-Control: no-store`:

- Returns `200 OK` with `{ "configured": true, "maxAgeSecs": <u64>, "emergencies": [...] }` filtered strictly by the caller's current `receive` (`OUT`) grants.
- Returns `404 Not Found` with `{ "configured": false, "emergencies": [] }` when `--emergency-store` is not configured.
- Returns `503 Service Unavailable` if the device store or emergency store is unavailable or corrupted.

### Low-light browser map alert banner

Whenever `emergencies.length > 0`, the Field atlas browser map renders a square-corner low-light alert banner (`role="alert"`, `aria-live="assertive"`) at the top of the map workspace listing each active emergency's callsign, emergency type, channel, activation time, and coordinates alongside a map marker. Clicking an alert item or marker smoothly pans and focuses the map onto the emergency coordinates. When an emergency is cancelled, expires, or the viewer's channel grant is revoked, the banner and marker dismiss automatically on the next snapshot update.

## Audit logging and state recovery

- **Sanitized `audit_v1` records:** Activations (`event=emergency outcome=activated`), cancellations (`event=emergency outcome=cancelled`), unauthorized cross-channel cancel attempts (`event=emergency outcome=cancel_denied`), and capacity refusals (`event=emergency outcome=capacity_exceeded`) are buffered in the in-memory `audit_v1` ring buffer and emitted to stderr with `actor=peer` and the sender's SHA-256 certificate identity. Raw CoT XML payloads, callsigns, coordinates, and free-text message bodies are never logged.
- **Backup and restore:** Include `--emergencies <PATH>` with `rusty-tak state backup --writers-stopped ... --out <DIR>` to snapshot the emergency store alongside core stores. See [local durable state recovery](state-recovery.md).
