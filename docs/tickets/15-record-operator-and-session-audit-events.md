# RT-15 · Record operator and session audit events

Record timestamped authentication outcomes, configuration and authorization changes and session lifecycle using stable identity references.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-08](08-persist-operator-managed-device-access.md)  
**External prerequisite** None identified

## Acceptance

- [x] Correlate a successful connection, a rejected credential and an operator disabling access with local audit output. [Evidence](../evidence/rt-15-audit-events.md)
- [x] Inspect a run containing test secrets and precise fixture coordinates. Default logs omit keys, tokens and event payloads; document retention ownership. [Evidence and retention limits](../evidence/rt-15-audit-events.md)

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).
