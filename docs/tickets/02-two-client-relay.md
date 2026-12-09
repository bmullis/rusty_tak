# RT-02 · Two-client relay

Deliver original event bytes to other authenticated sessions in the local test channel. Derive the sender identity from its certificate.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-01](01-authenticated-cot-listener.md)  
**External prerequisite** None identified

## Acceptance

- [x] A scripted recipient receives the TEST-001 UID, coordinates and unknown detail unchanged when the sender splits the frame.
- [x] Two concatenated events arrive in order. Disconnect and reconnect the recipient and verify a fresh event arrives once.

Results: [RT-02 scripted relay evidence](../evidence/rt-02-two-client-relay.md). The coordinator owns the shared backlog update during integration.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).
