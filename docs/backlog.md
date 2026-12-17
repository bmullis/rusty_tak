# Local backlog

## Foundation decisions

- [x] Add repository CI for pull requests targeting main and pushes to main: locked Rust checks, a frozen frontend build, compiled HTTPS channel isolation, and CLI/MCP integration pass locally with disposable fixtures. [Workflow](../.github/workflows/ci.yml) · [Validation](ci.md).

- [x] Replace the directional-channel test's audit polling and registration sleep with a session heartbeat barrier; preserve all routing assertions and pass a delayed-registration probe plus repeated macOS/Linux runs. [Synchronization validation](ci.md#directional-channel-test-synchronization).

- [x] Run hosted device-access tests with RAM-backed SQLite fixtures and report the failing sender and session state on a routing timeout. [CI evidence](ci.md#hosted-device-store-fixtures).

- [x] Install Matt Pocock’s published skill set and document its [local repository configuration](../AGENTS.md#agent-skills).

- [x] Create the [delivery roadmap](roadmap.md) and a dependency-linked local ticket for every planned work item.

## First milestone — secure CoT exchange

- [x] Pin a reference server release and two client builds. Capture the expected exchange with synthetic data in the [parity tracker](parity.md#first-milestone-baseline).
- [x] Provision the local OpenTAKServer 1.7.0 reference with separate client credentials and verify localhost mTLS acceptance and missing-certificate rejection. Record the [runtime and repeatable setup](reference-server.md).
- [x] Recover the reference stack after OrbStack restart; verify host mTLS and an active parser consumer, and record the [network recovery procedure](reference-server.md#observed-checks-and-limitations).
- [x] Create a single-shot PyTAK 7.6.1 TEST-001 sender with verified mutual TLS. Verify one event at a temporary loopback receiver and rejection of hostname and trust mismatches; see [sender invocation and smoke evidence](../tools/reference/README.md).
- [x] Deliver TEST-001 from PyTAK through OpenTAKServer and observe it on the pinned ATAK map. [Reference run and screenshot](parity.md#reference-observations-on-2026-12-09)
- [x] Create the first Cargo package. A clean checkout of a local verification snapshot built offline with rustc and Cargo 1.94.1. One startup integration test passed and the binary printed `Rusty TAK 0.1.0`. [Build and test commands](../README.md#build-and-test)
- [x] Implement the [XML CoT reader](../README.md#cot-stream-reader) with a 1 MiB frame limit. [Integration tests](../tests/cot_stream.rs) cover split and concatenated events, exact-limit acceptance, oversized input and incomplete streams.

## Open delivery tickets

See the [roadmap](roadmap.md) for execution order, external prerequisites and completion rules.

- [x] [RT-01 · Authenticated CoT listener](tickets/01-authenticated-cot-listener.md) · [Verification evidence](evidence/rt-01-mtls.md)
- [x] [RT-02 · Two-client relay](tickets/02-two-client-relay.md) · [Verification evidence](evidence/rt-02-two-client-relay.md)
- [x] [RT-03 · Bound concurrent sessions](tickets/03-bound-concurrent-sessions.md) · [Verification evidence](evidence/rt-03-session-limits.md)
- [x] [RT-04 · Rebuild the reference environment](tickets/04-rebuild-the-reference-environment.md) · [Verification evidence](evidence/rt-04-reference-rebuild.md)
- [x] [RT-05 · Compare the scripted exchange](tickets/05-compare-the-scripted-exchange.md) · [Verification evidence](evidence/rt-05-scripted-exchange.md)
- [x] [RT-06 · Verify the ATAK map on Rusty TAK](tickets/06-verify-the-atak-map-on-rusty-tak.md) · [Map evidence](evidence/rt-06-atak-map.md)
- [x] [RT-06a · Preserve idle ATAK sessions](tickets/06a-preserve-idle-atak-sessions.md) · [Idle, heartbeat and Pixel evidence](evidence/rt-06a-idle-atak.md)
- [x] [RT-07 · Reproduce authenticated HTTPS reference requests](tickets/07-reproduce-authenticated-https-reference-requests.md) · [Verification evidence](evidence/rt-07-reference-https.md)
- [x] [RT-08 · Persist operator-managed device access](tickets/08-persist-operator-managed-device-access.md) · [Verification evidence](evidence/rt-08-device-access.md)
- [x] [RT-09 · Enroll and renew a client certificate](tickets/09-enroll-and-renew-a-client-certificate.md) · [Verification evidence](evidence/rt-09-enrollment.md)
- [x] [RT-10 · Enforce directional channel membership](tickets/10-enforce-directional-channel-membership.md) · [Verification evidence](evidence/rt-10-channel-membership.md)
- [x] [RT-11 · Upload and retrieve a data package](tickets/11-upload-and-retrieve-a-data-package.md) · [Verification evidence](evidence/rt-11-data-packages.md)
- [x] [RT-12 · Create missions and manage subscriptions](tickets/12-create-missions-and-manage-subscriptions.md) · [Compiled-server evidence](evidence/rt-12-production.md)
- [x] [RT-13 · Synchronize mission changes after reconnect](tickets/13-synchronize-mission-changes-after-reconnect.md) · [Verification evidence](evidence/rt-13-mission-sync.md)
- [x] [RT-14 · Deliver assigned device profiles](tickets/14-deliver-assigned-device-profiles.md) · [Verification evidence](evidence/rt-14-device-profiles.md)
- [x] [RT-15 · Record operator and session audit events](tickets/15-record-operator-and-session-audit-events.md) · [Verification evidence](evidence/rt-15-audit-events.md)
- [x] [RT-16 · Expose readiness and resource counts](tickets/16-expose-readiness-and-resource-counts.md) · [Verification evidence](evidence/rt-16-readiness.md)
- [x] [RT-17 · Restore durable server state](tickets/17-restore-durable-server-state.md) · [Recovery evidence](evidence/rt-17-state-restore.md)
- [x] [RT-18 · Rehearse a local release](tickets/18-rehearse-a-local-release.md) · [Release evidence](evidence/rt-18/README.md)
- [ ] [RT-19 · Run ATAK content workflows](tickets/19-run-atak-content-workflows.md) · [Native content evidence](evidence/rt-19/followup/README.md) · [Native enrollment evidence](evidence/rt-19b-native/README.md). [Native mission reconnect evidence](evidence/rt-19/mission-reconnect/README.md). Snapshot and change history recovery now pass on 5.6.0.12 after RT-19c.
- [x] RT-19 research follow-up · Identify the official mission companion, document public acquisition/build evidence and determine whether a native qualification path is runnable. [Source-pinned findings](evidence/rt-19/mission-client/README.md): matching 5.5.1.8 companion unresolved; the newer pair was exercised separately. RT-19 acceptance remains open.
- [x] RT-19 mission-marker comparison · Capture native map/download results before and after disconnected mission add/remove, distinguishing membership from map removal, and verify emulator restoration. [Controlled evidence](evidence/rt-19/mission-marker/README.md): OTS renders after explicit downloads and retains the removed marker; Rust native downloads return 404. Parent RT-19 remains open.
- [x] [RT-19a · Support native ATAK package discovery](tickets/19a-support-native-atak-package-discovery.md) · [Native download evidence](evidence/rt-19/followup/README.md)
- [x] [RT-19b · Accept native ATAK enrollment requests](tickets/19b-accept-native-atak-enrollment.md) · [Native enrollment and reconnect evidence](evidence/rt-19b-native/README.md)
- [x] [RT-19c · Support native mission reconnect history](tickets/19c-support-native-mission-reconnect-history.md) · [Passing native rerun and reference evidence](evidence/rt-19c/README.md).
- [x] RT-19d · Authorize native per-item marker XML downloads and verify BEFORE/AFTER map rendering across offline mission changes on the pinned emulator pair, with denied unauthorized retrieval and complete restoration. [Fix, comparison, and restoration](evidence/rt-19d/README.md). RT-19 remains open.
- [ ] [RT-20 · Verify WinTAK workflows](tickets/20-verify-wintak-workflows.md)
- [ ] [RT-21 · Verify iTAK workflows](tickets/21-verify-itak-workflows.md)
- [x] [RT-22 · Select the open-source license](tickets/22-select-the-open-source-license.md) · Dual-licensed under `MIT OR Apache-2.0` ([LICENSE-MIT](../LICENSE-MIT) · [LICENSE-APACHE](../LICENSE-APACHE) · [Cargo.toml](../Cargo.toml) · [README.md](../README.md#license)).
- [ ] [RT-23 · Scope the government deployment](tickets/23-scope-the-government-deployment.md) · Deferred pending a sponsoring authority; currently scoped as a self-hosted / open-source community release ([government requirements](government.md#scoping-status-deferred)).
- [x] [RT-24 · Assemble engineering evidence](tickets/24-assemble-engineering-evidence.md) · [Engineering evidence index](evidence/rt-24-engineering-index.md)
- [ ] [RT-25 · Map the sponsor baseline and ticket gaps](tickets/25-map-the-sponsor-baseline-and-ticket-gaps.md) · Deferred pending a sponsoring authority and RT-23 ([government requirements](government.md#scoping-status-deferred)).
- [x] [RT-26 · Bound federation against a reference](tickets/26-bound-federation-against-a-reference.md) · [Two-peer reference evidence](evidence/rt-26/official-5.7-continuation/README.md)
- [x] [RT-27 · Relay between authorized federation peers](tickets/27-relay-between-authorized-federation-peers.md) · [Verification evidence](evidence/rt-27/README.md)
- [x] [RT-27a · Verify official federation wire compatibility](tickets/27a-verify-official-federation-wire-compatibility.md) · [Live wire evidence](evidence/rt-27a/README.md)
- [x] [RT-28 · Inventory remaining server capabilities](tickets/28-inventory-remaining-server-capabilities.md) · [Capability inventory](rt-28-capability-inventory.md)
- [x] [RT-28a · Negotiate TAK XML and protobuf encodings](tickets/28a-negotiate-tak-encodings.md) · [Live encoding comparison](evidence/rt-28a-live/README.md). The pinned ATAK map update passed. Negotiation lifecycle differences remain documented.
- [x] [RT-28b · Qualify directory authentication and group mapping](tickets/28b-qualify-directory-authentication.md) · [Policy and OTS AD-schema qualification](evidence/rt-28b/policy-and-ots-qualification.md). Closed by maintainer decision accepting the three documented upstream OTS 1.7.0 limitations (`__ANON__.OUT` broadcast with zero `GroupUser` rows, `CERT_NONE` LDAPS transport, and no post-lock mTLS enforcement) as reference gaps.
- [x] [RT-28c · Administer local users in a browser](tickets/28c-administer-local-users-in-a-browser.md) · [Verification evidence](evidence/rt-28c-browser-admin.md)
- [x] [RT-28d · Qualify ATAK plugin distribution](tickets/28d-qualify-atak-plugin-distribution.md) · [Native verification evidence](evidence/rt-28d/native/README.md)
- [x] RT-28e prototype · Show the sandbox's three moving tracks on a browser map with track search and selection. [Prototype and verification](evidence/rt-28e-browser-map.md)
- [x] RT-28e · Serve an authenticated browser map and verify two viewers see only their authorized channels through revocation and reconnect, with optional imagery. [Verification evidence](evidence/rt-28e-browser-map.md)
- [x] RT-28f · Start a disposable browser map from a fresh checkout with one command, show three moving tracks in a browser, and remove the temporary credentials on shutdown. [Quickstart verification](evidence/rt-28e-browser-map.md#one-command-demo)
- [x] RT-28g · Start, inspect, publish to and stop a local server from a single CLI. Verify a stdio MCP client can drive the same workspace and a marker sent by the CLI can be moved through MCP. [CLI and MCP guide](local-cli.md#verification)
- [x] RT-28h · Register the MCP in Orca for the Rusty TAK project. A fresh agent started an isolated server, moved a marker, verified the change through the map API and stopped its workspace. [Orca setup and verification](local-cli.md#connect-orca-agents)
- [x] Document the coordinator’s two browser-map milestones and their client-visible acceptance checks. [Browser map plan](browser-map-plan.md)
- [ ] RT-28i · Implementation merged in [#5](https://github.com/bmullis/rusty_tak/pull/5). On a fresh laptop browser with only local network access, locate Birch against the shared basemap and inspect its last report in one selection after its updates stop. Record the WinTAK and ATAK comparison. [Offline team overview](browser-map-plan.md#milestone-1--offline-team-overview) · [Browser and ATAK 5.5.1.8 results](evidence/rt-28i/README.md). Open: WinTAK comparison (no Windows runtime) and a second physical laptop.
- [x] Make the demo and CLI marker fixtures write CoT times with a trailing `Z`. Pinned ATAK 5.5.1.8 accepts a marker sent with `tak send`. [Offset-time rejection](evidence/rt-28i/README.md#first-divergence-offset-timestamps) · Verified on Pixel 9 ATAK-CIV 5.5.1.8 (`ZULU QA` rendered at `12S WD 91979 73839`, 0 Zulu errors) and `check_cli.py` / `check_isolation.py`.
- [ ] RT-28j · Implementation merged in [#6](https://github.com/bmullis/rusty_tak/pull/6). Verify a single-channel shared point across the browser, WinTAK and ATAK through join, reconnect, server restart, expiry and authorized withdrawal. [Shared points](browser-map-plan.md#milestone-2--shared-points) · [Browser and ATAK 5.5.1.8 results](evidence/rt-28j/README.md). Browser and ATAK passed every case. Open: WinTAK comparison (no Windows runtime).
- [x] Prototype five form-free browser-map layouts with click placement, draggable pins and undo. Prototype on local branch `prototype/map-point-interactions`, commit `5df38cf`. Selected A, Field atlas. [Integration decision](browser-map-plan.md#map-interaction-design).
- [x] Integrate Field atlas point sharing in the authenticated browser map. Verify the pin tip within one CSS pixel of the map click before and after a live resize with three tracks. Share a named Spot Map color through one authorized channel, with the displayed expiry stored and authorized withdrawal preserved. [Authenticated placement and sharing evidence](evidence/map-point-dropper/README.md)
- [x] Establish the responsive map workspace layout and shared controls. Verify Layers, track and point selection, formatted timestamps, and draft expiry and actions at desktop and handheld sizes in authenticated Chrome. [Map workspace design](adr/0001-browser-map-workspace.md) · [Authenticated workspace evidence](evidence/browser-map-workspace/README.md)
- [x] Establish reusable low-light tokens and a Rusty TAK wordmark. Verify the zinc UI and a dark offline topo layer with legible labels and correct pin placement in authenticated Chrome. [Browser design system](browser-map-design-system.md) · [Authenticated low-light evidence](evidence/browser-map-workspace/README.md#low-light-design)
- [x] Use square corners on the workspace surfaces and map controls. Verify zero radius on desktop and handheld while pin and status shapes remain recognizable. [Authenticated square-corner checks](evidence/browser-map-workspace/README.md#square-corners)
- [x] Show share and withdrawal confirmations in bottom toasts. Verify each confirmation clears automatically and a replacement outlasts the earlier timer. [Authenticated toast checks](evidence/browser-map-workspace/README.md#temporary-confirmations)
- [x] Show pending states for share and withdrawal. Verify immediate feedback with held responses, recovery after a failed request, and continued progress when a poll removes the point before its withdrawal response. [Authenticated loading-state checks](evidence/browser-map-workspace/README.md#pending-actions)
- [x] Remove a withdrawn point when the server confirms the write. Verify the action stays gone when a map response from before the withdrawal arrives late. [Withdrawal verification](evidence/browser-map-workspace/README.md#pending-actions)
- [x] Extend browser-map sharing to shapes, routes and other locations. Chrome and ATAK-CIV 5.5.1.8 rendered a synthetic polygon, multi-waypoint route and generic Location shared on one channel. A viewer without a receive grant got none of the new objects. Native expiry, withdrawal and authorized delete replay passed. [Walkthrough and cache behavior](evidence/browser-map-sharing/README.md) · [TAK parity tracker](parity.md)
- [x] Address the five browser-map findings from review at `a1b6d8a`. Verify bounded replay with progress for live and replay traffic, local UID authority across pinned federation, token-driven geometry colors, the original expiry boundary, and draft recovery with current grants. [Review verification](evidence/browser-map-sharing/README.md#review-follow-up)
- [x] Add an Orca Quick Command that opens the authenticated map with dark topo and three synthetic shared objects. Run the saved command and verify Chrome loads a basemap tile and lists all three objects. [Open Dark Map walkthrough](../tools/browser-map/README.md#open-the-dark-map-in-orca)
- [x] Keep the browser map populated under basemap load and grant changes. Enabled WAL mode and consolidated SQLite readers, added HTTP/1.1 keep-alive with 64-connection concurrency on the map listener, and preserved the map across transient poll failures (`OFFLINE_AFTER_FAILURES = 3`). Verified with `shared_points.py --basemap` (0 503s, 0 aborted/timeout track polls), `tests/map_resilience.rs`, and live Pixel 9 ATAK-CIV 5.5.1.8 load QA (480 × 200, 0 × 503). [Observed failures](evidence/rt-28j/README.md#map-load-failures)
- [ ] [RT-29 · Publish a local capability and release report](tickets/29-publish-a-local-capability-and-release-report.md) · [Provisional capability report](rt-29-provisional-report.md) · [December 10 local candidate](evidence/rt-29-directory-candidate/README.md). Final native client qualification remains open.
