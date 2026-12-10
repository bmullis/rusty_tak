# RT-29 · Provisional local capability and release report

Refreshed 2026-12-09 America/Phoenix from current main snapshot
`2827f77fea762b6db52da8372b913f5bd925e6bc`. This is a local documentation
snapshot, not a published release or deployment approval. **RT-29 remains
open**: RT-19, RT-20 and RT-21 are incomplete. RT-18 and the RT-28 inventory
are complete, but completion of an inventory does not qualify its listed gaps.
The coordinator owns integration and backlog changes.

This report consolidates [parity](parity.md), the
[release rehearsal](evidence/rt-18/README.md), and linked observations. It
adds a fresh local release rehearsal, without rerunning native devices or
reference servers. A passing observation applies only to its
listed server build, client and configuration; it does not transfer to the
rehearsed artifact or current HEAD automatically. Scripted receipt, native
API readback and visible client display are distinct evidence classes.

## Rehearsed artifact

| Field | Recorded identity |
| --- | --- |
| Version | Rusty TAK 0.1.0 |
| Tested clean source commit | `2827f77fea762b6db52da8372b913f5bd925e6bc` |
| Recorded main baseline | `2827f77fea762b6db52da8372b913f5bd925e6bc` |
| Platform / target | macOS 27.0.1 (26A434), arm64; `aarch64-apple-darwin` |
| Toolchain | Rust/Cargo 1.94.1; rustc `e408947bfd200af42db322daf0fadfe7e26d3bd1`, LLVM 21.1.8 |
| Other host prerequisites | Apple clang 21.0.0 (`clang-2100.3.34.2`), Python 3.14.7 |
| Executable SHA-256 | `7b1210835d3bdc58897b0e4ae0e558fa3a28f446b9bea36ca7f34ce2e10f1b34` |
| Source archive SHA-256 | `7da92819e1716fb063191e495fe0d3aba6fe4203dbb885ae8551f28dad80d658` |
| Cargo.lock SHA-256 | `b0791c8da4388ee81e63d5d8dca9c858ea1c902a0bef8f4ad08f71dfa493c7bf` |
| Dependency inventory SHA-256 | `296f7cf13f7609fc0a6b768bce757ee7f0b2dc128dd8340a00e9f5d418f8dc43` |
| Recorded local bundle | `/private/tmp/rusty-tak-rt29-release-20261209-2827f77` |

The [manifest](evidence/rt-29-candidate-refresh/manifest.json),
[toolchain log](evidence/rt-29-candidate-refresh/rustc.log),
[dependency inventory](evidence/rt-29-candidate-refresh/dependencies.json) and
[checksums](evidence/rt-29-candidate-refresh/SHA256SUMS) identify the artifact. The rehearsal
passed on December 9 local time / December 10 UTC. Its eight recorded commands
exited zero: toolchain inspection, frozen/offline release build and tests,
formatting, Clippy with warnings denied, Python recovery checks and version
output. There were 55 integration and 5 library tests (60 passed, 0 failed, 1 optional
test ignored). The separate signed-fixture release test passed. All 12 candidate
files and all 12 prior RT-18 bundle files passed checksum verification.
The [refresh evidence](evidence/rt-29-candidate-refresh/README.md) retains the
new logs and supplemental manifest; the prior bundle remains intact.

| Capability on this exact artifact | Passing observation and limits |
| --- | --- |
| Authenticated streaming and reconnect | Generated rustls clients received original frames in order, no sender echo, and no replay after reconnect. |
| Admission and managed authorization | Missing credentials rejected; healthy clients subsequently admitted; revoked partial-frame session closed; unknown/disabled identities denied across restart. |
| Readiness, counts and shutdown | Compiled executable emitted readiness/counts, accepted SIGTERM and exited successfully with not-ready and zero-active counts. |
| Durable mission, package and profile recovery | Three populated stores restored into a new directory with equal logical SQLite dumps; mission/history, package hash/bytes, assigned profile bytes and disabled-device HTTP 403 verified through the restarted artifact. |
| Interrupted restore and rollback | Interrupted restore produced no completion marker, left original stores intact and allowed boot of the prior dataset. |

