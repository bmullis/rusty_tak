# Rusty TAK delivery roadmap

## Target

Build a local release candidate that a TAK operator can install, use to authenticate two clients, relay a marker, manage device access and recover durable data. A client should be able to enroll, share an authorized package, catch up on a mission after disconnect and retrieve its assigned profile. Compatibility is measured per workflow and client build. The [parity tracker](parity.md) already records the OpenTAKServer side of the TEST-001 comparison.

The initial delivery scope is the seven capabilities in that tracker. Federation has its own reference study and implementation branch. RT-28 inventories the broader ecosystem and produces follow-on tickets as evidence establishes scope. The [government register](government.md) tracks deployment-specific obligations. The sponsor owns baseline selection and authorization.

| Delivery stage | Tickets | Exit evidence |
| --- | --- | --- |
| Secure local exchange | RT-01–06 | Scripted relay, bounded resource use, restart and an observed Android map update |
| Identity and shared content | RT-07–14 | Authorized enrollment, channels, package, mission and profile transactions plus denial cases |
| Operable release candidate | RT-15–18 | Audit records, readiness, restore and a clean local release rehearsal |
| Client qualification | RT-19–21 | Versioned Android, Windows and iOS observations |
| Publication and government assessment | RT-22–25 | Maintainer license decision, engineering evidence and sponsor-specific gap tickets |
| Extended parity | RT-26–29 | Federation comparison, remaining feature inventory and local release report |

## Working while the maintainer is away

Use the [backlog](backlog.md) as the queue. Start with RT-01. RT-04, RT-26 and RT-28 can run independently. An owner label identifies who can do the work; a ticket is runnable only when its linked prerequisites are complete and its external prerequisite is available. Work the lowest-numbered runnable engineering ticket first. While a device or sponsor is unavailable, record the blocker and continue independent work.

Use Orca workers for independent tickets. Assign one owner per ticket. Use separate Orca worktrees for overlapping code changes once there is a baseline commit. With an unborn branch, keep a single writer for shared Rust files and distribute read-only review or disjoint tasks. Integrate and test dependency changes before dispatching dependents. A coordinator owns backlog updates. Keep issue tracking, credentials provisioning for tests and release rehearsal local. External publication and deployment require a separate user request.

After integrating and verifying a worker's result, remove its clean, settled Orca worktree when it has no remaining assignment. Keep the branch and use Orca's ordinary removal path. Preserve active workspaces and any workspace with uncommitted or unintegrated work.

## Closing a ticket

Run acceptance checks through the client connection, operator command or persisted artifact named in the ticket. For Rust changes run the locked Cargo test suite, formatting check and Clippy. Preserve a minimal synthetic fixture on failure. Record build or snapshot identity, configuration, commands, client build when relevant, expected and actual observations, and known limitations. Keep secrets and personal device data outside the repo. Check the ticket criteria and its backlog checkbox together, linking the result. Update the parity or government register when the evidence applies. An unavailable platform, failed comparison or proposed authority mapping stays visible as an open gap.

The deterministic local tests can progress independently of device qualification. A scripted receiver proves relay behavior; map-display evidence requires a real client observation. Release completion and any sponsor assessment are separate decisions.
