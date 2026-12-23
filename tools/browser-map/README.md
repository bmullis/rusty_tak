# Authenticated browser map

The Rusty TAK browser map shows recent local Cursor on Target positions, with track search, selection, an operator-prepared offline basemap or optional remote imagery. It lists a teammate whose reports have stopped, with its last report. Effect UI manages the workspace and MapLibre renders the map.

## Try it with synthetic tracks

From the repository root, with Node 24, pnpm 12, Cargo and OpenSSL 3 available:

```sh
pnpm --dir tools/ts install --frozen-lockfile --ignore-scripts
node tools/ts/demo.ts
```

On the first run, the launcher installs/builds the browser map and compiles `rusty-tak`. Open the printed URL in a browser. Three markers move around a synthetic site every two seconds. Add `--imagery` to load satellite tiles from USGS. On macOS, the launcher also checks common Homebrew paths for OpenSSL. Pass `--openssl /path/to/openssl` if OpenSSL is elsewhere.

The demo uses a temporary CA and an isolated device store. A private loopback link gives the browser a read-only session without installing any certificates. The demo forwards map requests to Rusty TAK using its own receive-only certificate and publishes only generated tracks. Press Ctrl+C to stop the server and delete its temporary credentials. Build outputs remain cached locally.

## Open the dark map in Orca

In the Rusty TAK workspace, run **Open Dark Map** from the tab bar’s Quick Commands. It opens an authenticated Chrome window with the dark USGS topo layer and three synthetic shares in **Shared objects**. The preview lets you create and withdraw shares using the disposable coordinator identity. Close Chrome’s preview window or press Ctrl+C in the command’s terminal to stop it.

The first run prepares 64 topo tiles around the synthetic exercise area, then caches them under `$XDG_CACHE_HOME/rusty-tak` or `~/.cache/rusty-tak`. Later launches read those tiles from disk. The command needs Chrome (or Playwright Chromium for `--check`), along with the Node 24, pnpm 12, Cargo and OpenSSL 3 prerequisites above. To install the project-scoped Quick Command on another Orca instance, use this terminal command and enable **Append Enter**.

```sh
pnpm --dir tools/ts install --frozen-lockfile --ignore-scripts && node tools/ts/preview_map.ts
```

Running the saved command opened the preview in Chrome. The launcher verified that a same-origin basemap tile loaded, the link status reached `Live · SSE` (or `Live · Polling`), and all three shared-object rows were present. Append `--check` to verify startup headlessly.

## Run it with your own devices

Build the browser assets and server from the repository root.

```sh
(cd tools/browser-map && pnpm install --frozen-lockfile --ignore-scripts && pnpm build)
cargo build --locked
```

Start the server with the existing managed device store and the optional map listener.

```sh
target/debug/rusty-tak \
  --bind 127.0.0.1:8089 \
  --cert /private/tak/server.pem --key /private/tak/server.key \
  --client-ca /private/tak/ca.pem --device-store /private/tak/devices.sqlite \
  --map-bind 127.0.0.1:8444 --map-assets tools/browser-map/dist
```

