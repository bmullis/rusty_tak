# Rusty TAK browser map prototype

This preview tests whether a browser can show the live synthetic tracks from the Rusty TAK sandbox alongside ATAK. Effect UI manages the track list, controls and selection. MapLibre renders the map and requests tiles directly from [USGS The National Map](https://www.usgs.gov/programs/national-geospatial-program/national-map). Hide imagery to use the plain background while retaining live tracks.

## Run it

Use Python 3.11 or later, Node 24 and pnpm 12. Build and run from this directory.

```sh
pnpm install --frozen-lockfile --ignore-scripts
pnpm build
python3 bridge.py --credentials "$HOME/.local/share/rusty-tak/sandbox"
```

Open [the local map](http://127.0.0.1:29445/). The bridge expects the existing sandbox on loopback port 29789 with a server certificate valid for `localhost`. The credential directory must contain `ca.pem`, `viewer.pem` and `viewer.key`. The viewer certificate must have client authentication usage, be enabled in the sandbox device store, and have a receive-only grant for the sandbox channel. Keep the private key outside Git.

The browser reads the latest locations for the three synthetic sandbox track IDs once a second. The bridge clears its in-memory tracks when the upstream connection drops and omits expired positions. It listens on loopback only, and access is local to the machine. The preview uses a pinned Effect UI snapshot.

## Verified

The locked dependency install, TypeScript check and production build passed. The live sandbox returned three stable track IDs with advancing timestamps and changing coordinates over two samples. Orca rendered the imagery and the three map markers. Filtering to Bravo showed one matching list row, selecting it opened live coordinates, and the imagery toggle and fit control responded. The bridge returned HTTP 403 for a foreign Host header.
