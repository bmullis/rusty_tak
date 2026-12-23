# RT-27a: narrow official federation v2 exchange

Observed 2026-12-09–10 UTC in the isolated `rt-27a-official-wire` workspace.
This qualifies one outgoing Rust peer and the adapted official 5.7 reference,
using static group permissions and synthetic scripted TLS clients. It does not
qualify a general federation server, hubs, multi-hop routing or native clients.
The coordinator owns backlog and ticket integration.

## Pins and transport contract

Reference: TAK Product Center Server **5.7-RELEASE-14**, commit
`5187abd46d827d37cfc5708805eced197a837e49`. The
[RT-26 continuation](../rt-26/official-5.7-continuation/README.md) documents the
adapted source build, lint bypass, unresolved generated protobuf patch and its
original successful two-official-peer run. This run reused its actual WAR and
schema JAR **read-only**, without rebuilding or modifying that cache.
[Artifact hashes, toolchain, dependency versions and public certificate hashes](pins.json)
identify this run; [container inventory](runtime.json) records images and mounts.

The pinned checkout was inspected before implementing the transport:

- [fig.proto](https://github.com/TAK-Product-Center/Server/blob/5187abd46d827d37cfc5708805eced197a837e49/src/takserver-protobuf/src/main/proto/fig.proto): service `com.atakmap.FederatedChannel`, server-streaming `ClientEventStream(Subscription)`, client-streaming `ServerEventStream(FederatedEvent)`, and `HealthCheck`.
- [FederationServer.java](https://github.com/TAK-Product-Center/Server/blob/5187abd46d827d37cfc5708805eced197a837e49/src/takserver-core/src/main/java/tak/server/federation/FederationServer.java): mutual TLS, certificate/session authorization, subscription acknowledgement before client stream completion, health expiry, and version-dependent unary health completion.
- [FigServerFederateSubscription.java](https://github.com/TAK-Product-Center/Server/blob/5187abd46d827d37cfc5708805eced197a837e49/src/takserver-core/src/main/java/tak/server/federation/FigServerFederateSubscription.java): group labels are populated only when federated group mapping is enabled.
- [ProtoBufHelper.java](https://github.com/TAK-Product-Center/Server/blob/5187abd46d827d37cfc5708805eced197a837e49/src/takserver-core/src/main/java/tak/server/federation/ProtoBufHelper.java): `GeoEvent.other` contains the complete `<detail>` document, not the child-only `xmlDetail` used by TAK client version-1 streaming.

Federation v2 is HTTP/2 gRPC over authenticated TLS, with the five-byte gRPC
record header (compression flag and big-endian payload length). It is not
RT-27's raw XML stream and not TAK client `0xbf`/varint framing. HTTP/2 state and
flow control are handled by the pinned `h2` dependency; its
[client contract](https://docs.rs/h2/0.4.21/h2/client/index.html) was consulted.

Before the Rust transport was changed, the historical `handshake.py` script (removed in RT-52; preserved in git history) used generated
official protobuf bindings against the fresh reference. The
[normal handshake result](handshake.json) records verified TLS 1.3,
`TLS_AES_256_GCM_SHA384`, ALPN `h2`, two active event RPCs, and health status 1
(`SERVING`). This is a decoded handshake observation, not a packet capture.
An early probe before listener readiness returned connection refused; that was
startup timing, not an authorization denial.

## Implementation and boundaries

`--federation-transport official-v2` opts into outgoing v2 and requires
`--federation-connect`. The default remains the experimental Rust XML transport.
The configured federation bind socket rejects inbound connections in v2 mode;
this implementation does not expose an official gRPC server.

The existing RT-27 exact remote leaf SHA-256 check, CA verification, hostname
verification, reserved peer identity, device enablement and directional channel
policy apply before peer relay. Only one configured peer/channel is supported.
An empty incoming wire group list uses that authenticated peer's configured
static channel; a nonempty list without the selected channel is dropped. Wire
labels cannot authorize another local channel. Both enqueue and relay writer
policy checks remain in place. Received peer traffic is never sent back to the
same peer. Ordinary client heartbeats remain local.

The transport uses bounded incoming/outgoing queues with the configured
recipient count, rejects compressed records, bounds protobuf payloads and
reconstructed XML by `frame_bytes`, and applies an absolute incomplete-record
deadline. HTTP/2 receive windows and header size are bounded. Write flow-control
waits have a deadline. Partial and coalesced records are exercised through an
HTTP/2 connection in unit tests. Connection termination discards queued work;
the existing connector retries after one second. No offline event store is added.
Monitor `delivered` reflects acceptance by the transport queue, not a remote
delivery acknowledgement; recipient observations below establish delivery.

Periodic `HealthCheck(SERVING)` calls occur every five seconds with a bounded
response and timeout. The subscription advertises compatibility version 5.7 so
the pinned reference completes unary health calls; this is not a claim that
Rusty TAK implements the full 5.7 feature set. A fixed synthetic subscription
server ID is used for this single outgoing peer implementation.

## First divergences and observed results

The first source-level divergence was RT-27's XML transport versus official
HTTP/2 gRPC. The [first live exchange](first-exchange.json) delivered Rust→official
but dropped the reverse event. The initial Rust implementation incorrectly
required a wire group label. Source inspection showed that the reference's
static policy deliberately omits labels; accepting unlabeled events only under
the configured authenticated peer scope repaired that trial.

The next observed gap was subscription expiry after roughly 16 seconds without
health calls. Automatic reconnect hid that failure from short delivery windows.
The final implementation sends health checks; the final test explicitly waits
20 seconds idle and asserts exactly one opened peer session and zero closed
peer sessions before testing delivery. No stable-service claim extends beyond
that observation.

[Final machine-readable results and received XML](probe.json) come from
`probe.py` (historical Python script removed in RT-52; preserved in git history). Every delivery count is measured at a receiving client;
all received test events are checked for the expected UID, latitude **35.125**,
longitude **−110.25**, and unfamiliar nested detail. Fresh timestamps and all
nonzero point values avoid claiming the unresolved upstream zero-value patch
works. The official server adds flow tags, default track/status detail and
normalizes numeric/XML formatting; byte identity is not claimed.

| Case | Observed result | Window |
| --- | --- | --- |
| Idle federation health | One peer session opened, none closed | 20 seconds |
| Rust→official | One matching event | 5 seconds |
| Official→Rust | One matching remote event (plus the expected earlier local event) | 5 seconds |
| Remove peer import direction | No remote event | 3 seconds |
| Restore import direction | One fresh event | 3 seconds |
| Remove sender's selected channel, retain another common channel | No cross-peer event | 3 seconds |
| Restore selected channel | One fresh event | 3 seconds |
| Present independent untrusted CA certificate to official v2 | TLS 1.2 handshake rejected with an internal-error alert | Handshake timeout 5 seconds |
| Wrong Rust remote-leaf pin, send offline | No event at continuous official recipient | 3 seconds |
| Restore pin and reconnect | One fresh event, no offline event | 15 seconds |

The untrusted-certificate probe actually presents a generated foreign identity,
unlike RT-26's anonymous probe. The generic TLS alert does not by itself isolate
the reason; the independently issued certificate, configured trust store and
successful trusted controls provide the context. The group-denial cases exercise
Rust's directional/static scope boundary against the live official peer; they
do not claim a new official admin-API group-mutation test.

For reconnect, the official receiving TLS connection stays open while Rust is
restarted with a wrong leaf pin, accepts a local offline event, then restarts
with the correct pin. A new event arrives after reconnect and the offline UID
does not arrive during the stated post-reconnect window. This tests Rust→official
offline behavior only. Official latest-SA replay in the opposite direction,
long outages, arbitrary cycles, duplicates under load and multi-hop provenance
remain unqualified.

## Isolated reproduction

The fresh identities, passwords, databases and logs live under mode-0700
`/tmp/rt27a-official-runtime`, outside Git. Reference config and messaging run in
the network namespace of the dedicated PostGIS container on an internal Docker
network. No existing QA service or device configuration was changed.
[Sanitized CoreConfig](CoreConfig.xml), [Ignite configuration](TAKIgniteConfig.xml),
[client assignments](UserAuthenticationFile.xml), [schema result](schema.log),
and [reference messaging log](official-messaging.log) preserve the setup. The
[final Rust runtime logs](rusty-runtime.log) record the idle session, pin-denial
retries, policy changes and clean shutdown.

1. Retain the pinned RT-26 public source/build cache at the paths used in
   `prepare.py` (historical Python scripts under `docs/evidence/rt-27a/` were
   removed in RT-52 and remain in git history). Run `python3 docs/evidence/rt-27a/prepare.py` once in
   a fresh runtime directory. This generates three independent CAs and identities,
   imports only the permitted Rust CA into federation trust, creates an internal
   network and launches the disposable database.
2. After `docker exec rt27a-db pg_isready -U martiuser -d cot` succeeds, run
   `python3 docs/evidence/rt-27a/start.py schema`, then the same command with
   `serve`. Wait for the reference log to announce federation port 9001.
3. OrbStack did not expose Docker's requested published ports on this internal
   network. Run `python3 docs/evidence/rt-27a/forward.py` for the two explicit
   localhost-only forwarders (28089→8089 and 29001→9001). TLS remains end to end.
   Its container IP is discovered from the named runtime, never hardcoded.
4. For the handshake probe, create `/tmp/rt27a-venv`, install the versions in
   `pins.json`, and generate Python bindings into `/tmp/rt27a-proto` with
   `python -m grpc_tools.protoc` using the pinned `fig.proto` and
   `binarypayload.proto`. Run `handshake.py` with that venv interpreter.
5. Run `cargo build --locked`, then `python3 docs/evidence/rt-27a/probe.py`.
   It creates explicit Rust device/channel policy and always terminates its
   Rust child processes. Run `capture.py` for sanitized evidence.
6. Stop the forwarder and remove only `rt27a-config`, `rt27a-messaging`,
   `rt27a-db` with `docker rm -f -v`, then remove `rt27a-isolated`. Keep the
   original source/build cache read-only. Runtime keys are never committed.

## Validation and remaining scope

[Validation commands and results](validation.txt), [legacy XML regression](xml-regression.json),
and [source hashes](source.sha256) identify the tested implementation. The new
transport tests cover unknown namespaces, static and explicit group scope,
malformed detail, size/compression rejection, fragmented/coalesced records,
idle versus incomplete-record deadlines, and the final live listener exchange.

Only the narrow `GeoEvent` subset is mapped. Contacts-only, mission, binary,
group-advertisement, token-authentication and hub RPCs are not implemented.
CoT root attributes without a mapped federation field (such as `qos`/`opex`),
typed binary details, zero-value reference serialization, native-client display,
and preservation of all federation metadata are outside this evidence. This
must not be used as a general official federation parity claim.
