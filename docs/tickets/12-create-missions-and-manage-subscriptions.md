# RT-12 · Create missions and manage subscriptions

Expose mission creation, discovery and subscriptions through the captured client contract with persistent access checks. Capture the exact request, response and denial behavior on pinned OTS before implementing the Rust workflow.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-07](07-reproduce-authenticated-https-reference-requests.md), [RT-10](10-enforce-directional-channel-membership.md)  
**External prerequisite** None identified

## Acceptance

Reference results: [RT-12 evidence](../evidence/rt-12-missions.md).
Production integration, captured response structure and compiled-server restart:
[follow-up evidence](../evidence/rt-12-production.md). Native-client token and QR
compatibility limitations remain explicit; coordinator owns acceptance closure.

- [ ] An authorized client creates a mission and another joins and reads its metadata after restart.
- [ ] An unauthorized client cannot discover, join or read it by ID. Repeating a subscription creates one membership.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).
