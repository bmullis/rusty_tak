# RT-28c · Administer local users in a browser

Selected by [RT-28](28-inventory-remaining-server-capabilities.md); scope and proposed priority: G03; P2; TAK Product Center Server 5.7-RELEASE-14. See the [inventory](../rt-28-capability-inventory.md) and its immutable source pins.

**Owner label** `ready-for-agent`
**Blocked by** RT-28 and RT-07, RT-08, RT-10 and RT-15
**External prerequisite** None identified for the local synthetic scenario.

## Acceptance

- [x] Record the pinned reference admin flow for local-user creation and IN/OUT group updates; explicitly keep directory account editing outside this local-user workflow.
- [x] Implement a browser flow backed by authenticated operator APIs; create a synthetic local user, change its groups and demonstrate the resulting delivery after reconnect.
- [x] Verify non-admin reads and mutations are denied at the server, including direct API requests, and record the resulting audit events.
- [x] Record browser version, screenshots with synthetic content, server snapshots and commands; run locked Cargo tests, formatting and Clippy for implementation changes.

Use a separate ticket-specific temporary directory and available loopback-only ports; do not modify the QA device host stack. Record ports, identity setup, sender/recipient permissions and expected/actual observations. Keep observed behavior separate from source documentation and proposed behavior. Apply the [roadmap evidence rules](../roadmap.md#closing-a-ticket); coordinator owns the shared backlog entry.

Implemented and locally verified: [evidence, screenshots, commands and limitations](../evidence/rt-28c-browser-admin.md), [operator instructions](../browser-admin.md). Browser evidence uses a test-only loopback proxy to the certificate-verified HTTPS backend; direct HTTPS denial and relay checks are recorded separately. Shared backlog completion remains with the coordinator.
