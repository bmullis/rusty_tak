# RT-03 · Bound concurrent sessions

Set documented connection, handshake, incomplete-frame and per-recipient queue limits. Disconnect a slow recipient when its queue fills.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-02](02-two-client-relay.md)  
**External prerequisite** None identified

## Acceptance

- [ ] With deliberately small test limits, a stalled handshake, oversized frame and slow consumer each release their allocated resources.
- [ ] A healthy recipient continues receiving events during each case. Test shutdown while sessions are active and restart on the same address.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).
