# RT-27 · Relay between authorized federation peers

Implement the narrow peer exchange established by the reference, including explicit peer trust and channel permissions.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-10](10-enforce-directional-channel-membership.md), [RT-26](26-bound-federation-against-a-reference.md)  
**External prerequisite** None identified

## Acceptance

- [x] Deliver a synthetic event to an authorized remote recipient. Deny untrusted peers and out-of-scope channels.
- [x] Exercise a cycle and reconnect; record bounded delivery and duplicate behavior against the reference.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

[Two-instance verification](../evidence/rt-27/README.md) covers the one-hop Rust XML relay, reciprocal-link rejection and reconnect. [RT-27a](27a-verify-official-federation-wire-compatibility.md) tracks official wire interoperability.
