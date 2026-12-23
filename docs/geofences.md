# Channel-Scoped Geofencing and Alert Rules

Rusty TAK can optionally evaluate live Cursor on Target (CoT) track positions against channel-scoped polygon geofences stored in a bounded SQLite WAL database, pushing real-time breach alerts to authorized browser map viewers and optionally broadcasting channel-scoped TAK CoT alerts (`type="b-a-g"`) to connected TAK clients—with zero additional Cargo or npm dependencies.

## Enabling geofencing

Pass `--geofence-store <PATH>` alongside `--device-store <PATH>` when starting `rusty-tak`:

```sh
rusty-tak \
  --bind 127.0.0.1:8089 \
  --cert /path/to/server.pem \
  --key /path/to/server.key \
  --client-ca /path/to/client-ca.pem \
  --device-store /path/to/devices.sqlite \
  --geofence-store /path/to/geofences.sqlite \
  --map-bind 127.0.0.1:8444 \
  --map-assets tools/browser-map/dist
```

### Configuration, bounds, and fail-closed guarantees

- **Opt-in store (`--geofence-store <PATH>`):** Requires `--device-store <PATH>`. Initializes a SQLite WAL database (`schema_version = 1`) when absent, or validates SQLite integrity (`PRAGMA quick_check(1)`) and schema when opening an existing file. Non-regular files or corrupt databases abort startup.
- **Read safety and runtime fail-closed `503`:** Read connections use `busy_timeout(2000)` and `PRAGMA query_only = ON`; write transactions use `busy_timeout(5000)` and `BEGIN IMMEDIATE`. If the store becomes unreadable or corrupted at runtime, geofence APIs and Admin Health fail closed with HTTP `503` and emit `audit_v1 event=geofence_store outcome=unavailable`.
- **Bounded capacity:**
  - `MAX_GEOFENCE_RULES = 256` persisted polygon rules (`409 Conflict` when full).
  - `MAX_GEOFENCE_BREACHES = 2000` persisted breach history rows (oldest-first pruning inside the write transaction).
  - `MAX_TRACKED_STATES = 10000` in-memory `(rule_id, uid)` inside/outside crossing state entries.
  - `3..=64` finite WGS84 `[lat, lon]` polygon vertices per rule (at least 3 distinct points).

## Real-time evaluation and CoT alert broadcast

Every authorized positional CoT track (`type="a-*"`) arriving over mTLS XML, decoded TAK Protocol v1 protobuf, or loopback `--udp-ingest` is evaluated against enabled rules whose `channel` matches the sender's current `send` (`IN`) grants:

- **Affiliation matching:** CoT `type` prefixes map to `friendly` (`a-f-*`), `hostile` (`a-h-*`), `neutral` (`a-n-*`), and `unknown` (`a-u-*`). Rules with `affiliation: "all"` match all positional `a-*` tracks.
- **Deterministic point-in-polygon & transition tracking:** Ray-casting `point_in_polygon(lat, lon, &vertices)` (inclusive on edges and vertices) updates the bounded `(rule_id, uid)` state tracker so `enter` and `exit` fire **once per crossing** without alert storms. Updating, disabling, or deleting a rule clears its tracked states.
- **Optional TAK CoT broadcast (`broadcastCot: true`):** When a triggered rule enables `broadcastCot`, Rusty TAK emits a strictly XML-escaped TAK CoT alert (`type="b-a-g"`, `uid="rt-geofence-<rule_id>-<breach_id>"`, `<detail><contact callsign="GEOFENCE: ..."/><remarks>...</remarks></detail>`) through `relay::Broadcaster` strictly scoped to connected peers holding a current `receive` (`OUT`) grant on that rule's `channel`.
- **Non-looping guard:** Incoming events whose `uid` starts with `rt-geofence-` (as well as all non-`a-*` types) are always ignored during geofence evaluation so broadcast alerts can never self-loop.

## Authenticated mTLS APIs and SSE push

Every geofence route requires mutual TLS, an enabled device, and current directory admission, and returns `Cache-Control: no-store`. All write routes enforce same-origin `Origin`, `Content-Type: application/json`, and strict unknown-field rejection (`400`).

