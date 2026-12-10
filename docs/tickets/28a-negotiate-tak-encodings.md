# RT-28a · Negotiate TAK XML and protobuf encodings

Selected by [RT-28](28-inventory-remaining-server-capabilities.md); scope and proposed priority: G01; P1; TAK Product Center Server 5.7-RELEASE-14. See the [inventory](../rt-28-capability-inventory.md) and its immutable source pins.

**Owner label** `ready-for-agent`
**Blocked by** RT-28 and RT-01, RT-02 and RT-03
**External prerequisite** None identified for the local synthetic scenario.

## Acceptance

- [x] Capture an XML-only exchange, successful version-1 negotiation, unsupported-version response and no-request fallback on the pinned reference using synthetic scripted clients. [Live adapted-reference comparison, including lifecycle differences](../evidence/rt-28a-live/README.md)
- [x] Implement the selected negotiation and bounded protobuf framing behavior in Rusty TAK; preserve UID, point and unfamiliar detail across XML/protobuf recipients. [Source-derived implementation and local evidence](../evidence/rt-28a-encodings.md)
- [x] Verify split and concatenated frames, malformed/truncated/oversized frames and client disconnect during negotiation without interrupting an unrelated client; retain minimal failure fixtures. [Local synthetic checks](../evidence/rt-28a-encodings.md#observed-local-checks)
- [x] Record reference/Rusty snapshots, configuration, frame bytes, expected/actual results and commands; run locked Cargo tests, formatting and Clippy, and qualify an actual client separately before claiming map compatibility.

Use a separate ticket-specific temporary directory and available loopback-only ports; do not modify the QA device host stack. Record ports, identity setup, sender/recipient permissions and expected/actual observations. Keep observed behavior separate from source documentation and proposed behavior. Apply the [roadmap evidence rules](../roadmap.md#closing-a-ticket); coordinator owns the shared backlog entry.

Partial implementation: [source-derived local result](../evidence/rt-28a-encodings.md).
The coordinator authorized the original source-derived implementation while
RT-26 established reference readiness. Live reference capture is now recorded;
the [pinned ATAK map check](../evidence/rt-19/followup/README.md) also passed. Negotiation lifecycle differences and zero-valued official protobuf compatibility remain documented gaps.
Use `--encoding tak-v1` to opt in;
the existing default XML stream is preserved.

[Main integration evidence](../evidence/rt-28a-merge.md) covers directional
authorization in both modes, frame-start timing, session-local heartbeats and
the combined HTTPS/encoding CLI.
