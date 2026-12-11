# Authenticated browser map

The Rusty TAK browser map shows recent local Cursor on Target positions, with track search, selection, an operator-prepared offline basemap or optional remote imagery. It lists a teammate whose reports have stopped, with its last report. Effect UI manages the workspace and MapLibre renders the map.

## Try it with synthetic tracks

From the repository root, with Python 3.11+, Node 24, pnpm 12, Cargo and OpenSSL 3 available:

```sh
python3 tools/browser-map/demo.py
```

On the first run, the launcher downloads dependencies and builds the app. Open the printed URL in a browser. Three markers move around a synthetic site every two seconds. Add `--imagery` to load satellite tiles from USGS. On macOS, the launcher also checks common Homebrew paths for OpenSSL. Pass `--openssl /path/to/openssl` if OpenSSL is elsewhere.

The demo uses a temporary CA and an isolated device store. A private loopback link gives the browser a read-only session without installing any certificates. The demo forwards map requests to Rusty TAK using its own receive-only certificate and publishes only generated tracks. Press Ctrl+C to stop the server and delete its temporary credentials. Build outputs remain cached locally.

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
python3 tools/browser-map/prepare_basemap.py --name 'Exercise area' \
  --bounds=-110.02,34.975,-109.95,35.03 --min-zoom 11 --max-zoom 16 --out /private/tak/basemap
```

The default source is the public-domain USGS National Map topographic service, which labels roads and named features. The tool refuses more than 2,000 tiles. Start the server with `--map-basemap /private/tak/basemap` instead of `--map-tiles`. The browser then requests only same-origin `/map/basemap/{z}/{x}/{y}` tiles, authorized like the rest of the map, and needs no internet access. The directory holds `metadata.json` (name, attribution, bounds, zoom range and `png` or `jpg` format) and `{z}/{x}/{y}` tile files. The server rejects out-of-range tile paths and files that resolve outside the directory.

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
