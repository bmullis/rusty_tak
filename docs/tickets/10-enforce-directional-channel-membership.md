# RT-10 · Enforce directional channel membership

Persist named channels and send/receive membership. Apply authorization on every relay and on membership change.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-02](02-two-client-relay.md), [RT-08](08-persist-operator-managed-device-access.md)  
**External prerequisite** None identified

## Acceptance

- [x] Exercise sender-only, recipient-only, both, and unrelated clients. Only allowed deliveries occur, including after restart.
- [x] Removing membership during an active session stops subsequent delivery. Verify duplicate sessions cannot gain extra channel access.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

[Verification evidence](../evidence/rt-10-channel-membership.md) · [Operator commands](../channels.md)
