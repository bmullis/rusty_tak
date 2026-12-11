# Rusty TAK

Rusty TAK is an early-stage Rust server project for Team Awareness Kit clients. The first milestone is for two authenticated clients to exchange a Cursor on Target (CoT) event in a local test environment. The executable relays authenticated CoT streams on a bounded loopback TLS listener. Open-source license selection is open.

| Start here | Purpose |
| --- | --- |
| [Roadmap](docs/roadmap.md) | Delivery stages, unattended execution and release criteria |
| [Backlog](docs/backlog.md) | Pick the next task and find its acceptance criteria |
| [Server parity](docs/parity.md) | Compare observable behavior and track client test results |
| [Certificate enrollment](docs/enrollment.md) | Provision scoped credentials, issue and renew client certificates |
| [Missions](docs/missions.md) | Create channel-scoped missions and persist certificate-bound subscriptions |
| [State recovery](docs/state-recovery.md) | Back up all local stores and restore without overwriting the previous dataset |
| [Government requirements](docs/government.md) | Scope the deployment and map applicable requirements to evidence |
| [Contributor instructions](AGENTS.md) | Find the repository skills and update the local records |

## Start a local workspace

From the repository root, with Rust, Python 3.11+, Node 24, pnpm 12 and OpenSSL 3 installed:

```sh
./tak doctor
./tak up --demo --imagery
./tak map --open
```

The CLI builds the server and map, provisions temporary credentials, and starts the workspace in the background. Send a test marker with `./tak send EXAMPLE --lat 35.002 --lon -109.994`, check it with `./tak status`, and stop it with `./tak down`.

Agents can use the same workspace via `./tak mcp`. See the [CLI and MCP guide](docs/local-cli.md) for setup and examples.

## Build and test

From the repository root, run:

```sh
cargo build --locked
cargo test --locked
cargo run --locked -- --version
```

Verified with rustc and Cargo 1.94.1 on Apple silicon macOS. Python 3.11+ is required for the backup/restore mission integration check. The root Cargo package builds the `rusty-tak` executable from `src/main.rs`. Its startup test in `tests/startup.rs` runs the compiled binary. The separate Python tools in `tools/reference/` exercise the reference server.

## Authenticated listener

Supply an explicit loopback socket address and PEM files (keep private keys outside the repository):

```sh
cargo run --locked -- --bind 127.0.0.1:8089 --cert /path/to/server.pem --key /path/to/server-key.pem --client-ca /path/to/client-ca.pem
```

The certificate file contains the server leaf followed by any intermediate certificates. The key must be an unencrypted supported PEM private key matching the leaf. The client trust bundle contains the trusted client CA certificates. Clients must validate the server certificate and present a valid client-authentication certificate from that trust bundle. Missing or invalid client certificates are rejected before event handling. Invalid configuration exits nonzero with context. `--help` prints usage; `--version` prints the package version.

Authenticated sessions relay original events to the other members of one ephemeral channel. A framing or TLS error closes that session. The library handler receives the authenticated leaf certificate DER and original event bytes. There is no event persistence or certificate revocation list yet. Optional persistent device authorization is described in the [operator guide](docs/device-access.md). See [RT-02 evidence](docs/evidence/rt-02-two-client-relay.md).

Add `--encoding tak-v1` to advertise TAK version 1 and negotiate protobuf per
session. Clients that make no request keep XML; the default `--encoding xml`
retains the existing XML-only stream. Negotiated binary events are decoded to
CoT XML for the handler and XML recipients. Conversion requires the TAK event,
timestamp and point fields; XML lacking those fields is dropped only for
binary recipients. [RT-28a evidence](docs/evidence/rt-28a-encodings.md) records
the source-derived contract and bounds. The
[live official-reference comparison](docs/evidence/rt-28a-live/README.md) records
negotiation lifecycle differences; actual-client qualification remains open.

The optional [authenticated browser map](tools/browser-map/README.md) shows live local CoT tracks using the viewer’s client certificate and receive grants.

The local `directory` operator command can bind an existing certificate identity to verified LDAP authentication and expiring group permissions. See the [configuration, refresh rule and qualification limits](docs/evidence/rt-28b/README.md); opt-in fresh CoT/HTTPS admission is qualified locally, while reference parity and directory-backed enrollment remain open.

The executable uses `server::Limits::default()`:

| Resource | Default policy |
| --- | --- |
| Concurrent connections | 64 total, including incomplete TLS handshakes; excess sockets close before a session thread is created |
| TLS handshake | 10 seconds total, including partial reads and writes |
| Frame | 1 MiB encoded bytes and 10 seconds from the first markup byte to complete an event; idle time and whitespace between events do not start the deadline, and partial input does not renew it |
| Recipient queue | 16 complete events plus one event being written; a full queue disconnects only that recipient |
| Socket writes | 10 seconds per blocking write operation |

Each admitted connection uses one session thread and each authenticated connection adds one writer thread. With a device store enabled, each authorized session also has one policy watcher thread that is stopped and joined on session cleanup. Queued payloads share immutable frame storage; frame and connection bounds also bound queued payload memory (conservatively 64 × 17 MiB, plus parser, TLS, socket and thread overhead). This is a bound on application resources, not an RSS budget or a cap on the operating system's listen backlog.

Authenticated XML heartbeat events (`type="t-x-c-t"` on the event root) are echoed only to their originating session, matching the observed OpenTAKServer 1.7.0 behavior. Replies use the same bounded queue, write timeout and authorization checks as relayed events. They are not broadcast. This keeps ATAK's inbound heartbeat timer satisfied without treating idle time as an incomplete frame. See [RT-06a evidence](docs/evidence/rt-06a-idle-atak.md).

Library callers can pass nonzero custom `server::Limits` to `server::serve`; there are no command-line overrides yet. Pass an optional device store to enforce admission and inbound/outbound event authorization. Set its shared stop flag to close the listener and all session sockets, then join all workers before returning. The CLI retains process-level termination; signal-driven graceful shutdown is not wired into its argument/authentication startup code. See [RT-03 evidence](docs/evidence/rt-03-session-limits.md) for listener shutdown/restart and adversarial-client checks.

## CoT stream reader

Wrap a blocking byte source with `rusty_tak::CotReader::new(source)` and iterate over its results. Each successful item contains one event's original bytes, including its optional XML declaration and unknown detail elements. The reader returns as soon as the root `event` closes. Adjacent events need no delimiter.

The inclusive per-frame limit is **1 MiB (1,048,576 bytes)**, counted from the opening markup through the final `>`. Whitespace between frames is discarded. The reference format uses UTF-8 without a BOM. Comments or processing instructions before a root belong to the following frame and require that frame to complete. A framing error ends the iterator. CoT field and schema validation are separate from framing.
