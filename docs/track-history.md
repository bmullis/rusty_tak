# CoT Track History & KML/GeoJSON Export

Rusty TAK provides an opt-in SQLite WAL track history store (`--history-store`) for after-action review (AAR), offline GIS export, and historical track inspection without weakening mutual-TLS authentication, directional channel isolation, or bounded storage guarantees.

## Enabling Track History

Track history is opt-in and requires `--device-store`:

```sh
rusty-tak \
  --bind 127.0.0.1:8089 \
  --cert /path/to/server.pem \
  --key /path/to/server.key \
  --client-ca /path/to/client-ca.pem \
  --device-store /path/to/devices.sqlite \
  --history-store /path/to/history.sqlite \
  --history-retention-hours 168
```

- `--history-store <PATH>` opens an existing SQLite WAL history store or initializes a new one when the file does not exist yet.
- `--history-retention-hours <HOURS>` is optional and bounded to `1..=8760` (1 hour to 365 days).
  - When a store is newly initialized without `--history-retention-hours`, it defaults to **168 hours** (7 days).
  - The active retention window is persisted in the SQLite `history_meta` table. Restarting without `--history-retention-hours` preserves the last configured policy.
  - Passing `--history-retention-hours` on restart updates the persisted policy and prunes expired records on startup.
- Works both headless (for CLI export/prune) and alongside `--map-bind` (exposing `/map/api/history` and Admin Console controls).

## What Is Recorded

When `--history-store` is enabled, Rusty TAK records authorized positional CoT updates from both the **mTLS CoT relay** and **`--udp-ingest`**:

- Each accepted positional CoT event (`a-*` atoms and `b-*` map markers/bits with valid finite `<point lat lon>`) is tagged with each source channel where the sender currently holds an enabled `send` (`IN`) grant.
- Stored fields per observation: `channel`, `uid`, `callsign`, `cot_type`, `lat`, `lon`, optional `hae` (ignoring the CoT `9999999.0` unknown-altitude sentinel), server-receipt UTC timestamp (`recorded_at_ms`), and optional `stale_at_ms`.
- Non-positional and control events—including `t-x-c-t` heartbeats, `t-*` tasking/delete/negotiation frames, `b-t-f` GeoChat, and events lacking valid `<point>` coordinates—are skipped cleanly.
- If a sender has no active `send` grants or is disabled, zero rows are written.

## Retention, Bounded Storage & Fail-Closed Guarantees

- **SQLite WAL mode:** Connections use WAL journaling, `busy_timeout` (`5s` writes, `2s` reads), and `PRAGMA query_only = ON` on read connections.
- **Retention enforcement:** Expired records are pruned on startup, on a write/time cadence (`64` writes or `60` seconds), and on demand via CLI or Admin Console. Queries also enforce the active retention cutoff directly so expired rows are never returned before a background prune runs.
- **Bounded row cap:** The store enforces a strict maximum of **`100,000` rows** (`MAX_HISTORY_ROWS`), evicting the oldest rows first inside the write transaction.
- **Fail-closed corruption handling:** If an existing `--history-store` fails SQLite integrity or schema validation at startup, the server exits with an error. If the store becomes unavailable or corrupted at runtime, `/map/api/history`, `/map/api/admin/history`, `/map/api/admin/history/prune`, and `/map/api/admin/status` fail closed with HTTP `503` without leaking any track data, and emit sanitized `audit_v1` records.

## Authenticated HTTPS Export (`/map/api/history`)

When `--map-bind` is active, authenticated devices can query and export historical tracks via `GET /map/api/history`.

### Authentication & Channel Isolation

- Requires a verified mTLS client certificate for an enabled, directory-admitted device (`401` without a client certificate, `403` for unregistered/disabled/directory-denied devices).
- Records are filtered strictly by the caller's **current** `receive` (`OUT`) channel grants on every request:
  - Revoking a viewer's `receive` grant or disabling their certificate takes effect immediately.
  - Passing an explicit `channel=<NAME>` that is not in the caller's current `receive` grants returns **`403 Forbidden`**.
  - Viewers with no `receive` grants (including send-only devices) receive zero records.
- Tracks are grouped by `(channel, uid)` in GeoJSON and KML exports so identical CoT UIDs reused on isolated channels never merge into a single track line.

### Query Parameters & Formats

