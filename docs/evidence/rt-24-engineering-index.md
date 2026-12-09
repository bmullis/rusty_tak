# RT-24 engineering evidence index

This index covers implemented transport, certificate identity, device/channel
authorization and local audit behavior. It records engineering observations,
not a sponsor control assessment or deployment authorization. The jurisdiction,
boundary, contract and required source revisions remain undetermined in the
[government register](../government.md). No control IDs or cryptographic
validation claims are inferred from passing functional tests.

## Tested snapshot and reproduction

Observed 2026-12-09 in the isolated RT-24 workspace. Source revision:
`bb3c0c5256cd475df840c4e407d8d96d20cb85ac`; RT-24 changes documentation only.
Package `rusty-tak` 0.1.0; Darwin arm64; rustc 1.94.1
(`e408947bf 2026-03-25`); Cargo 1.94.1 (`29ea6fb6a 2026-03-24`).
Cargo.lock SHA-256:
`b3c8855ce1aab8f3cbf050276fce00ce1f5cec09c5bc495056a6e0b515258123`.
Locked dependencies include rustls 0.23.48 with ring 0.17.14,
quick-xml 0.41.0, rusqlite 0.43.0 with bundled SQLite, rcgen 0.14.12
and ctrlc 3.5.4. These are implementation versions, not module certificates.

Run from the repository root:

```sh
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
git diff --check
```

All four commands exited 0. The locked suite passed 24 integration tests:
6 framing, 6 device/channel/audit, 10 mTLS/relay/resource/monitoring, 1 profile
and 1 startup. Formatting and Clippy emitted no findings.

The test commands below are narrower selectors within that full run. Each
row's observed result means its assertions passed on this snapshot; historical
reference results are labeled separately. The checked-in tests preserve
synthetic failure inputs and assertion bounds. Temporary credentials, databases
and raw logs are deleted by fixtures and are not evidence artifacts to publish.

### Configuration keys used below

| Key | Tested configuration and boundary |
| --- | --- |
| T | [mTLS fixtures](../../tests/mtls.rs): generated temporary CA, localhost server certificate and separate client-auth certificates; rustls scripted clients verify hostname and CA; loopback ephemeral ports except the executable relay regression's dedicated 22089. No native TAK client. |
| B | Bootstrap listener without a device store: CA-valid clients share broadcast membership. Defaults: 64 connection workers, 10-second handshake/frame/write timeouts, 1 MiB event cap, 16-entry recipient queue. This is not managed channel isolation. |
| L | T with explicit library limits: three workers, 128-byte frames and two-entry queues for admission/partial-frame checks; 150 ms handshake or 300 ms frame deadline. Slow-reader case uses 256 KiB frames and 60-second frame/write deadlines. |
| D | [device fixtures](../../tests/device_access.rs): actual executable and operator subprocesses, temporary device SQLite store, generated credentials, localhost verification, `127.0.0.1:0`. Managed channel schema version 2; explicit grants, no default rights. |
| P | [profile fixture](../../tests/profiles.rs): D-style credentials and separate temporary profile database, committed synthetic alpha/beta ZIPs, real operator commands, test-only one-request TLS/HTTP adapter calling the production handler. Not the RT-09 production router. |

## Current transport and identity evidence

For each row, use `cargo test --locked --test TARGET FILTER`; omit FILTER to
run the entire target. The target/filter cells below are exact arguments.

| Behavior / evidence | TARGET FILTER | Config | Expected result | Observed result |
| --- | --- | --- | --- | --- |
| Original XML framing and bounded input ([RT-01](rt-01-mtls.md)) | `cot_stream` | In-memory readers, every byte split, inclusive 1 MiB boundary | Preserve original concatenated events; reject oversized, truncated and misnested input; deliver complete event without EOF | All six parser checks passed |
| Verified identity before handling ([RT-01](rt-01-mtls.md)) | `mtls authenticates_two_identities_and_rejects_bad_clients_before_handling` | T | Two distinct trusted leaf identities accepted; missing, expired and foreign-CA clients invoke no handler; oversized authenticated frame rejected | All positive and negative assertions passed |
| Startup validation | `mtls executable_rejects_invalid_configuration_with_context` | T, invalid arguments/PEM/bind cases | Reject missing or invalid flags, non-loopback address, bad certificate/key/trust and occupied address with context | All rejection assertions passed |
| Admission recovery | `mtls executable_keeps_accepting_after_a_rejected_client` | T+B | Rejected client does not stop subsequent trusted admissions | Process remained available; accepted-event assertions passed |
| Ordered relay, identity independent of CoT UID, reconnect without replay ([RT-02](rt-02-two-client-relay.md)) | `mtls executable_relays_original_frames_in_order_and_reconnects_without_replay` | T+B | Exact original bytes to other clients; no sender echo; distinct certificates with same UID; fresh delivery after reconnect | All executable relay assertions passed |
| Connection and handshake/frame bounds ([RT-03](rt-03-session-limits.md)) | `mtls bounded_sessions_release_handshake_and_frame_slots_without_interrupting_relay` | L | Excess socket closes; stalled handshake and oversized frame release slots; healthy relay continues | Closure, replacement admission and exact delivery assertions passed |
| Absolute partial-frame deadline | `mtls incomplete_frame_trickle_cannot_extend_deadline` | L, 300 ms frame deadline; one byte/50 ms | Partial-input trickle cannot retain slot indefinitely | Offender closed and replacement admitted; healthy relay passed |
| Slow recipient and shutdown cleanup | `mtls slow_recipient_queue_disconnects_and_shutdown_releases_address` | L, 100 approximately 250 KiB events | Slow reader closes before 15 seconds; healthy receiver gets all events; shutdown joins within two seconds; address reusable | Assertions passed, including same-address restart and fresh relay |
| Managed-session shutdown | `device_access bounded_listener_joins_policy_sessions_on_shutdown` | D, two slots, 128-byte cap, queue=1 | Close partial managed session plus stalled handshake, join watcher/writer and rebind | Shutdown and rebind assertions passed |

