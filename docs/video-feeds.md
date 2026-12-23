# Channel-Scoped Video Feed Catalog (`/Marti/vcm`)

Rusty TAK provides an opt-in SQLite WAL video feed catalog (`--video-store`) so ATAK, WinTAK, and iTAK clients and operators can discover and manage live video stream endpoints (such as RTSP, HLS, RTMP, SRT, or external MediaMTX relays) through Marti's Video Connection Manager (`/Marti/vcm`) without embedding a media relay inside Rusty TAK.

## Enabling the Video Feed Catalog

The catalog is opt-in and requires `--device-store`:

```sh
rusty-tak \
  --bind 127.0.0.1:8089 \
  --cert /path/to/server.pem \
  --key /path/to/server.key \
  --client-ca /path/to/client-ca.pem \
  --device-store /path/to/devices.sqlite \
  --https-bind 127.0.0.1:8443 \
  --enrollment-ca-key /path/to/client-ca.key \
  --video-store /path/to/videos.sqlite
```

- `--video-store <PATH>` opens an existing SQLite WAL video feed store or initializes a new one when the file does not exist yet.
- Pair with `--https-bind` to serve Marti `/Marti/vcm` discovery and management endpoints to TAK clients.
- Pair with `--map-bind` to surface authorized active feeds in the browser map's **Video** drawer (`GET /map/api/videos`) and manage feeds from the integrated Operator Admin Console (`Content & Audit → Video Feeds`).
- When `--video-store` is omitted, `/Marti/vcm` returns `404 Not Found`, `/map/api/tracks` reports `videoConfigured: false`, and both `/map/api/videos` and `/map/api/admin/videos` cleanly report `{"configured": false, "feeds": []}`.

## Supported URL Schemes & Credential Policy

Every feed URL is validated strictly before storage:

