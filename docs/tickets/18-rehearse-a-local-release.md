# RT-18 · Rehearse a local release

Produce a local release candidate with a pinned toolchain, locked dependency inventory, checksums and operating instructions.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-03](03-bound-concurrent-sessions.md), [RT-15](15-record-operator-and-session-audit-events.md), [RT-16](16-expose-readiness-and-resource-counts.md), [RT-17](17-restore-durable-server-state.md)  
**External prerequisite** None identified

## Acceptance

- [x] Build from a clean source snapshot, run tests, formatting and lint checks, and start the artifact using generated credentials.
- [x] Run an authenticated delivery, denial, shutdown and restore rehearsal. Record exact revision or snapshot digest and outstanding gaps.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

[Rehearsal evidence](../evidence/rt-18/README.md) · [Reproduction instructions](../local-release.md)
