# RT-07 · Reproduce authenticated HTTPS reference requests

Add loopback HTTPS access to the pinned reference fixture for client workflows. Record endpoint discovery and a reusable way to replay sanitized requests.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-04](04-rebuild-the-reference-environment.md)  
**External prerequisite** None identified

## Acceptance

- [ ] Replay one authenticated client request and one denied request after a clean fixture restart. Verify the server identity in both cases.
- [ ] Identify candidate enrollment, package, mission and profile endpoints with source links. Capture each workflow-specific request and response in its implementation ticket.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).
