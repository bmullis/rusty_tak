# RT-11 · Upload and retrieve a data package

Implement reference-compatible package submission, metadata and authorized download with bounded upload size and persistent storage. Capture the exact request, response and denial behavior on pinned OTS before implementing the Rust workflow.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-07](07-reproduce-authenticated-https-reference-requests.md), [RT-10](10-enforce-directional-channel-membership.md)  
**External prerequisite** None identified

## Acceptance

- [x] Upload a synthetic package and retrieve it with a second permitted identity after restart. Compare digest and reference responses.
- [x] A client outside the channel cannot list or fetch it by ID. Oversized or interrupted uploads leave no visible partial package.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

[Verification evidence](../evidence/rt-11-data-packages.md) · [Operator instructions](../data-packages.md)
