# RT-16 · Expose readiness and resource counts

Provide local readiness and session, rejection and dropped-delivery counts suitable for diagnosing a blocked sender.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-03](03-bound-concurrent-sessions.md)  
**External prerequisite** None identified

## Acceptance

- [x] Observe readiness at startup and shutdown and exercise connected, rejected and slow clients against the listener.
- [x] Counts reconcile after disconnect. Monitoring output excludes device identifiers and coordinates.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

Evidence: [local readiness and resource counts](../evidence/rt-16-readiness.md). Backlog closure is reserved for coordinator integration.
