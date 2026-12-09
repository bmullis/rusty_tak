# RT-08 · Persist operator-managed device access

Let a local operator create, disable and list a device authorization using a persistent store. Preserve an explicit migration path for the bootstrap trust configuration.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-01](01-authenticated-cot-listener.md)  
**External prerequisite** None identified

## Acceptance

- [x] A configured device retains access after restart. Two devices claiming the same CoT UID retain distinct certificate identities.
- [x] Disabling a device closes its active access and denies reconnect. A failed or repeated administrative change leaves consistent state.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

[Verification evidence](../evidence/rt-08-device-access.md)