| Parameter | Values | Default | Notes |
| --- | --- | --- | --- |
| `format` | `json`, `geojson`, `kml` | `json` | Invalid values return `400` |
| `channel` | Channel name | All authorized `receive` channels | Returns `403` if caller lacks `receive` grant |
| `uid` | CoT UID (`<= 256` chars) | Unfiltered | Exact match |
| `since` | RFC 3339 UTC timestamp | Retention cutoff | Clamped to active retention cutoff |
| `until` | RFC 3339 UTC timestamp | Now | Returns `400` if `since > until` |
| `limit` | Integer `1..=5000` | `1000` | Returns the newest `limit` points in chronological order |

Unknown or duplicate query parameters return `400 Bad Request`.

### Status Codes & Headers

- **`200 OK`**:
  - `format=json`: `Content-Type: application/json` with `{ configured, retentionHours, count, records }`.
  - `format=geojson`: `Content-Type: application/geo+json` and `Content-Disposition: attachment; filename="rusty-tak-history.geojson"` returning a valid RFC 7946 `FeatureCollection` (`LineString` tracks with `[lon, lat, hae?]` coordinates for multi-point tracks plus a latest-position `Point` feature per `(channel, uid)`).
  - `format=kml`: `Content-Type: application/vnd.google-earth.kml+xml` and `Content-Disposition: attachment; filename="rusty-tak-history.kml"` returning valid KML 2.2 XML with strict XML escaping, per-channel `<Folder>` grouping, `<LineString>` tracks, and latest `<Point>` placemarks.
  - All responses include `Cache-Control: no-store`.
- **`404 Not Found`**: Returned with `{"configured":false,"error":"Track history is not configured on this server."}` when `--history-store` is omitted.
- **`400` / `401` / `403` / `503`**: Validation error, unauthenticated, unauthorized/forbidden channel, or store unavailable.

`/map/api/tracks` also includes `"historyConfigured": true|false` so the browser map displays the **Export** toolbar control only when history is enabled.

## Operator CLI (`history export` / `history prune`)

Export tracks offline (to stdout or `--output <FILE>`):

```sh
# Export KML for a specific channel to a file
rusty-tak history export \
  --store /path/to/history.sqlite \
  --format kml \
  --channel ops \
  --output /path/to/ops-tracks.kml

# Export GeoJSON for one UID within a UTC time window to stdout
rusty-tak history export \
  --store /path/to/history.sqlite \
  --format geojson \
  --uid ALPHA-01 \
  --since 2026-12-19T00:00:00Z \
  --until 2026-12-19T12:00:00Z \
  --limit 2000
```

Prune expired records immediately and optionally update the persisted retention window:

```sh
# Prune against the persisted retention window
rusty-tak history prune --store /path/to/history.sqlite

# Tighten retention to 24 hours and prune immediately
rusty-tak history prune --store /path/to/history.sqlite --retention-hours 24
```

Both subcommands open an existing store read-only/read-write without creating a new file and fail closed if the store is missing or corrupted.

## Browser Map & Admin Console Integration

- **Browser map:** When `--history-store` is enabled, the map toolbar includes an **Export** menu offering authenticated **Export KML** and **Export GeoJSON** downloads scoped to the viewer's current `receive` channels.
- **Operator Admin Console (`Map | Admin`):**
  - **Overview** shows a **Track history** tile under **Content & audit** (`recordCount`, distinct tracks, retention hours, or `"Not configured on this server"`).
  - **Content & Audit → History** displays stored points, distinct tracks, retention window, row cap, oldest/newest timestamps, KML/GeoJSON export triggers, and an inline-confirmed **Prune expired** action (`POST /map/api/admin/history/prune` with same-origin CSRF enforcement and strict JSON schema validation).
  - `GET /map/api/admin/history` emits `audit::record_stderr_only("operator_read", ...)` so periodic 5-second Admin Console refreshes never evict mutations or security events from the 500-entry in-memory audit ring buffer.

## Sanitized Audit Events (`audit_v1`)

Track history emits sanitized `audit_v1` lines without logging raw CoT XML, callsigns, coordinates, or filesystem paths:

- `event=history_store outcome=initialized|unavailable`
- `event=history_export outcome=allowed|forbidden|unavailable`
- `event=history_prune outcome=committed`
- `event=operator_history_prune outcome=committed|rejected|unavailable`

## Backup & Recovery

Include `--history-store` in offline whole-dataset backups alongside `--device-store`, `--package-store`, and `--profile-store` using `rusty-tak state backup --writers-stopped ... --history <PATH> --out <DIR>`. See [local durable state recovery](state-recovery.md) for the full procedure.