| Method & Path | Authorization | Behavior |
| --- | --- | --- |
| `GET /map/api/geofences` | Any admitted peer (`receive` / `OUT` filter) | Returns `{ configured: false, rules: [] }` when omitted, or `{ configured: true, rules, channels, sendChannels }` strictly filtered to the caller's current `receive` (`OUT`) channels. |
| `POST /map/api/geofences` | `send` (`IN`) on target `channel` or CLI admin | Creates a rule (`name`, `channel`, `triggerMode`: `enter`\|`exit`\|`both`, optional `affiliation`, `vertices`: `[[lat, lon], ...]`, optional `enabled`, optional `broadcastCot`). Returns `201`. |
| `POST /map/api/geofences/{id}/toggle` | `send` (`IN`) on rule's channel or CLI admin | Toggles or explicitly sets `{ enabled: bool }` on a rule. |
| `PUT` / `PATCH /map/api/geofences/{id}` | `send` (`IN`) on existing + new channel or CLI admin | Updates rule metadata or polygon vertices; prevents cross-channel hijacking (`403`). |
| `DELETE /map/api/geofences/{id}` | `send` (`IN`) on rule's channel or CLI admin | Deletes a rule while preserving historical breach records. |
| `GET /map/api/geofences/breaches` | Any admitted peer (`receive` / `OUT` filter) | Returns `{ configured: false, breaches: [] }` when omitted, or newest-first breaches filtered strictly by current `receive` (`OUT`) channels. |
| `POST /map/api/geofences/breaches/{id}/acknowledge` | `send` (`IN`) on breach's channel or CLI admin | Records `acknowledgedAt` and `acknowledgedBy`, pushes SSE updates, and returns the updated breach. |

- **`GET /map/api/tracks`:** Exposes `geofenceConfigured: bool`.
- **`GET /map/api/events` (SSE):** When `--geofence-store` is configured, pushes channel-filtered `event: geofences` JSON updates on connect and sub-second whenever rules, breaches, or acknowledgements change.

## Browser map Geofences UI

Open the **Geofences** tab in the Map items rail to manage polygons and review breaches in Field Atlas square-corner low-light styling (`44 px` minimum touch targets):

- **Polygon overlays:** Saved geofences render on the map with low-light fill, dashed outline, and centroid name/channel labels (highlighted red when an unacknowledged breach is active, dimmed when disabled).
- **Interactive authoring:** Click **New Rule**, set Name, Channel, Trigger (`Enter`, `Exit`, `Enter & Exit`), Affiliation filter, and optional `Broadcast TAK CoT alert (b-a-g)`, click/tap 3–64 polygon vertices on the map (mutually exclusive with Ruler, Range Rings, TOC Anchor, and Share drafts; `Esc` cancels), and click **Save Rule**.
- **Rule controls:** Click any rule to fit the map to its polygon, toggle **Enable / Disable**, or **Delete** with inline confirmation.
- **Accessible live breach banner & history:** Unacknowledged breaches surface in an assertive live alert banner (`role="alert"`, `aria-live="assertive"`) at the top of the map with click-to-pan and a one-click **Acknowledge** button, mirrored in the **Breach History** list. When `--geofence-store` is omitted, the tab shows a clean unconfigured fallback.

## Observability, auditing, and state recovery

- **Admin Health & Prometheus `/metrics`:** `GET /map/api/admin/health` reports `stores.geofences` (`configured`, SQLite + WAL/SHM `sizeBytes`, rule count as `itemCount`, breach count as `activeCount`). Loopback `--metrics-bind` exposes `rusty_tak_store_configured{store="geofences"}` and `rusty_tak_store_items{store="geofences"}` without exposing callsigns, coordinates, fingerprints, or paths.
- **Sanitized `audit_v1` records:** Rule CRUD and denials emit `event=geofence_rule` (`actor=peer`), breach acknowledgements emit `event=geofence_ack` (`actor=peer`), server-detected crossings emit `event=geofence_breach` (`actor=server`), and runtime store failures emit `event=geofence_store outcome=unavailable`. Raw CoT payloads, coordinates, callsigns, and rule names are never logged.
- **Backup and restore:** Include `--geofences <PATH>` with `rusty-tak state backup --writers-stopped ... --out <DIR>` to snapshot the geofence store alongside core stores. See [local durable state recovery](state-recovery.md).
