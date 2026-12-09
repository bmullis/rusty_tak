# RT-05 · Compare the scripted exchange

Run the pinned PyTAK sender with a scripted recipient against both servers using the same fixture and equivalent authorizations.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-02](02-two-client-relay.md), [RT-04](04-rebuild-the-reference-environment.md)  
**External prerequisite** None identified

## Acceptance

- [x] Record build IDs, config, UID, coordinates, event ordering and a reconnect observation for each server.
- [x] Provide one repeatable local command. Identify any first divergence and retain the smallest synthetic fixture.

[RT-05 evidence](../evidence/rt-05-scripted-exchange.md) records the observed
announcement and XML serialization differences; completing the comparison does
not close those parity gaps. The coordinator owns the backlog update.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).
