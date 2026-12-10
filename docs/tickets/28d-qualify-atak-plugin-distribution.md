# RT-28d · Qualify ATAK plugin distribution

Selected by [RT-28](28-inventory-remaining-server-capabilities.md); scope and proposed priority: G04; P2; OpenTAKServer 1.7.0. See the [inventory](../rt-28-capability-inventory.md) and its immutable source pins.

**Owner label** `ready-for-agent`
**Blocked by** RT-28, RT-07, RT-11 and the [verified native package path](19a-support-native-atak-package-discovery.md)
**External prerequisite** Compatible synthetic test-plugin build and the pinned Android client available for the qualification phase; reference/API study can proceed independently.

**Partial evidence:** [Pre-RT-19 reference/API study](../evidence/rt-28d/README.md)
records pinned OTS index/download exchanges, authorization boundaries and native
build prerequisites. Client qualification and Rust implementation remain open;
this study does not complete any acceptance checkbox.

## Acceptance

- [x] Pin the reference UI build, ATAK build/digest and a harmless compatible test-plugin build/signing setup; capture the repository index and download exchanges with synthetic metadata.
- [x] Record how compatibility, artifact digest and authentication appear in ATAK Package Management, including incompatible plugin and unauthorized download cases.
- [x] Implement the selected update index and authenticated artifact delivery in Rusty TAK; demonstrate the same list/download behavior and denial cases on the pinned client.
- [x] Distinguish client plugin distribution from executing server plugins; save nonsecret fixtures and observations and run locked Cargo tests, formatting and Clippy for code changes.

Use a separate ticket-specific temporary directory and available loopback-only ports; do not modify the QA device host stack. Record ports, identity setup, sender/recipient permissions and expected/actual observations. Keep observed behavior separate from source documentation and proposed behavior. Apply the [roadmap evidence rules](../roadmap.md#closing-a-ticket); coordinator owns the shared backlog entry. The [compiled catalog and signed fixture checks](../evidence/rt-28d/compiled-server.md) passed. The [native ATAK checks](../evidence/rt-28d/native/README.md) cover compatibility labels, refusal of the incompatible action, exact downloaded bytes, and rejection after access revocation. Production-client signing and artifact installation are outside this verification.
