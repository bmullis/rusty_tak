# RT-27 · Relay between authorized federation peers

Implement the narrow peer exchange established by the reference, including explicit peer trust and channel permissions.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-10](10-enforce-directional-channel-membership.md), [RT-26](26-bound-federation-against-a-reference.md)  
**External prerequisite** None identified

## Acceptance

- [ ] Deliver a synthetic event to an authorized remote recipient. Deny untrusted peers and out-of-scope channels.
- [ ] Exercise a cycle and reconnect; record bounded delivery and duplicate behavior against the reference.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).