Open [the browser map](https://localhost:8444/map/), using the hostname covered by the server certificate. The browser must trust the server CA and present its own enrolled client certificate and private key. Import a client PKCS#12 bundle into the browser or OS credential store if needed. The same verified TLS identity protects the page, assets, and track API. Grant that identity `receive` on the intended channels using the [existing channel commands](../../docs/channels.md).

The map is plain by default. Add `--map-tiles 'https://tiles.example.org/{z}/{x}/{y}.png'` for CORS-enabled raster imagery. When enabled, the browser requests tiles from that server, exposing the viewport’s tile coordinates to it. Track delivery and selection also work with imagery off.

### Local-network access

`--map-bind` accepts a local-network address, for example `--map-bind 192.168.1.10:8444`. Every map route, including assets and basemap tiles, requires a verified client certificate admitted by the device store, so a browser without an enrolled identity receives 401 or 403. Issue the server certificate with that address or hostname in its subject alternative names. The CoT, enrollment and federation listeners remain loopback-only.

### Offline basemap

Prepare raster tiles once on a machine with internet access, then copy the directory to the server:

```sh
pnpm --dir tools/ts install --frozen-lockfile --ignore-scripts
node tools/ts/prepare_basemap.ts --name 'Exercise area' \
  --bounds=-110.02,34.975,-109.95,35.03 --min-zoom 11 --max-zoom 16 --out /private/tak/basemap
```

The default source is the public-domain USGS National Map topographic service, which labels roads and named features. The tool refuses more than 2,000 tiles. Start the server with `--map-basemap /private/tak/basemap` instead of `--map-tiles`. The browser then requests only same-origin `/map/basemap/{z}/{x}/{y}` tiles, authorized like the rest of the map, and needs no internet access. The directory holds `metadata.json` (name, attribution, bounds, zoom range and `png` or `jpg` format) and `{z}/{x}/{y}` tile files. The server rejects out-of-range tile paths and files that resolve outside the directory.

For a low-light rendering of a light topographic source, add `--dark` (powered by `sharp` in `tools/ts`). The output keeps the same tile coordinates and source attribution.

```sh
node tools/ts/prepare_basemap.ts \
  --name 'USGS Topographic · Low light' --bounds=-110.035,34.975,-109.95,35.03 \
  --min-zoom 11 --max-zoom 14 --dark --out /private/tak/basemap-low-light
```

Pass the resulting directory to `--map-basemap`. [Low-light design](../../docs/browser-map-design-system.md)

### Built-in `.mbtiles` offline tile server (RT-40)

For single-file DDIL and air-gapped basemaps, pass an existing SQLite `.mbtiles` archive to `--map-mbtiles <PATH>` (mutually exclusive with `--map-tiles` and `--map-basemap`; requires `--map-bind` and `--map-assets`):

```sh
target/debug/rusty-tak \
  --bind 127.0.0.1:8089 \
  --cert /private/tak/server.pem --key /private/tak/server.key \
  --client-ca /private/tak/ca.pem --device-store /private/tak/devices.sqlite \
  --map-bind 127.0.0.1:8444 --map-assets tools/browser-map/dist \
  --map-mbtiles /private/tak/basemap.mbtiles
```

- **Read-only & immutable mount safe:** Opened strictly read-only (`SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only = ON`, with automatic `immutable=1` URI fallback for read-only container volume mounts). Startup validates `metadata` and `tiles` tables and fails closed on missing, unreadable, or corrupt archives.
- **Authenticated mTLS routes:** Serves tiles at `GET /map/tiles/{z}/{x}/{y}` (and `.{ext}`) with automatic MBTiles TMS→XYZ row flipping (`tms_y = (1 << z) - 1 - y`), zoom/coordinate bounds validation (`0..=22`, `400` on invalid coords), 4 MiB payload cap, accurate `Content-Type` (`image/png`, `image/jpeg`, `image/webp`, or `application/vnd.mapbox-vector-tile` with `Content-Encoding: gzip` when gzip magic bytes are detected), `404` on missing tiles, `503` on runtime archive failure, and `Cache-Control: private, max-age=300` (never `public`, never cross-origin).
- **Sanitized metadata & Layers switcher:** Exposes validated plain-text metadata (HTML stripped from `attribution`/`name`/`description`) via `GET /map/tiles/metadata.json` (`Cache-Control: no-store`) and `/map/api/tracks`. The browser map **Layers** popover automatically displays the offline `.mbtiles` basemap with bounds, zoom range, and attribution for raster archives and surfaces clean metadata without console errors for vector `.pbf` archives.
- **Audit hygiene:** Emits sanitized `audit_v1` `mbtiles_store` records (`configured`, `open_failed`, `unavailable`) without host filesystem paths and never floods the 500-entry audit ring on tile fetches.

Run the `.mbtiles` Rust integration tests and Playwright Chrome E2E suite:

```sh
cargo test --locked --test mbtiles
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/check_mbtiles.py \
  target/debug/rusty-tak --browser-channel chrome
```

### Real-time SSE push & polling fallback (RT-41)

The browser map connects over mTLS to `GET /map/api/events` (`Content-Type: text/event-stream`, `Cache-Control: no-store`, `X-Accel-Buffering: no`, `Connection: close`) via `EventSource` to receive sub-second JSON `snapshot` (tracks, shared points/objects, active emergencies, authorized channels) and `chat` (channel GeoChat) updates with periodic `: keepalive` comments every ~10 seconds:

- **Per-viewer fail-closed authorization & channel isolation:** Re-checks device authorization (`enabled` + directory admission) and re-reads the viewer's current `receive` (`OUT`) channels before every pushed frame and on every wakeup tick. Disabling or revoking a device tears down the stream immediately with zero post-revocation events delivered; shrinking channel grants immediately pushes a filtered snapshot removing revoked items.
- **Dedicated SSE concurrency bound:** Up to `16` concurrent SSE streams (`MAX_SSE_CLIENTS = 16`) are tracked independently from the 64-connection HTTPS pool so long-lived streams never starve tiles or REST APIs. Excess SSE requests receive `503` while `/map/api/tracks` continues serving normally.
- **Live status & seamless polling fallback:** The header indicator displays square-corner Field Atlas states (`Live · SSE`, `Live · Polling`, `Reconnecting`, `Offline`, or `Access denied`). If SSE disconnects or is unavailable, the client closes `EventSource`, immediately falls back to `/map/api/tracks` polling without losing live tracks, and retries SSE with bounded exponential backoff (`1 s` to `30 s`). Active **AAR Playback** sessions are never overwritten by live SSE frames.
- **Sanitized auditing:** Emits `audit_v1` `sse_stream` lifecycle records (`actor=peer`) for `connected`, `disconnected`, `revoked`, `capacity_rejected`, `unauthenticated`, and `forbidden`.

Run the SSE & Prometheus Rust integration tests and Playwright Chrome E2E suite:

```sh
cargo test --locked --test sse_and_metrics
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/check_sse.py \
  target/debug/rusty-tak --browser-channel chrome
```

### Tactical Watchlist & CoT telemetry (RT-42)

- **Bounded CoT telemetry extraction (`src/browser_map.rs`)**: Parses `<detail><track speed="..." course="..."/>` and `<detail><status battery="..."/>` from both inbound XML and TAK Protocol v1 decoded messages (including typed protobuf `Detail.track`/`Detail.status` and `xmlDetail`). Strictly validates finite bounds (`speedMps` in `0.0..=5000.0`, `courseDeg` in `0.0..=360.0` with `360.0 → 0.0`, `batteryPct` integer or rounded finite float in `0.0..=100.0`), safely ignoring malformed values without rejecting the CoT event, and exposes optional `speedMps`, `courseDeg`, and `batteryPct` fields on authorized tracks in both `GET /map/api/tracks` and `GET /map/api/events` SSE payloads under strict `receive` (`OUT`) channel filtering.
- **Heading indicators & Track Inspector telemetry (`tools/browser-map/telemetry.ts`, `main.ts`)**: Moving tracks (`speedMps > 0.25` m/s with valid `courseDeg`) render a low-light directional chevron rotated to `courseDeg` via `document.createElementNS` (zero `innerHTML`), preserving `@mil-std-icons/core` and fallback symbology and removing cleanly when a track stops or disappears. The Track Inspector displays tabular Speed (`m/s` and `km/h`), Course (`000°–359°` and `6400` NATO mils), and Battery % with an accessible `LOW` warning badge when `<= 20%`, omitting absent telemetry cleanly, alongside `44 px` **Pin to Watchlist / Unpin** and **Set as TOC Anchor** shortcuts.
- **Pinned TOC Watchlist & TOC Anchor Point**: The **Watchlist** tab in the Map items rail provides a configurable **TOC Anchor** (set via map click mutually exclusive with Ruler/Rings/drafts with `Esc` cancel, decimal `lat, lon` or MGRS input, selected unit shortcut, or **Clear Anchor**) rendered as a crisp TOC marker on the map. Each pinned unit displays its MIL-STD-2525 symbol, callsign, channel, live geodesic range & bearing from the TOC anchor (via `mgrs.ts` `distanceAndBearing()`), speed/course summary, low-battery warning badge (`<= 20%`), stale/overdue cue, click-to-select/pan, and a `44 px` **Unpin** action. Pinned entries join strictly against the viewer's currently authorized live track snapshot and drop immediately on channel revocation.

Run the telemetry Rust integration tests, Node unit tests, and Playwright Chrome E2E suite:

```sh
cargo test --locked --test telemetry
node --test tools/browser-map/cop.test.ts
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/check_watchlist.py \
  target/debug/rusty-tak --browser-channel chrome
```

### Channel-scoped geofencing & alert rules (RT-43)

- **Opt-in SQLite WAL geofence engine (`--geofence-store <PATH>`)**: Persists channel-scoped polygon rules (`enter` / `exit` / `both`, affiliation filter `all` / `friendly` / `hostile` / `neutral` / `unknown`, `3..=64` WGS84 vertices, `enabled`, optional `broadcastCot`) and bounded breach history (`MAX_GEOFENCE_RULES = 256`, `MAX_GEOFENCE_BREACHES = 2000`, `MAX_TRACKED_STATES = 10000`), evaluating incoming mTLS XML, TAK Protocol v1, and loopback UDP tracks with deterministic ray-casting and per-`(rule_id, uid)` transition tracking. See [docs/geofences.md](../../docs/geofences.md).
- **Browser map Geofences tab & live breach banner**: Renders authorized geofence polygons and centroid labels on the map, supports interactive map polygon vertex placement (mutually exclusive with Ruler/Rings/Anchor/Drafts, `Esc` cancel), Enable/Disable toggles, inline-confirmed Delete, an accessible assertive breach banner (`role="alert"`, `aria-live="assertive"`) pushed over SSE with click-to-pan and one-click **Acknowledge**, Breach History, and a clean unconfigured fallback when `--geofence-store` is omitted.

Run the geofencing Rust integration tests and Playwright Chrome E2E suite:

```sh
cargo test --locked --test geofences
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/check_geofences.py \
  target/debug/rusty-tak --browser-channel chrome
```

## Map workspace

Use **Tracks**, **Watchlist**, **Geofences**, **Shared points**, **Shared objects**, **Chat**, and **Video** to browse map items. Selecting a row or its map representation opens the same inspector. **Layers** shows the server’s configured basemap and Trails controls, and **Fit** frames visible map items. Times are formatted in the browser’s locale, with UTC available in the inspector.

### TOC Tactical COP essentials (RT-36)

- **Pluggable MIL-STD-2525D/E tactical symbology (`cot_symbol.ts`)**: Wires `@mil-std-icons/core@0.1.0` into the pluggable `CotSymbolRenderer` seam via `setCotSymbolRenderer(milStdCotSymbolRenderer)` using the `low-light` theme and modular TAK CoT symbol sets (`air`, `air-missile`, `land-unit`, `land-equipment`, `land-installations`, `sea-surface`, `sea-subsurface`). Constructs safe `SVGSVGElement` nodes via `document.createElementNS` (zero `innerHTML`), emits accessible MIL-STD-2525/CoT labels through `describe()`, applies stale/selected visual states, and falls back gracefully to the built-in zero-dependency renderer (`defaultCotSymbolRenderer`) for unmapped or non-standard CoT types while keeping Spot Map shared points and emergency markers intact.
- **COP filters & summary counts**: Filter tracks by callsign/UID, authorized **Channel**, **Affiliation**, and **Freshness** (`All`, `Live`, `Stale`) alongside compact tabular counts (`F`, `H`, `N`, `U`, `Stale`). Filters update both the Tracks rail and map markers without mutating server snapshots.
- **Live Zulu DTG clock & WGS84 MGRS (`mgrs.ts`)**: Displays a live `DDHHMMZ MON YY` UTC clock in the header, a live cursor/center **MGRS + Lat/Lon** HUD with click-to-copy MGRS, and MGRS coordinates with click-to-copy in the Inspector for selected tracks, shared points, shared objects, and active emergencies.
- **Distance & Bearing ruler**: Activate **Ruler** from the map toolbar or **Measure from here** from any Inspector to measure two or more clicked points, displaying total and last-leg distance (`m`, `km`, `nm`) and true azimuth (`deg°` and `6400` NATO mils) with **Undo**, **Clear**, and `Esc` exit.
- **TOC Big Board mode**: Toggle **Big Board** (or press `Esc` to exit) to collapse the side rail and placement chrome for wall displays while preserving the Zulu DTG clock, affiliation/channel/stale summary counts, MGRS HUD, and active emergency banner.

Run the pure-Node COP unit tests and Chrome E2E suite:

```sh
node --test tools/browser-map/cop.test.ts
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/check_cop.py \
  target/debug/rusty-tak --browser-channel chrome
```

### TOC Command & AAR Playback (RT-38)

- **Live Breadcrumb Trails**: Open **Layers** and select **Trails** (`Off`, `15m`, `1h`, `4h`). Powered by `/map/api/history?format=geojson&since=<ISO>&limit=5000`, trails stay strictly scoped to the viewer's current `receive` (`OUT`) channels, follow active COP Channel, Affiliation, Freshness, and Search filters, render affiliation-colored MapLibre GeoJSON `LineString` tracks behind markers, and display a clean disabled/unconfigured state when `--history-store` is omitted.
- **Exercise / AAR Timeline Playback**: Activate **Playback** in the map toolbar (enabled when `--history-store` is configured) to open a bottom Field Atlas scrubber bar with time window (`15m`, `1h`, `4h`, `24h`), `Play` / `Pause`, speed (`1x`, `2x`, `10x`), timeline range scrubber, tabular Zulu timestamp (`DDHHMMZ MON YY · HH:MM:SSZ`), and one-click **Return to Live** (or `Esc`). Queries `/map/api/history?format=json&since=<ISO>&limit=5000` and replays positions and trails across authorized channels without interrupting live server ingestion.
- **Concentric Range Rings**: Activate **Rings** in the map toolbar and click/tap the map, or click **Range Rings** in the Inspector for any selected track, shared point/object, or active emergency. Computes geodesic rings via pure-TS `destinationPoint()` and `buildRangeRingPolygon()` in `mgrs.ts` (default `500 m, 1 km, 5 km`, with presets and editable custom radii), renders crisp rings with radius labels, and provides **Clear Rings** and `Esc` exit (mutually exclusive with Ruler and placement drafts).
- **Authenticated Channel GeoChat**: Open the **Chat** tab in the Map items rail to view recent channel-scoped GeoChat messages (`GET /map/api/chat`, strictly filtered to the caller's current `receive` grants) from both inbound authorized mTLS/UDP `b-t-f` CoT events and browser TOC broadcasts. Users with `send` (`IN`) grants can broadcast via `POST /map/api/chat` (mTLS, same-origin `Origin` CSRF check, `Content-Type: application/json`, strict unknown-field rejection, 1–500 char message bounds, strict XML escaping, ATAK-compatible `b-t-f` CoT relay fan-out scoped to the target channel, and sanitized `audit_v1` `browser_chat` logging with `actor=peer` and zero message-body leakage). Viewers without `send` grants see a clean read-only notice.

Run the Wave 3 Chrome E2E verification:

```sh
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/check_toc_wave3.py \
  target/debug/rusty-tak --browser-channel chrome
```

### TOC Video Feed Drawer & Admin Health (RT-39)

- **Map Video Feeds drawer (`GET /map/api/videos`)**: Open the **Video** tab in the Map items rail to browse active video feeds strictly filtered to the viewer's current `receive` (`OUT`) channel grants (`Cache-Control: no-store`). Shows `alias`, `protocol`, `channel`, `url`, `updatedAt`, and a `44 px` **Copy URL** button with confirmation toast. Optional muted `<video controls muted playsinline>` preview is enabled **only** for browser-compatible same-origin HTTP/HTTPS streams under the strict workspace CSP (`media-src 'self'`); RTSP/SRT/RTMP and cross-origin streams display `"Open in ATAK / VLC — Copy URL"`. When `--video-store` is omitted, `/map/api/videos` returns `{ configured: false, feeds: [] }` and the drawer renders a clean unconfigured fallback.
- **Admin Federation & Ingest Health (`GET /map/api/admin/health`)**: Open **Admin → Health** to inspect pinned federation configuration and live peer link state (`Connected` / `Disconnected` / `Not configured`), loopback `--udp-ingest` bind/identity and accepted/denied/malformed counters, and the **Stores & Retention** table for `devices`, `history`, `videos`, `emergencies`, `missions`, `packages`, `profiles`, and `plugins` (tabular item/active counts, SQLite + WAL/SHM byte sizes without leaking host paths, and retention/max-age policies). Poll reads emit `audit_v1` to stderr only so periodic 5-second Admin Console refreshes never evict the 500-entry in-memory audit ring.

Run the Wave 4 Chrome E2E verification:

```sh
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/check_toc_wave4.py \
  target/debug/rusty-tak --browser-channel chrome
```

## Shared points

A coordinator can share a named point with exactly one channel. Initialize a point store once, then start the server with it alongside the map listener:

```sh
target/debug/rusty-tak point init --store /private/tak/points.sqlite
target/debug/rusty-tak ... --map-bind 127.0.0.1:8444 --map-assets tools/browser-map/dist \
  --point-store /private/tak/points.sqlite
```

In the map toolbar, select **Share a point** and choose a Spot Map color. Click or tap the map to drop a draft pin with a default name. Drag the pin to adjust its location or select **Rename** to change its name. Choose an authorized channel and review the local and UTC expiry, then select **Share to** that channel. The server stores the expiry displayed at submission. It accepts an expiry from one minute to seven days ahead and at most 256 active points.

A shared point is delivered to native clients as a non-archived `b-m-p-s-m` spot marker. It uses the point's name as its callsign, the expiry as its CoT stale time, and the selected Spot Map color for the icon path and ARGB detail. Points from existing stores default to red. The relay delivers the event live to every connected session that currently has receive access on the channel and replays it on join or reconnect while the point is active. Every delivery and replay rechecks that receive grant, and the writer drops a replayed point that was withdrawn meanwhile. The browser lists active points the viewer can receive, plus the viewer's own.

A point stops being active at its expiry or when withdrawn. To withdraw a point, its creator selects it in the list or on the map, chooses **Withdraw** in the inspector, then confirms. The creator needs send access to the channel. In either case the server sends a TAK delete (`t-x-d-d` with `__forcedelete`) to connected receivers. It repeats that delete for 24 hours to sessions that join, so a returning client drops its copy. The store keeps the original expiry and the withdrawal time, so a restart neither extends nor restores a point. `rusty-tak point list --store PATH` prints each point's state.

Write requests must be same-origin JSON (`Origin` matching `Host`, `Content-Type: application/json`), because browsers also attach the client certificate to cross-site requests. [Map interaction walkthrough](../../docs/evidence/map-point-dropper/README.md) · [Original RT-28j results](../../docs/evidence/rt-28j/README.md)

```sh
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/shared_points.py \
  target/debug/rusty-tak --evidence /tmp/rt-28j
```

The full walkthrough takes about six minutes because it includes a five-minute expiry and a late join. Use `--placement-only` for the short Chrome check of point placement, dragging and live resize with three authenticated tracks. Pass `--openssl` with OpenSSL 3 if the system CLI is LibreSSL, and `--basemap DIR` to load tiles. The full walkthrough records 503 responses and failed tracks polls in `walkthrough.json` and fails on other console errors. To include ATAK, pass `--native-ca-dir`, `--native-client`, `--cot-port`, `--adb` and `--pause`. The harness then grants the device's certificate receive access, restarts ATAK at each case and waits for a `continue-NAME` file before moving on. That leaves time to navigate ATAK and capture its screen.

## Shared objects

With the same `--point-store`, use **Share an object** to choose Polygon, Route, or Location. Click or tap to add vertices or waypoints in order. With focus on the map, Enter uses the center. Undo removes the last vertex or waypoint. For a Location, select another position to move it. Rename the draft if needed, choose one channel, and review the local and UTC expiry before sharing. Open **Shared objects** or select an object on the map to inspect its coordinates, channel, expiry and any withdrawal action. A temporary loss of the map feed hides shared content and preserves the draft. If the viewer reconnects with the selected send grant missing, the draft keeps its channel and Share stays disabled until that grant returns or the viewer chooses another authorized channel.

Polygons take 3–32 distinct vertices and close automatically. Routes take 2–32 ordered waypoints with distinct adjacent positions and different start and end positions. A Location takes one coordinate. Object coordinates use six decimal places within the browser's Web Mercator extent, and edges crossing the date line are refused. The server allows up to 256 active objects in addition to the point limit. On startup it adds a separate table inside an installed point store.

The browser reads objects in `sharing.objects` from `GET /map/api/tracks`. To share, send same-origin JSON to `POST /map/api/objects` with `kind` (`polygon`, `route`, or `location`), `name`, `vertices` (ordered objects with `latitude` and `longitude`), `channel`, and `expiresAt` (Unix seconds). The creator can send `POST /map/api/objects/{uid}/withdraw` while they have send access. Object deletes stay eligible through the original expiry or the 24-hour post-end window, whichever lasts longer. Spot Map deletes keep their existing 24-hour window. Object deletes are sent on join and retried once after five seconds so a still-authorized client has time to load its local archive. Both passes page through stored deletes and yield to queued live CoT. Ordinary CoT can reference a managed object. Writes targeting managed objects and waypoints require the issuing server, and pinned federation peers can forward objects and deletes from their own stores over the configured channel. ATAK 5.5.1.8 can keep previously delivered shapes and routes in its archive after receive access is revoked. [Results and reproduction](../../docs/evidence/browser-map-sharing/README.md)

## Visibility and retention

A track is visible if its authenticated publisher had send permission on a channel when it published and still has send permission on that same channel, and the viewer currently has receive permission there. New receive grants can show recent positions already published to that channel. A change to the publisher’s grants cannot transfer an older position into a different channel. CoT UIDs and client-supplied channel fields are event data. Different publishers can use the same UID without replacing one another’s tracks.

The API rechecks policy on each request, sends only the authorized snapshot, and sets `Cache-Control: no-store`. The browser polls every second and clears inaccessible tracks on the next completed poll. Policy changes affect later responses after the authorization check. The newest 512 positions are held in memory. A position is current until its CoT stale time or 120 seconds after receipt, whichever comes first. After that it remains listed as a last report, marked `current: false`, for up to one hour after receipt. Last reports pass the same channel check as current reports, so revoking the viewer’s receive grant or the publisher’s send grant hides them. The browser lists last reports first and shows the report time, its age and the CoT stale time when selected. The one-hour retention and the browser’s last-report styling are provisional; see the [browser map plan](../../docs/browser-map-plan.md#milestone-1--offline-team-overview). The projection skips publishers with more than 128 send grants. This implementation is read-only and covers local publications to the CoT listener. Restart clears the projection.

## Verify channel isolation

Run the harness against the built binary. It creates a private temporary CA and device store, and uses ephemeral ports.

```sh
python3 tools/browser-map/check_isolation.py target/debug/rusty-tak
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/check_isolation.py \
  target/debug/rusty-tak --browser-channel chrome
```

Use `--openssl /path/to/openssl` if the system CLI lacks `req -addext`. The browser check requires Chrome and uses separate Playwright contexts with distinct TLS client certificates.

## Offline team overview walkthrough

[`team_overview.py`](team_overview.py) runs the RT-28i coordinator walkthrough in Chrome against a prepared basemap and a local-network map address. Three synthetic teammates report; BIRCH stops while ASH and CEDAR continue. The check identifies BIRCH from the overview, selects it once, searches for CEDAR, and confirms that the last report follows channel authorization. It blocks every browser request outside the map origin and writes screenshots and `walkthrough.json` to the evidence directory.

```sh
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/team_overview.py \
  target/debug/rusty-tak --basemap /private/tak/basemap --host 192.168.1.10 --evidence /tmp/rt-28i
```

[Recorded results](../../docs/evidence/rt-28i/README.md)
