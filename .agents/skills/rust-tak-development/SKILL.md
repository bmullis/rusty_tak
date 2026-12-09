---
name: rust-tak-development
description: Design and implement Rusty TAK stream parsing, connection lifecycle and message routing changes against local interoperability milestones.
---

Select the behavior from the [backlog](../../../docs/backlog.md) and identify its client-visible acceptance check. For stream handling, account for partial reads and multiple events per read. Bound incomplete frames and slow-recipient queues. Specify what happens to a sender and to other recipients when one peer disconnects.

Derive routing identity from the authenticated session. Treat the CoT UID as event data. Preserve unknown CoT detail elements when relaying an event unless the selected behavior requires transformation.

Exercise changed behavior through the listener or client-facing API as well as any relevant parser tests. Record the toolchain, command and observed result with the milestone.
