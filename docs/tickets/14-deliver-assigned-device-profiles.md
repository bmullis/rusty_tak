# RT-14 · Deliver assigned device profiles

Serve an operator-assigned profile to the authenticated device through the observed profile exchange. Capture the exact request, response and denial behavior on pinned OTS before implementing the Rust workflow.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-07](07-reproduce-authenticated-https-reference-requests.md), [RT-08](08-persist-operator-managed-device-access.md)  
**External prerequisite** None identified

## Acceptance

- [ ] A matching identity retrieves the expected profile and digest after restart. Another identity cannot obtain it by guessing its name.
- [ ] Replace and remove the assignment. Record the observable result for a fresh client request each time.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

Partial delivery: [reference capture, durable assignment module and local TLS
test evidence](../evidence/rt-14-device-profiles.md). Both acceptance criteria
remain open until the handler is mounted and replayed through RT-09's production
HTTPS service. The coordinator owns integration and the backlog update.
