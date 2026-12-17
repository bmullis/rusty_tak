# Rusty TAK

Rusty TAK is a Team Awareness Kit server written in Rust. It relays Cursor on Target (CoT) events over mutually authenticated TLS, supports directional channel permissions, and includes a browser map for live tracks.

## Try it locally

Install Rust via rustup, Python 3.11 or later, Node.js 24, pnpm 12, and OpenSSL 3. The quickstart has been tested on Apple silicon macOS.

From the repository root, run:

```sh
./tak doctor
./tak up --demo --imagery
./tak map --open
```

The launcher builds Rusty TAK and the browser map, creates temporary credentials, and starts a loopback server in the background. The map opens with three moving synthetic tracks. Omit `--imagery` for a plain background without requests to the imagery provider.

Send your own marker, then reuse its UID to move it:

```sh
./tak send "CAMP ALPHA" --lat 35.003 --lon -109.992 --uid camp-alpha
./tak send "CAMP ALPHA" --lat 35.005 --lon -109.990 --uid camp-alpha
```

Use `./tak status` to find the map link or check the server. Use `./tak down` to stop it and remove the workspace’s temporary credentials and data. The [CLI guide](docs/local-cli.md) covers separate workspaces, JSON output, and connecting MCP clients.

## Connect TAK clients

For a server that uses your own certificates and device store, build the Rust executable:

```sh
cargo build --locked
```

Initialize the store, register clients, and assign send or receive grants using the [device access](docs/device-access.md) and [channel setup](docs/channels.md) guides. Then start the listener:

```sh
target/debug/rusty-tak \
  --bind 127.0.0.1:8089 \
  --cert /path/to/server.pem \
  --key /path/to/server.key \
  --client-ca /path/to/client-ca.pem \
  --device-store /path/to/devices.sqlite
```

Configure each client for TLS using a server hostname covered by the certificate. The client must trust the server’s CA and present its own registered client certificate and private key. Add `--encoding tak-v1` to enable TAK Protocol v1 negotiation alongside the default XML stream.

- [Certificate enrollment and renewal](docs/enrollment.md)
- [Authenticated browser map](tools/browser-map/README.md)
- [Data packages](docs/data-packages.md) and [missions](docs/missions.md)
- [Backup and restore](docs/state-recovery.md)
- [Tested client versions and workflows](docs/parity.md)

## Contribute

Contributions to the Rust server, browser map, CLI, and documentation are welcome. When reporting a bug or compatibility issue, include the Rusty TAK revision, client version, and steps to reproduce it with synthetic data. Before submitting a change, run:

```sh
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

For browser map changes, also run:

```sh
cd tools/browser-map
pnpm install --frozen-lockfile --ignore-scripts
pnpm build
```

The [browser map guide](tools/browser-map/README.md#verify-channel-isolation) and [CLI guide](docs/local-cli.md#verification) include integration checks with disposable local credentials.

## License

Rusty TAK is dual-licensed under `MIT OR Apache-2.0`:

- MIT License ([LICENSE-MIT](LICENSE-MIT))
- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

Third-party notices included in the repository are preserved alongside their files, including Matt Pocock's agent skills license ([.agents/skills/LICENSE-mattpocock.md](.agents/skills/LICENSE-mattpocock.md)).
