# RT-28b · Qualify directory authentication and group mapping

Selected by [RT-28](28-inventory-remaining-server-capabilities.md); scope and proposed priority: G02; P1; OpenTAKServer 1.7.0 and TAK Product Center Server 5.7-RELEASE-14. See the [inventory](../rt-28-capability-inventory.md) and its immutable source pins.

**Owner label** `ready-for-agent`
**Blocked by** RT-28 and RT-07, RT-08, RT-09 and RT-10
**External prerequisite** None identified for the local synthetic scenario.

## Acceptance

- [ ] Pin a local LDAP server image and seed synthetic active, disabled and unauthorized users; record equivalent authentication/group-lookup exchanges on both references.
- [ ] Specify refresh and failure semantics for new sessions and already-issued certificates; show invalid credentials, disabled accounts and directory outage cannot grant new access.
- [x] Implement the selected backend and group mapping; demonstrate allowed delivery, outsider denial and group-removal behavior under the documented refresh rule. [Local operator bridge evidence](../evidence/rt-28b/README.md).
- [x] Keep directory service credentials out of the repository, record nonsecret configuration and denial evidence, and run locked Cargo tests, formatting and Clippy. [Checks and synthetic observations](../evidence/rt-28b/README.md).

Use a separate ticket-specific temporary directory and available loopback-only ports; do not modify the QA device host stack. Record ports, identity setup, sender/recipient permissions and expected/actual observations. Keep observed behavior separate from source documentation and proposed behavior. Apply the [roadmap evidence rules](../roadmap.md#closing-a-ticket); coordinator owns the shared backlog entry.

Local implementation and synthetic qualification are recorded in [RT-28b evidence](../evidence/rt-28b/README.md). The ticket remains open: equivalent live reference exchanges, HTTPS/enrollment integration and strict fresh-directory validation for every new session are not qualified. The implemented 60-second lease allows an existing grant to reconnect until expiry; failed refreshes revoke immediately. Do not close the shared backlog entry on this local result alone.
