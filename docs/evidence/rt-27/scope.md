# RT-27 selected scope (recorded before implementation)

Reference: official TAK Server 5.7-RELEASE-14, commit
`5187abd46d827d37cfc5708805eced197a837e49`, and the
[RT-26 live observations](../rt-26/official-5.7-continuation/README.md).

This increment implements an explicitly experimental Rust-to-Rust transport:
bounded XML CoT over mutual TLS on a separate loopback listener. It does **not**
implement the reference's federation v2 gRPC/protobuf subscription contract,
group advertisements or flow tags. Official wire compatibility and a live
Rust-to-official comparison remain open; XML client transfer is not that proof.

Each process configures one remote leaf SHA-256 fingerprint and one channel.
Inbound TLS verifies a dedicated peer CA bundle and then the exact configured
leaf; outbound TLS verifies the CA, hostname, and exact leaf. Peer credentials
must also be enabled in the existing device store. Local client ingress rejects
the reserved peer identity. Event UIDs and detail fields never grant trust.

Existing directional membership is reused within the selected channel:
local sender send + peer receive permits export; peer send + local receiver
receive permits import. No other common channel can authorize a federation
delivery. Direction is independent of which side initiates the connection.
Policy is checked at enqueue and write time; disabling the peer closes it.

At most one active session for the configured peer is admitted per process.
An imported event is never exported to any peer, imposing a one-hop bound even
under a reciprocal connection attempt. There is no content/UID deduplication:
two explicit sends are two events, including updates to the same UID. Duplicate
link rejection matches the narrow reference observation; arbitrary federation
meshes, multi-hop routing and exactly-once delivery are out of scope.

One optional outgoing connector retries after a fixed one-second delay, with
bounded TLS/connect/write/frame deadlines and existing bounded recipient queues.
Disconnected events are dropped, never retained for replay. Reconnect performs
fresh TLS and policy checks. Sessions and deliveries use existing monitoring.
Tests will measure received payload counts over finite windows, including
channel denial, foreign and same-CA unconfigured leaves, reciprocal attempts,
and before/offline/after reconnect. The coordinator owns backlog integration.
