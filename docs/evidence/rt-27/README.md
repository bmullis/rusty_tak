# RT-27: bounded synthetic Rust peer relay

Observed 2026-12-09. This is an experimental **Rust-to-Rust XML transport**, not
official TAK federation v2 wire compatibility. The [scope selected before
implementation](scope.md) fixes its trust, channel and duplicate behavior.
The coordinator owns the ticket, backlog and parity integration.

## Contract and implementation

The official reference is TAK Server 5.7-RELEASE-14, commit
`5187abd46d827d37cfc5708805eced197a837e49`. Its pinned
[fig.proto](https://github.com/TAK-Product-Center/Server/blob/5187abd46d827d37cfc5708805eced197a837e49/src/takserver-protobuf/src/main/proto/fig.proto)
defines `FederatedChannel` gRPC services, `ClientEventStream` subscriptions,
`ServerEventStream`, peer identity and group streams, and `FederatedEvent`
provenance/hop fields. The local pinned checkout was inspected. None of those
RPCs or protobuf envelopes is implemented here. The
[official live observations](../rt-26/official-5.7-continuation/README.md) are the
behavioral comparison baseline; they are not a Rust wire qualification.

`src/federation.rs` loads dedicated peer credentials and CA trust, verifies
outgoing hostnames, and pins the exact remote leaf SHA-256. The existing
device store must separately enable that leaf. A separate loopback listener
accepts only the configured peer; ordinary client ingress rejects its reserved
identity. Trust and permission are independent: even a same-CA leaf registered
with full channel permissions is denied if it is not the configured peer.

Only one peer and one channel are supported. `channel set` on the remote peer
identity controls directions: `receive` permits export to that peer; `send`
permits import from it; `both` permits both. The local sender must have `send`
and the local recipient `receive` on that same selected channel. Other common
channels cannot authorize a crossing. Both enqueue and writer paths recheck
the durable policy. Peer disablement uses the existing idle-session watcher.

The existing XML parser, absolute incomplete-frame deadline, bounded queues,
TLS write timeout and aggregate delivery monitor serve peer sessions too.
Defaults: 1 MiB frame, 10-second handshake/frame/write deadlines, 16 queued
events per recipient and 64 total connection slots. An outgoing connector
reserves one of those slots, including during its one-second retry delay.
Shutdown closes sockets and joins workers; no event spool or replay exists.

At most one live session for the peer is admitted. Imported events cannot be
sent to another peer, so the supported exchange has a one-hop bound. Client
heartbeat events are neither echoed nor relayed on peer ingress, preventing
an echo cycle. Local client heartbeat behavior remains unchanged. There is no
UID/content cache: repeated sends and updates with the same UID are delivered
as separate events. This is not exactly-once delivery or a general mesh design.

## Reproduction and evidence

Run from this worktree with Python 3 and OpenSSL installed:

```sh
cargo build --locked
python3 tools/reference/rt27_probe.py target/debug/rusty-tak > docs/evidence/rt-27/probe.json
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
git diff --check
```

The [probe source](../../../tools/ts/reference/rt27_probe.ts) (ported from `tools/reference/rt27_probe.py` in RT-52) launches two compiled
Rust instances on four dynamically selected `127.0.0.1` ports. It creates RSA
peer/client certificates, an independent foreign CA, stores and private keys in
a disposable temporary directory. It verifies server CA/hostname from Python;
no verification bypass is used. Processes receive SIGTERM and are waited for;
temporary credentials and databases are removed. It touches no mobile client,
shared listener or reference deployment.

The synthetic event uses UID per case, point (35, −110), nonzero precision
fields, and an unknown `rt27` detail element. The fragmented/coalesced test sends
two updates to one UID with latitudes 36 and 37. Receivers parse complete XML,
assert UID counts, longitude and retained detail. A completed write alone is
never counted as delivery. [Machine-readable results](probe.json) record
fingerprints, loopback ports, binary SHA-256, observation windows and final
monitor snapshots; no key or certificate PEM is retained.
The worktree started at `1d12eb61baa669ca40ff85f7c7a76282611706e9`;
[source hashes](source.sha256) identify the tested implementation, dependency
lock and probe without a self-referential evidence commit hash.

| Case | Expected count / behavior | Official comparison |
| --- | --- | --- |
| Authorized and restored control | One event | Official: one in 15 seconds |
| Fragmented/coalesced same-UID updates | Two events | Not measured by official study |
| Export or import direction removed | Zero | Official inbound-group denial: zero in 15 seconds |
| Another common channel remains allowed | Zero | Additional Rust scope regression |
| Foreign CA, anonymous, same-CA unconfigured peer | Connection closes, zero events | Official anonymous rejection only; unknown presented leaf remains open there |
| Peer certificate at client ingress | Connection closes, zero | Additional Rust boundary check |
| Reciprocal authenticated connection | Rejected; subsequent event once in 3 seconds | Official duplicate link rejected, once in 30 seconds |
| Two Rust outgoing connectors | One event in 3 seconds | Bounded reciprocal attempt, not three-peer cycle |
| Peer heartbeat | No echo or recipient event | Additional Rust loop regression |
| Before / offline / after reconnect | 1 / 0 / 1; no offline replay in 3-second post window | Official 1 / 0 / 1 over 15-second post window |
| Target restart, automatic reconnect | One fresh event | Official automatic retries observed |
| Outgoing wrong leaf pin or hostname | Zero; restored control once | Additional Rust TLS boundary checks |
| Disabled peer | Zero | Existing device policy applied to peers |

The reconnect test keeps B's receiving TLS connection continuously open while
A is restarted without, then with, the outgoing connector; A's local sender
reconnects after each restart. The automatic-retry case separately restarts B
while A remains running. The final reciprocal case enables both Rust connectors.
Observation windows are one second unless the result names three seconds.
Finite counts do not imply universal duplicate, loss or replay guarantees.

## Validation and open scope

Toolchain: Rust 1.94.1 (`e408947bf`, aarch64 macOS), Python 3.14.7, LibreSSL 3.3.6
CLI. Initial fixture-only attempts failed before delivery: generated EC private
keys were rejected by rustls, and the first generated chain lacked identifiers
required by Python's strict certificate verification. The final fixture uses
RSA PKCS#8 keys and explicit CA/leaf extensions; verification was not weakened.

All 25 two-process cases passed. The locked Cargo suite passed all 53 tests.
Formatting, Clippy with warnings denied, and whitespace
checks are recorded in [validation](validation.txt). The new persisted-policy
regression explicitly tests selected-channel direction, another allowed common
channel, nonexistent channel and disabled peer. The two-process probe supplies
the listener-level federation checks.

Open: official gRPC/protobuf wire implementation and live Rust-to-official
comparison, three-peer topology, multi-hop routing, group advertisements,
provenance/flow tags, sustained-load qualification, long-disruption replay
behavior, mission synchronization and real TAK client display. The official
reference runtime from RT-26 was cleaned up; no official server was launched in
this increment. No official parity row should be marked verified from this work.