## Current authorization, audit and operational evidence

| Behavior / evidence | TARGET FILTER | Config | Expected result | Observed result |
| --- | --- | --- | --- | --- |
| Durable device policy and live disable ([RT-08](rt-08-device-access.md)) | `device_access operator_commands_persist_distinct_devices_and_revoke_live_access` | D, real init/create/list/disable; shared channel grants | Distinct enabled fingerprints survive process restart; disable closes partial session and denies reconnect; unlisted identity denied; failed mutation preserves state | All command, restart, relay, revocation and rollback assertions passed |
| Store failure closes access | `device_access store_failure_closes_idle_access_and_startup_never_creates_a_store` | D, remove store while client idle | Close existing access; fail startup without silently creating a store | Assertions passed |
| Directional channel isolation ([RT-10](rt-10-channel-membership.md)) | `device_access directional_channels_persist_and_live_changes_cover_duplicate_sessions` | D, alpha sender A/receiver B/both C, unrelated beta D, duplicate A/B sessions | Only alpha A→B/C and C→B; no echo/cross-channel/receiver-send; live removals and two restarts preserve policy | Full six-session positive/timeout-denial matrices passed |
| Explicit migration and failed policy writes | `device_access channel_migration_is_explicit_and_failed_updates_preserve_policy` | D, synthetic v1 DB and aborting SQLite trigger | Normal open rejects v1; init migrates without grants; failed update preserves prior rights; missing policy table errors | Migration, rollback and fail-closed assertions passed |
| Audit correlation and redaction ([RT-15](rt-15-audit-events.md)) | `device_access audit_correlates_commands_sessions_and_rejections_without_payloads` | D, synthetic token/coordinates, expired certificate, disable/reconnect | Configuration/init/create/disable/auth rejection/revocation records; verified fingerprint and common opened/closed session reference; unknown identity for failed TLS; positive timestamps; no payload/PEM/token/coordinates | All asserted audit fields, correlation and exclusions passed |
| Resource counters ([RT-16](rt-16-readiness.md)) | `mtls monitoring_` | T, one-slot/300 ms handshake fixture and empty managed store | Capacity/authentication/authorization counts reconcile with cleanup; readiness transitions | Both monitoring tests passed |
| Private monitoring and graceful executable stop | `mtls executable_emits_private_monitoring_and_gracefully_stops` | T+B, default limits, SIGTERM on macOS | Numeric/boolean allowlist; periodic ready=true; exit success; final ready=false and zero occupancy; no UID/coordinates/fingerprint in monitor records | All process/allowlist assertions passed |
| Assigned profile access ([RT-14](rt-14-device-profiles.md)) | `profiles assigned_profiles_survive_restart_and_enforce_current_device_identity` | P, max archive 4 MiB | Exact bytes/digest after store reopen, replacement/removal, other-device isolation, denial of disabled/unknown/missing identity, unavailable store errors | Module/adapter assertions passed; production HTTPS evidence absent |
| Package version | `startup executable_reports_its_package_version` | Compiled executable | Report Cargo package version | Passed; version alone does not identify this build, use source SHA above |

## Pinned reference and native-client evidence (not rerun for RT-24)

These records retain their original tested versions, configurations and observed
results. RT-24 indexes them; it does not promote them to current-build parity.
The pinned OTS setup is [documented here](../reference-server.md): OTS 1.7.0,
source `9133c42f40a5519c77469fa03013b0fb1e54f9bf`, image digest
`sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`.
Each linked record supplies the remaining dependency versions and exact config.