All rows above refer to the named executable tests in the
[RT-18 observation table](evidence/rt-18/README.md#commands-and-observations)
and were rerun in the [refreshed release log](evidence/rt-29-candidate-refresh/test.log).
The new suite also passes native package discovery, CSR whitespace, plugin
catalog and federation v2 mapping/framing fixtures; the separate signed-fixture
test verifies exact APK bytes before and after restart.
These are generated test clients, not installed ATAK, WinTAK or iTAK builds.
Shutdown and recovery were separate fixtures; backup followed kill-and-wait,
not a single uninterrupted graceful shutdown/backup/restore scenario.

Use the [local operating instructions](local-release.md) and
[state recovery procedure](state-recovery.md). Keep the bundle and operational
keys outside Git; both temporary bundles were present and checksum-verified
during this refresh, but longer-term retention requires protected storage.
Only the macOS artifact was rehearsed. The environment is
not hermetic, checksums are unsigned, and cross-machine bit reproducibility,
load qualification, online backup, power-loss durability, production key
escrow and live directory recovery are unverified. The plugin catalog and
native CSR parser fix are included in this refreshed
artifact; historical native observations below retain their original build pins.

## Client/server capability matrix

All Android rows use the installed Pixel 9 ATAK-CIV **5.5.1.8 (7f381e4d)**,
versionCode **1761249075**, APK SHA-256
`cbb51757d8adaa5c24186d17153472c7a6df40f3c923aa9b5d8f3c69f748d007`.
OTS means **OpenTAKServer 1.7.0**, source
`9133c42f40a5519c77469fa03013b0fb1e54f9bf`; the content reference image is
`sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`.
Each linked run records its transport, identities and scoped synthetic inputs.

| Server build | Client build / evidence class | Verified outcome | Boundary / open result |
| --- | --- | --- | --- |
| OTS 1.7.0 | Android above; PyTAK 7.6.1 sender; native UI | TEST-001 displayed at (35, −110). [Reference observation](parity.md#reference-observations-on-2026-12-09) | UID confirmed in server record, not recipient UI. USB-tunneled local TLS. |
| OTS 1.7.0 and Rust `48b077cd6b84421480492a54ba70bfb84a421890` | PyTAK 7.6.1 and CPython 3.14.7 recipient; scripted | Ordered marker receipt and fresh receipt after reconnect on both. [RT-05](evidence/rt-05-scripted-exchange.md) | Equivalent broadcast access; no group-isolation or native-display claim. No offline replay in the bounded observation. |
| Rust `b606f59800ca8aaad667ebfa5407106c4907c756` | Android above; native UI | Marker and changed coordinate displayed. [RT-06](evidence/rt-06-atak-map.md) | Repeated roughly ten-second disconnections; retries required. |
| Rust QA debug binary SHA-256 `fb9e22ae7968d021214b99e2ee7435c88cbd19b6925925e060ba81f6da928291` | Android above; native UI and connection logs | Fresh update at 103 seconds; same session remained until deliberate teardown at 125 seconds. [RT-06a](evidence/rt-06a-idle-atak.md) | Resolves the observed idle gap for XML, CA-only broadcast; does not establish managed-channel/protobuf endurance. |
| OTS 1.7.0 | Android above; native package UI and instrumented APIs | Package retrieval in first run; native signing and profile import/preference readback in follow-up. [RT-19](evidence/rt-19/README.md), [follow-up](evidence/rt-19/followup/README.md) | Issued-identity reconnect and renewal unqualified; profile has readback/log evidence, no preference screenshot. |
| Rust `f35a37087fc35adbf5586662bf739f058d4afad5` | Android above; native UI, archive readback and APIs | Native package download exactly matches fixture digest; profile import/readback and repeat import on normal reconnect; TAK v1 negotiated and marker moved. [Follow-up](evidence/rt-19/followup/README.md) | Package UI displays literal `null` user metadata. Rust enrollment signing returned 400 on native trailing-LF CSR. Native mission reconnect untested. |
| Rust fix recorded in `e761ba4941d8766359180c59480375c837d2787d` | Compiled-server HTTPS/mTLS tests, generated EC CSRs; no native client | LF/CRLF/trailing XML whitespace accepted, issued identity establishes mTLS, invalid/scope cases denied. [RT-19b](evidence/rt-19b-native-enrollment.md) | Full locked suite: 60 passed. Models native formatting; does not replay captured RSA identity or prove native enrollment/reconnect/renewal. |
| OTS 1.7.0 and Rust | WinTAK: no installed build pinned | **Unverified**. [RT-20](tickets/20-verify-wintak-workflows.md) | Windows QA runtime and authorized installer/build required before marker/reconnect, package, mission and profile comparisons. |
| OTS 1.7.0 and Rust | iTAK: no installed build pinned | **Unverified**. [RT-21](tickets/21-verify-itak-workflows.md) | Provisioned iOS QA device and authorized pinned app required; observed device and booted simulator inventories had no iTAK. |

Subsequent [native enrollment evidence](evidence/rt-19b-native/README.md) at
Rust `e755bc495aac1afacc69a874b16e3adb6190a2d1` qualifies instrumented native
enrollment, issued-leaf reconnect and operator-initiated re-enrollment with a new
key/leaf. It supersedes the enrollment-open status of the historical rows above.
Strict hostname validation, expiry-triggered renewal and manual enrollment UI
remain unqualified; this refresh did not rerun those native observations.

No supported mission/Data Sync workflow was identified in the installed Android
build and inspected SDK. Obtain and pin an appropriate supported component
before native mission testing; this is not proof that every ATAK build lacks
mission support. Scripted mission reconstruction is separately evidenced by
[RT-13](evidence/rt-13-mission-sync.md), using CPython 3.14.7 against OTS and a
compiled Rust worktree based on `06f421f2f202ee0bd87d9d2da69d95f0cf4d9980`.
That base commit alone is not an exact tested implementation pin. The refreshed
artifact provides compiled Rust mission/restore assertions, not a
new paired OTS or native-client run.

## Other observed capabilities and protocol differences

The official reference below is TAK Server **5.7-RELEASE-14**, source
`5187abd46d827d37cfc5708805eced197a837e49`. It is an adapted source build,
not the packaged release: UI lint was bypassed, frontend dependencies were
unlocked/assets regenerated, and a generated-protobuf patch warning remained.
The [RT-26 build record](evidence/rt-26/official-5.7-continuation/README.md)
and each run's pins preserve those qualifications.

| Capability / tested combination | Observation and explicit difference |
| --- | --- |
| XML streaming, RT-05 | OTS required EUD announcements before delivery and reordered XML attributes; Rust delivered before announcements and preserved frames. These are differences, not full byte-level parity. |
| Idle XML heartbeat, RT-06a | Live OTS and Rust echoed `t-x-c-t` only to its originating session. Rust also starts the incomplete-frame deadline at frame input rather than idle connection time. |
| Mission HTTPS polling, RT-13 | Final membership, marker details and package digest reconstructed. OTS ignored history start time, omitted a package re-add transition, retained history after unsubscribe and returned empty `/cot` for this flow. Rust repairs those cases and adds an exclusive durable `after` cursor. Upload route, resource UID and token behavior differ. |
| TAK v1 encoding: official adapted build and Rust `1d12eb61baa669ca40ff85f7c7a76282611706e9`; Python 3.11.18 reference / 3.14.7 Rust clients | XML fallback, fresh v1 negotiation and bidirectional XML/protobuf conversion preserved UID, nonzero point and unfamiliar detail. Official accepted a request after 65 seconds; Rust retained XML. After version-99 rejection, bounded retries received no official response but succeeded on Rust. Bad-magic and oversized-length handling also differed. [RT-28a live traces](evidence/rt-28a-live/README.md) |
| Outgoing federation v2: official adapted build and Rust worktree based on `f6d7d056b0ff897b91c424054cddc18a4c039046`, exact [source digests](evidence/rt-27a/source.sha256); Python 3.14.7 probes | Bidirectional synthetic receipt, static directional group denial/restoration, wrong-pin denial and fresh delivery after reconnect passed. v2 is HTTP/2 gRPC, unlike experimental Rust XML federation and unlike client v1 framing. Only one outgoing peer/channel is qualified; inbound v2 server, hubs and multi-hop are unsupported by this implementation. [RT-27a](evidence/rt-27a/README.md) |
| Directory authentication: official adapted build, OTS 1.7.0, Rust fresh/cached bridge; scripted OpenLDAP fixture | Official certificate and password group delivery passed; outsider/group-removal cases had no delivery. The synthetic `employeeType=disabled` marker still delivered on official, unlike Rust's explicit eligibility rule. OTS grouped login returned 500 on list-valued `cn`; disabling group lookup allowed generic login but did not qualify group delivery. OTS directory peer verification remains a gap. [Official/OTS evidence](evidence/rt-28b/official-directory.md) |
| Rust directory admission follow-up based on integrated `34abdf4`; scripted clients | Fresh mode verified LDAPS at admission, denied disabled/group-removed/outage cases and revoked affected sessions without extending the original lease. Cached mode admits until lease expiry absent an observed update. Full disabled-account/outage equivalence and directory-backed enrollment remain open. [Fresh/cached evidence](evidence/rt-28b/fresh-admission-and-ots.md) |
| Local administration: Rust executable digest in [results](evidence/rt-28c-results.json); Orca Chrome 156.0.8078.129 / Electron 45.6.1 | Browser created a certificate-backed local user and changed directional groups; scripted reconnect enforced them; non-admin denied. Test-only loopback proxy bridged browser HTTP to verified backend HTTPS. Browser-native certificate trust and live official UI parity were not tested. Official UI comparison is source documentation only. [RT-28c](evidence/rt-28c-browser-admin.md) |
| Inert plugin catalog: implementation `77315e9`, evidence `11b63f9`; executable HTTPS tests with pinned signed fixtures | Exact APK bytes/digests, 13-column indexes, prerequisite preservation, range/HEAD, denial, revocation and restart passed. Rust intentionally corrects reference digest/prerequisite publication and adds an all-version index. [Compiled evidence](evidence/rt-28d/compiled-server.md), [reference upload comparison](evidence/rt-28d/upload.md) |

Rows with a base revision or implementation commit rather than a tested binary
digest retain that provenance limitation; they are historical scoped results,
not a reproducible claim that the base commit alone passed. Official protobuf
comparisons used nonzero values; zero-valued/proto2 compatibility remains
unqualified. Official output rewrites times/adds flow tags and may normalize
detail. Federation success does not imply byte identity, arbitrary routing,
offline replay parity or endurance beyond the recorded windows.

Subsequent [native RT-28d evidence](evidence/rt-28d/native/README.md), pinned
to Rust snapshot `d6e1ad182f3da26b4aa433629aca71fddfaf3bbe`, qualifies
listing, incompatible-fixture refusal, exact native downloads and denial.
Fresh-download digest mismatch rejection was not demonstrated; the exercised
native path accepted the OTS catalog's wrong hash. Installation, execution and
production signing-policy qualification remain outside that run.
Taky 0.9 (`73116b824edef58823c0eaa0856b6e0ef2c66a75`) has source-inventory
coverage only, not a verified runtime/client combination. The
[RT-28 inventory](rt-28-capability-inventory.md) separately records deferred
extensions, video/media, voice, operational browser map/token login, non-point
CoT workflows, radio adapters, retention administration and incident reports.
Those are unverified Rust workflows, not capabilities inferred from point relay.

## Conditions before completion, publication or agency review

| Gate | Required evidence / decision | Current status |
| --- | --- | --- |
| RT-29 dependencies | Complete RT-19 supported mission reconnect; RT-20 Windows and RT-21 iOS comparisons with build identities and per-workflow evidence. | Open. RT-18 rehearsal and RT-28 inventory are available. Unsupported/unavailable cases must have evidence rather than assumed support. |
| Candidate identity | Rehearse the exact intended later candidate if later code is to be included; retain its artifact, source, inventory and checksums with matching client evidence. | Current main snapshot was rehearsed locally with 60 passing tests plus the separate signed-fixture test; native-client observations remain pinned to their original builds. |
| Outbound license, [RT-22](tickets/22-select-the-open-source-license.md) | Maintainer selects license, approves text, and verifies release metadata and third-party notices/distribution conditions. | Open; dependency inventory and bundled skill license do not choose the project's outbound license. |
| Sponsor scope, [RT-23](tickets/23-scope-the-government-deployment.md) | Sponsor supplies authority, jurisdiction, system boundary, sensitivity, agreement, hosting assumptions, selected baseline/revisions and responsible parties; resolves validated-cryptography applicability. | Open; no sponsor-approved applicability or deployment authorization. |
| Requirement mapping, [RT-25](tickets/25-map-the-sponsor-baseline-and-ticket-gaps.md) | Map each selected obligation to source revision, owner, implementation/operator/inherited responsibility, verification and gaps; ticket unresolved gaps. If applicable, match module certificate, approved configuration and environment. | Blocked on sponsor scope. [RT-24 engineering evidence](evidence/rt-24-engineering-index.md) is available, but functional tests are not a compliance finding. |
| External publication and agency review | Resolve license and intended release scope; submit scoped evidence and outstanding gaps to the responsible authority for its decisions. | No publication, push, repository exposure change or external deployment is authorized or performed by this report. |

The [requirements register](government.md) treats federal publications as
candidate references with applicability undetermined. This report records
existing gates only; it selects no legal baseline or cryptographic validation
claim. Final acceptance and authorization remain with their recorded owners.

## Report validation

The refreshed artifact identity fields match its manifest, retained command logs
and inventory match their digests, and both original bundle checksum lists pass.
The supplemental signed-fixture records also pass their checksum list. All 52
local links in this report and the refresh README resolve; Markdown-only
`git diff --check` passed. The full evidence diff reports final blank lines in
two raw Cargo logs, preserved verbatim to retain their recorded hashes.
No Rust code changed; release
fixtures were rerun as documented above, with no devices or reference servers.
Final RT-29 acceptance and external publication remain open.