- **Allowed schemes:** `rtsp`, `rtsps`, `http`, `https`, `rtmp`, `rtmps`, `srt`, `udp`, `tcp` (case-insensitive, normalized to lowercase).
- **Rejected schemes:** `javascript:`, `file:`, `data:`, `ftp:`, and all other schemes are rejected with HTTP `400`.
- **No embedded credentials:** URLs containing `userinfo@` (`user:pass@host` or `user@host`) in the authority are rejected so stream secrets are never stored in SQLite, served in XML, or leaked in logs.
- **Strict input bounds:**
  - `uid`: 1–128 ASCII letters, digits, dots, underscores, or hyphens (`.` and `..` rejected).
  - `alias`: 1–128 non-control characters after trimming.
  - `url`: 1–1024 characters with no whitespace, control characters, `#` fragments, or raw markup characters (`\`, `<`, `>`, `"`, `'`, `` ` ``).
  - `channel`: valid Rusty TAK channel name (1–64 ASCII letters, digits, dots, underscores, or hyphens).
  - Catalog cap: bounded to **`1,000` feeds** (`MAX_VIDEO_FEEDS`); inserting beyond the limit returns HTTP `409 Conflict`.

## Marti `/Marti/vcm` Endpoints & Directional Channel Scoping

All `/Marti/vcm` routes run on the existing mutual-TLS `--https-bind` listener, require a verified, enabled, directory-admitted client certificate (`401` without a certificate, `403` for unregistered/disabled/directory-denied devices), and return `Cache-Control: no-store`.

### Discovery (`GET /Marti/vcm` and `GET /Marti/vcm/{uid}`)

- Returns ATAK-compatible `<videoConnections><feed>...</feed></videoConnections>` XML (`Content-Type: application/xml; charset=utf-8`) with strict XML escaping on all fields (`<active>`, `<alias>`, `<uid>`, `<address>`, `<port>`, `<roverPort>-1</roverPort>`, `<ignoreEmbeddedKLV>false</ignoreEmbeddedKLV>`, `<path>`, `<protocol>`, `<timeout>5000</timeout>`, `<buffer>-1</buffer>`, `<url>`).
- Strictly filtered to **active** feeds whose `channel` is in the caller's **current** `receive` (`OUT`) channel grants:
  - Inactive feeds are omitted from discovery.
  - Send-only devices and devices with no matching `receive` grants receive an empty `<videoConnections></videoConnections>`.
  - Revoking a device's `receive` grant or disabling its certificate takes effect immediately.
  - `GET /Marti/vcm/{uid}` returns `404` when the feed does not exist, is inactive, or belongs to a channel the caller cannot receive.

### Registration & Updates (`POST /Marti/vcm`, `PUT /Marti/vcm`, `PUT /Marti/vcm/{uid}`)

- Request bodies are bounded to **64 KiB** (`MAX_VCM_BODY_BYTES`); `<!DOCTYPE`, `<!ENTITY`, and malformed XML are rejected with `400`.
- Accepts `<videoConnections><feed>...</feed></videoConnections>` or a single `<feed>...</feed>` root element. Supports either `<url>` or component fields (`<protocol>`, `<address>`, optional `<port>` and `<path>`).
- **Authorization:** Caller must be a CLI-designated admin (`device set-admin`) **or** hold a `send` (`IN`) grant on the target feed's channel.
  - **Cross-channel hijack prevention:** When updating an existing `uid`, the caller must **also** be authorized on the feed's existing channel (admin or `send` grant on the existing channel); otherwise the request is denied with `403 Forbidden`.
  - **Channel defaulting:** Channel may be supplied via `<channel>` (or `<group>`) or `?channel=` (`?group=`). If omitted by a non-admin caller with **exactly one** `send` channel, it defaults to that channel; otherwise (admin omitting channel, or non-admin with 0 or multiple `send` channels) the request fails closed with `400 Bad Request`.

### Removal (`DELETE /Marti/vcm/{uid}` and `DELETE /Marti/vcm?uid={uid}`)

- Requires CLI-designated admin **or** a `send` (`IN`) grant on the feed's existing channel.
- Outsiders without authorization receive `403 Forbidden` and cannot delete or modify restricted feeds.

## SQLite WAL & Fail-Closed Guarantees

- Uses SQLite WAL mode with `busy_timeout` (`5s` writes, `2s` reads) and `PRAGMA query_only = ON` on read connections.
- Startup fails closed if an existing `--video-store` fails SQLite integrity (`PRAGMA quick_check(1)`) or schema validation.
- If the store is corrupted or deleted at runtime, `/Marti/vcm`, `/map/api/videos`, `/map/api/admin/videos*`, `/map/api/admin/status`, and `/map/api/admin/health` fail closed with HTTP `503 Service Unavailable` without creating a replacement empty database or leaking data.

## Browser Map Video Feeds Drawer (`GET /map/api/videos`)

When `--map-bind` is enabled, authenticated map viewers can open the **Video** tab in the Map items rail to browse active video feeds authorized for their current channel grants:

- **`GET /map/api/videos`** — Requires mTLS authentication, an enabled device, and directory admission (when configured), and sets `Cache-Control: no-store`.
  - When `--video-store` is omitted, returns `200` `{"configured": false, "feeds": []}` and the drawer renders a clean unconfigured notice.
  - When `--video-store` is configured, returns `200` `{"configured": true, "feeds": [...]}` strictly filtered to **active** feeds whose `channel` is in the caller's **current** `receive` (`OUT`) channel grants (inactive feeds and restricted channels are never returned; send-only devices receive an empty list; live revocation takes effect immediately).
- **Stream URL copy & CSP-safe preview** — Every feed card exposes a `44 px` **Copy URL** button with toast confirmation. Optional muted in-browser `<video controls muted playsinline>` preview is offered **only** for same-origin `http`/`https` streams matching the workspace CSP (`media-src 'self'`); RTSP, RTSPS, SRT, RTMP, RTMPS, UDP, TCP, and cross-origin HTTP/HTTPS streams display `"Open in ATAK / VLC — Copy URL"` without weakening CSP.

## Operator Admin Console Integration

When `--map-bind` is enabled, CLI-designated admins can manage video feeds under **Content & Audit → Video Feeds** (and inspect active/total counts on **Overview**):

- `GET /map/api/admin/videos` — Lists all feeds across all channels plus `configured: boolean`. Uses `audit::record_stderr_only("operator_read", ...)` so periodic 5-second Admin Console refreshes never evict mutations or security events from the 500-entry audit ring buffer.
- `POST /map/api/admin/videos` — Same-origin CSRF + `Content-Type: application/json` + strict unknown-field rejection (`400`); creates (`201`) or updates (`200`) a feed.
- `POST /map/api/admin/videos/{uid}/active` — Same-origin CSRF + strict unknown-field rejection (`400`); toggles `active` visibility.
- `DELETE /map/api/admin/videos/{uid}` — Same-origin CSRF + inline confirmation in the UI; removes a feed.

## Operator CLI (`video init|list|add|remove`)

Manage the catalog locally from the command line:

```sh
# Initialize a new store
rusty-tak video init --store /path/to/videos.sqlite

# Add or update a feed
rusty-tak video add \
  --store /path/to/videos.sqlite \
  --uid cam-north-01 \
  --alias "North Gate RTSP" \
  --url rtsp://10.10.0.50:8554/live/north \
  --channel ops

# List feeds (optionally filtered by channel)
rusty-tak video list --store /path/to/videos.sqlite --channel ops

# Remove a feed
rusty-tak video remove --store /path/to/videos.sqlite --uid cam-north-01
```

## Sanitized Audit Events (`audit_v1`)

All video catalog mutations and security denials emit sanitized `audit_v1` records without ever logging stream URLs, query strings, aliases, or credentials:

- `event=video_store outcome=initialized|unavailable`
- `event=video_vcm outcome=unauthenticated|forbidden|unavailable`
- `event=video_feed_upsert outcome=committed|forbidden|rejected`
- `event=video_feed_delete outcome=removed|forbidden|rejected`
- `event=operator_video_upsert outcome=committed|rejected|unavailable`
- `event=operator_video_active outcome=enabled|disabled|rejected|unavailable`
- `event=operator_video_delete outcome=removed|rejected|unavailable`

## Backup & Recovery

Include `--video-store` in offline whole-dataset backups alongside `--device-store`, `--package-store`, and `--profile-store` using `rusty-tak state backup --writers-stopped ... --videos <PATH> --out <DIR>`. See [local durable state recovery](state-recovery.md) for the full procedure.