| Evidence / command | Expected and historically observed | Scope / absent evidence |
| --- | --- | --- |
| [RT-04](rt-04-reference-rebuild.md): `python3 tools/reference/rebuild_ots.py` | Two isolated installations on loopback 24089; fresh identities; trusted handshakes, missing-cert rejection and parser readiness passed | Pinned reference rebuild, not Rust authorization or deployment hardening |
| [RT-05](rt-05-scripted-exchange.md): `sh tools/reference/compare_exchange.sh --output /tmp/rt-05-exchange.json` | PyTAK 7.6.1, OTS/Rust loopback 25089/25090; announced peers exchange ordered TEST-001 and fresh event after reconnect | OTS requires announcement and reserializes XML; Rust preserves bytes. Not universal parity |
| [RT-07](rt-07-reference-https.md): `python3 tools/reference/https_reference.py` | Pinned OTS plus pinned Nginx, 27443/27089; ordinary login then `/api/me` returns 200 with token, 401 without; repeats after stack/network restart | Token-authenticated reference requests, not Rust HTTPS or certificate-authenticated HTTP qualification |
| [RT-14](rt-14-device-profiles.md): `python3 tools/reference/profile_reference.py` | OTS 31443/31489; synthetic alpha/beta profile replacement/removal and restart captured in [sanitized output](rt-14-reference-capture.txt) | OTS also returns global profile anonymously/across identities; Rust per-device policy deliberately differs |
| [RT-06](rt-06-atak-map.md): recorded build/send/ADB procedure | Rust `b606f59800ca8aaad667ebfa5407106c4907c756`, ATAK-CIV 5.5.1.8 (7f381e4d), bootstrap 26089; marker and changed coordinate visibly displayed | Historical display evidence only; repeated disconnect remains RT-06a gap. No managed-channel/native profile qualification |

## Responsibility and absent-evidence register

| Area | Server responsibility demonstrated | Operator responsibility | Inherited dependency / evidence still absent |
| --- | --- | --- | --- |
| Transport and resource limits | TLS admission, parser and bounded listener behavior above | Provision hostname-valid server chain/key and trusted client CA; select managed mode; protect keys; provision capacity | OS TCP/thread scheduling, rustls/ring and host clock. No production-load/RSS measurement, platform matrix or validated cryptographic module certificate/security-policy match |
| Device identity | Leaf-DER SHA-256 identity, enabled-state checks and live revocation | Bind issued certificate to intended device; protect CA; administer device lifecycle and SQLite permissions | OS filesystem/account security and CA issuance assurance. Human identity, named administrator authentication, external directory and deployment PKI assurance absent |
| Channel authorization | Persisted directional checks on sender/receiver and again before queued write | Explicitly create channels and assign/remove minimal grants; run explicit migration | SQLite transaction/storage behavior. Already-authorized/in-flight socket bytes cannot be recalled; no cross-platform or production concurrency qualification |
| Audit | Allowlisted best-effort stderr, command/session correlation and redaction | Collect listener AND administrative stderr; restrict access; retain/rotate/backup; attribute local commands to humans via OS audit | Trusted clock, OS/account audit and collector integrity. No durable/tamper-evident ledger, atomic DB+audit commit, collector failure delivery guarantee or crash-close guarantee |
| Additional audit hooks | Channel create/membership and profile assignment/remove calls exist in [channel](../../src/channel.rs) and [profile](../../src/profile.rs) | Collect their CLI stderr along with device commands | Current tests execute workflows but do not assert these hook records. Dedicated outcome/redaction evidence absent; channel membership record identifies device/mode but does not identify channel |
| Readiness | Local aggregate stderr and orderly signal shutdown | Drain collector, monitor availability, choose alerting and recovery policy | OS signals and collector. No remote monitoring, Windows signal evidence or durable counter history |
| Profile HTTP boundary | Durable handler checks current authenticated device and selects its assignment | Supply valid bounded TAK ZIP, maintain device/profile stores | RT-09 must mount `profile::Store::handle` in shared HTTPS router with verified TLS leaf, response length, no-store and quoted digest ETag; repeat actual binary fetch/restart/replace/remove/denial checks. Production endpoint evidence absent |
| Deployment and government assessment | Functional evidence scoped to this snapshot | Sponsor chooses system boundary, authority, baseline/revision, retention and operational procedures | RT-23/25 mappings, inherited-control attestations, backup/restore/release rehearsal evidence and authorization decision absent from this index; no readiness claim follows |

Older evidence is historical: for example RT-03's original lack of CLI signal
wiring is superseded by the RT-16 process test, while its partial-frame/idle
deadline limitation still applies to this tested build. Do not sum historical
test counts or treat an upstream dependency's existence as inherited assurance.

## Ticket disposition

Both RT-24 content criteria are covered: implemented behaviors have reproducible
commands, expected/observed outcomes, configuration and version, with missing
evidence explicitly separated from successful checks and responsibilities.
The coordinator owns checking the [ticket](../tickets/24-assemble-engineering-evidence.md)
and [backlog](../backlog.md) together and linking this index on integration.
RT-09 integration is an open profile workflow criterion, not a reason to claim
an unobserved production endpoint in this evidence inventory.
