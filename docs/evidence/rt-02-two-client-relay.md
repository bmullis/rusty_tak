# RT-02 two-client relay evidence

Observed 2026-12-09 in `/Users/brian/orca/workspaces/rusty_tak/rt-02-two-client-relay`, Darwin arm64, with rustc 1.94.1 (`e408947bf 2026-03-25`) and Cargo 1.94.1 (`29ea6fb6a 2026-03-24`). Baseline: `a5495167781aa38c142686f90e00feb1c2f4b33a`; implementation snapshot is the commit introducing this evidence file. Cargo.lock is unchanged (rustls 0.23.48, quick-xml 0.41.0, rcgen 0.14.12).

## Configuration and scripted clients

The integration test launches the compiled `rusty-tak` executable with `--bind 127.0.0.1:22089 --cert server.pem --key key.pem --client-ca ca.pem`. Port 22089 is dedicated to this check, distinct from QA 18089 and RT-04 24089; it must be free. Other existing tests retain their OS-assigned loopback ports. The process is killed and waited on by the test's cleanup guard.

The existing Rust test fixture generates a private CA, localhost server certificate and separate synthetic client certificates in a temporary directory. Client verification of the server certificate and hostname remains enabled. No keys or personal device data are committed. The TEST-001 event is embedded in `tests/mtls.rs`: latitude 33.4484, longitude -112.0740, synthetic contact, unknown nested detail, entity escaping, CDATA, XML declaration and deliberately mixed attribute quotation. Scripted clients use rustls, not a TAK application build.

## Commands and observations

From the workspace root:

```sh
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
git diff --check
```

All checks exited 0. The locked suite passed 11 integration tests: six framing tests, four TLS/executable tests and one version test. Clippy emitted no warnings.

The new executable test is `executable_relays_original_frames_in_order_and_reconnects_without_replay` in `tests/mtls.rs`. An accepted readiness event establishes recipient membership before the sender transmits; the test does not rely on a handshake-completion sleep.

| Check | Expected and observed |
| --- | --- |
| Split TEST-001 | First half flushed separately; recipient receives no partial event during a 150 ms read window. After the second half, exact byte equality proves unchanged UID, coordinates, unknown detail, declaration and lexical representation. |
| Concatenation | One application write contains TEST-001 followed by a distinct second event with the same UID. Recipient reads both exact frames in the original order. |
| Disconnect/reconnect | Recipient abruptly closes its socket; sender publishes an offline event and stays connected. Recipient reconnects with its original certificate, receives no replay, then receives the exact fresh event once with no extra bytes during a 150 ms read window. |
| Session routing | Sender receives no echo. An additional connection using the sender's certificate receives the next event alongside the other recipient. Certificate identity does not collapse distinct sessions; UIDs remain event data. |
| Authentication | A missing-certificate connection cannot publish to an active recipient. Existing tests still reject missing, expired and foreign-CA certificates and compare authenticated callback identities to verified leaf DER. The relay uses the same authentication helper before registration. |
| Regression | Existing CLI/configuration checks, accepted-event log behavior, version output, framing limits and authentication tests all remain passing. |

## Implementation and limits

Each authenticated session joins one ephemeral local channel, with identity taken from its verified leaf certificate DER. Publishing uses original framed bytes, with no CoT parse/serialize transformation. A per-session FIFO writer sends to every other registered session. Removal and reconnect create separate memberships; there is no event history or replay. Recipient disconnect or write failure closes only that session. A sender disconnect removes its membership without closing other recipients.

The existing 1 MiB frame bound and ten-second inactivity/write timeouts remain. A short 25 ms socket read timeout allows the reader and writer to share TLS state; the reader adapter retries those short timeouts without losing a partially parsed frame and retains a ten-second read inactivity deadline. The per-recipient queue has a provisional fixed capacity of 16 frames; full or disconnected queues remove that recipient without blocking publication to others. This is basic bounded plumbing, not RT-03 acceptance evidence: configurable resource policies, connection/handshake caps, deliberate slow-consumer stress, total incomplete-frame deadlines and graceful server shutdown remain RT-03 work. There are two threads per authenticated connection and no total connection cap.

This evidence establishes local scripted relay only. Real ATAK map display, reference parity, directional channel authorization, durable recovery and platform qualification remain their own tickets. The coordinator owns the backlog checkbox and result link during integration.
