# Rusty TAK

[![CI](https://github.com/bmullis/rusty_tak/actions/workflows/ci.yml/badge.svg)](https://github.com/bmullis/rusty_tak/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/rusty-tak.svg)](https://crates.io/crates/rusty-tak)
[![docs.rs](https://docs.rs/rusty-tak/badge.svg)](https://docs.rs/rusty-tak)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

Rusty TAK is a Team Awareness Kit (TAK) server written in Rust. It relays Cursor on Target (CoT) events over mutually authenticated TLS, enforces directional channel permissions, and ships with a low-light browser map and integrated Operator Admin Console.

> **Status (`0.3.0`):** Verified in CI on Linux (Ubuntu 24.04) and locally on macOS (Apple silicon), with live client interoperability verified against **ATAK-CIV `5.5.1.8`**. WinTAK and iTAK verification remain pending — see [server parity](docs/parity.md) for tested workflows and evidence, and [CHANGELOG.md](CHANGELOG.md) for release notes.

![Rusty TAK low-light browser map showing synthetic MIL-STD-2525D/E tracks and a shared point on dark topographic imagery with COP filters, Zulu DTG clock, Live · SSE status, MGRS readout HUD, and Track Inspector](docs/images/browser-map.png)

![Rusty TAK integrated Operator Admin Console and S6 Exercise Admin showing live sessions, synthetic devices with certificate expiry badges, directional channel grants, full navigation rail, and device inspector](docs/images/admin-console.png)

## Capabilities

- **Mutual TLS CoT relay & TAK Protocol v1:** Streams CoT XML and negotiates TAK Protocol v1 protobuf (`--encoding tak-v1`) with strict certificate verification, session limits, and audit logging.
- **Loopback-only UDP CoT ingest:** Opt-in loopback UDP bridge (`--udp-ingest` + `--udp-ingest-identity`) for local sensor gateways (ADS-B, AIS, mesh bridges) with per-datagram fail-closed channel authorization ([UDP ingest guide](docs/udp-ingest.md)).
- **Prebuilt releases, Docker & Compose:** Multi-stage OCI container image, Docker Compose stack, loopback `/readyz` readiness probe, and checksummed GitHub Release archives ([deployment guide](docs/deployment.md)).
- **CoT track history & KML/GeoJSON export:** Opt-in SQLite WAL track persistence (`--history-store`, `--history-retention-hours`) with bounded retention, channel-scoped `/map/api/history` KML/GeoJSON/JSON exports, Admin Console visibility, and CLI export/prune subcommands ([track history guide](docs/track-history.md)).
- **Channel-scoped video feed catalog (`/Marti/vcm`):** Opt-in SQLite WAL video feed catalog (`--video-store`) serving ATAK-compatible `/Marti/vcm` XML over mTLS with directional channel isolation, strict URL scheme & credential validation, browser Map Video Feeds drawer, Admin Console management, and CLI subcommands ([video feeds guide](docs/video-feeds.md)).
- **Persistent active emergency alerts:** Opt-in SQLite WAL emergency store (`--emergency-store`, `--emergency-max-age-secs`) persisting active `<emergency>` CoT alerts across restarts, replaying to late-joining authorized mTLS clients, enforcing channel-scoped cancellation, and rendering an accessible low-light alert banner in the browser map ([emergencies guide](docs/emergencies.md)).
- **Channel-scoped geofencing & alert rules:** Opt-in SQLite WAL polygon geofence engine (`--geofence-store`) evaluating live mTLS XML, TAK Protocol v1, and loopback UDP tracks by channel and CoT affiliation, pushing live acknowledgeable breach banners over SSE, and optionally broadcasting channel-scoped TAK `b-a-g` CoT alerts ([geofences guide](docs/geofences.md)).
- **Directional channels:** Fine-grained per-device send (`IN`), receive (`OUT`), or bidirectional channel grants enforced atomically in SQLite.
- **Authenticated browser map & TOC COP:** Low-light Field atlas map (`MapLibre GL` + `@effect/ui`) with MIL-STD-2525D/E symbology (`@mil-std-icons/core`), MGRS readout, ruler and range rings, Zulu clock, Big Board, breadcrumb trails, AAR playback, channel GeoChat, Video Feeds drawer, offline dark topographic basemaps, and expiring shared points, polygons, routes, and Locations synced with ATAK.
- **Integrated Operator Admin Console & S6 Exercise Admin (`Map | Admin`):** Built into the browser workspace for CLI-designated admins (`device set-admin`), covering Overview metrics, live sessions with force-disconnect, bulk device grants/status, channel templates, batch enrollment & ATAK onboarding ZIPs, certificate/enrollment expiry radar, Federation & Ingest Health, Missions, Data Packages, Device Profiles, ATAK Plugins, and a filterable `audit_v1` log with JSONL/CSV export ([admin guide](docs/browser-admin.md)).
- **Certificate enrollment & renewal:** Marti-compatible CSR signing and renewal over HTTPS with one-time salted PBKDF2-HMAC-SHA256 enrollment secrets ([enrollment guide](docs/enrollment.md)).
- **Directory / LDAP admission:** Optional directory-backed enrollment and admission controls (cached or fresh verification).
- **Missions & Data Sync:** Mission creation, channel binding, subscriptions, and reconnect change synchronization ([missions guide](docs/missions.md)).
- **Data packages, device profiles & ATAK plugins:** Content-addressed ZIP package uploads/downloads, per-device profile delivery, and a channel-scoped ATAK plugin catalog ([packages](docs/data-packages.md) · [plugins](docs/plugin-catalog.md)).
- **Federation v2:** Bidirectional synthetic CoT federation over TLS with group-policy enforcement ([parity evidence](docs/parity.md)).
- **Local CLI & stdio MCP server:** One-command disposable local workspaces (`./tak`) and MCP tools (`tak_doctor`, `tak_up`, `tak_status`, `tak_send`, `tak_down`) for local development and agent workflows ([CLI & MCP guide](docs/local-cli.md)).

## Try it locally

Install Rust via [rustup](https://rustup.rs/), Node.js 24, pnpm 12, and OpenSSL 3, then install the frozen TypeScript tooling dependencies (`pnpm --dir tools/ts install --frozen-lockfile --ignore-scripts`). The local launcher works on **macOS and Linux**.

From the repository root, run:

```sh
./tak doctor
./tak up --demo --imagery
./tak map --open
```

`./tak up --demo` builds Rusty TAK and the browser workspace, creates temporary loopback credentials, and starts a background server with three moving synthetic tracks and the integrated **Admin** workspace enabled (`Map | Admin`). Omit `--imagery` for a plain dark background without external tile requests.

Send your own marker, then reuse its UID to move it:

```sh
./tak send "CAMP ALPHA" --lat 35.003 --lon -109.992 --uid camp-alpha
./tak send "CAMP ALPHA" --lat 35.005 --lon -109.990 --uid camp-alpha
```

Use `./tak status` to inspect the running server and map link, and `./tak down` to stop it and remove temporary credentials and data. See the [CLI & MCP guide](docs/local-cli.md) for isolated workspaces, JSON output, and MCP setup.

## Connect TAK clients

For a server backed by your own certificates and SQLite stores, install the published binary from crates.io or build it from source:

```sh
cargo install rusty-tak
# or from a local checkout:
cargo build --locked
```

Initialize the store, register client certificates, and assign directional channel grants using the [device access](docs/device-access.md) and [channel setup](docs/channels.md) guides, then start the listener:

```sh
target/debug/rusty-tak \
  --bind 127.0.0.1:8089 \
  --cert /path/to/server.pem \
  --key /path/to/server.key \
  --client-ca /path/to/client-ca.pem \
  --device-store /path/to/devices.sqlite
```

Configure each TAK client for mutual TLS using a server hostname covered by the server certificate. The client must trust the server CA and present a registered client certificate and private key. Add `--encoding tak-v1` to enable TAK Protocol v1 negotiation alongside the default XML stream.

### Rust client examples

Two self-contained mTLS client examples live under [`examples/`](examples/) and support both XML and TAK Protocol v1 (`--tak-v1`):

```sh
# Receive CoT events (add --tak-v1 to negotiate TAK Protocol v1 protobuf)
cargo run --locked --example cot_listener -- \
  --addr 127.0.0.1:8089 --server-name localhost \
  --ca /path/to/server-ca.pem --cert /path/to/listener.pem --key /path/to/listener.key

# Send a CoT marker and wait for the session heartbeat echo
cargo run --locked --example cot_sender -- \
  --addr 127.0.0.1:8089 --server-name localhost \
  --ca /path/to/server-ca.pem --cert /path/to/sender.pem --key /path/to/sender.key \
  --uid rust-example-01 --callsign RUST-ALPHA --lat 35.003 --lon -109.992
```

## Documentation

Browse the full [documentation index](docs/README.md) for operator guides, architecture decisions, and interoperability evidence:

- [Changelog](CHANGELOG.md)
- [Documentation index](docs/README.md)
- [Deployment guide](docs/deployment.md) (prebuilt binaries, Docker, and Compose)
- [Operator Admin Console](docs/browser-admin.md)
- [Authenticated browser map](tools/browser-map/README.md)
- [Certificate enrollment and renewal](docs/enrollment.md)
- [Data packages](docs/data-packages.md) and [missions](docs/missions.md)
- [Loopback-only UDP CoT ingest](docs/udp-ingest.md)
- [CoT track history & KML/GeoJSON export](docs/track-history.md)
- [Channel-scoped video feed catalog (`/Marti/vcm`)](docs/video-feeds.md)
- [Persistent active emergency alerts](docs/emergencies.md)
- [Channel-scoped geofencing & alert rules](docs/geofences.md)
- [Backup and restore](docs/state-recovery.md)
- [Tested client versions and workflows](docs/parity.md)

## Contributing & Security

- Read [CONTRIBUTING.md](CONTRIBUTING.md) for prerequisites, build/test commands, and our synthetic-data-only policy.
- Read [SECURITY.md](SECURITY.md) before reporting a vulnerability (**do not open public issues for security bugs**).
- Participation is governed by our [Code of Conduct](CODE_OF_CONDUCT.md).

## License

Rusty TAK is dual-licensed under `MIT OR Apache-2.0`:

- MIT License ([LICENSE-MIT](LICENSE-MIT))
- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

Third-party notices included in the repository are preserved alongside their files, including Matt Pocock's agent skills license ([.agents/skills/LICENSE-mattpocock.md](.agents/skills/LICENSE-mattpocock.md)).
