# Rusty TAK

Rusty TAK is an early-stage Rust server project for Team Awareness Kit clients. The first milestone is for two authenticated clients to exchange a Cursor on Target (CoT) event in a local test environment. The executable accepts authenticated CoT streams on a loopback TLS listener; relay is a subsequent ticket. Open-source license selection is open.

| Start here | Purpose |
| --- | --- |
| [Roadmap](docs/roadmap.md) | Delivery stages, unattended execution and release criteria |
| [Backlog](docs/backlog.md) | Pick the next task and find its acceptance criteria |
| [Server parity](docs/parity.md) | Compare observable behavior and track client test results |
| [Government requirements](docs/government.md) | Scope the deployment and map applicable requirements to evidence |
| [Contributor instructions](AGENTS.md) | Find the repository skills and update the local records |

## Build and test

From the repository root, run:

```sh
cargo build --locked
cargo test --locked
cargo run --locked -- --version
```

Verified with rustc and Cargo 1.94.1 on Apple silicon macOS. The root Cargo package builds the `rusty-tak` executable from `src/main.rs`. Its startup test in `tests/startup.rs` runs the compiled binary. The separate Python tools in `tools/reference/` exercise the reference server.

## Authenticated listener

Supply an explicit loopback socket address and PEM files (keep private keys outside the repository):

```sh
cargo run --locked -- --bind 127.0.0.1:8089 --cert /path/to/server.pem --key /path/to/server-key.pem --client-ca /path/to/client-ca.pem
```

The certificate file contains the server leaf followed by any intermediate certificates. The key must be an unencrypted supported PEM private key matching the leaf. The client trust bundle contains the trusted client CA certificates. Clients must validate the server certificate and present a valid client-authentication certificate from that trust bundle. Missing or invalid client certificates are rejected before event handling. Invalid configuration exits nonzero with context. `--help` prints usage; `--version` prints the package version.

Each session has a separate thread and ten-second socket read/write inactivity timeouts. A framing or TLS error closes that session. Accepted events currently produce only a byte-count message; the library handler receives the authenticated leaf certificate DER and original event bytes. There is no relay, certificate revocation list or session-count limit yet. Optional persistent device authorization is described in the [operator guide](docs/device-access.md). See [RT-01 evidence](docs/evidence/rt-01-mtls.md).

## CoT stream reader

Wrap a blocking byte source with `rusty_tak::CotReader::new(source)` and iterate over its results. Each successful item contains one event's original bytes, including its optional XML declaration and unknown detail elements. The reader returns as soon as the root `event` closes. Adjacent events need no delimiter.

The inclusive per-frame limit is **1 MiB (1,048,576 bytes)**, counted from the opening markup through the final `>`. Whitespace between frames is discarded. The reference format uses UTF-8 without a BOM. Comments or processing instructions before a root belong to the following frame and require that frame to complete. A framing error ends the iterator. CoT field and schema validation are separate from framing.
