# RT-19b — native enrollment, reconnect and re-enrollment

Observed 2026-12-09 17:57–18:03 MST (2026-12-10 UTC). The pinned Pixel app
successfully enrolled against the integrated CSR fix, connected to CoT with
the issued leaf, reconnected, and performed native re-enrollment with a new
key and leaf. Original QA files, settings, permissions and mappings were
restored and the original stream connected again.

## Pinned setup and method

ATAK-CIV `5.5.1.8 (7f381e4d)`, versionCode `1761249075`, on the QA Pixel 9;
the installed package version and debuggable flag were rechecked. No APK or
plugin was installed. Rust source was
`e755bc495aac1afacc69a874b16e3adb6190a2d1`, built with `cargo build --locked`.
Binary SHA-256:
`96af027ed959fefb6bea02371bbf582924b24da6affb2e7d6703c674da58a456`.

This follows the [RT-19 native capture](../rt-19/followup/README.md), using
the same public `CertificateEnrollmentClient.enroll` entry point. A temporary
Java JDI harness invoked the installed app's APIs on its main thread through
loopback JDWP. These are **instrumented native exchanges**, not a manual
enrollment-form test or a scripted HTTP substitute. The app generated both
RSA-4096 keys and CSRs, sent its own requests, processed the responses, stored
the credentials and established its own CoT streams.

Rust listened only on `127.0.0.1:19846` (HTTPS) and `127.0.0.1:19889` (CoT),
with a fresh device database, two-day CA, and one-day server certificate
containing `localhost` and `127.0.0.1` SANs. The temporary enrollment scope
`rt19b_native` bound a fresh secret to the actual app UID, which is redacted
from evidence. The native test endpoint was `127.0.0.1:19889:ssl`; device
8446 mapped to host 19846 and device 19889 to host 19889. Original reverse
mappings were never replaced. No channel memberships were granted: this
qualifies admission and accepted CoT traffic, not cross-client relay.

The CA-only PKCS#12 bundle and password were installed using
`AtakCertificateDatabaseBase.saveCertificateForServer` and
`AtakAuthenticationDatabase.saveCredentials`, scoped to `127.0.0.1`.
Readback confirmed identical bundle bytes, matching password and one loaded
CA. An initial `localhost` setup returned different stored certificate bytes
and failed before HTTP with a truststore password error. Using the distinct
IP host avoided that existing-host collision; it does not establish a new
server or PKCS#12 parser defect. All affected original host settings were
subsequently restored from the backup.

## Observed results

The [native log](native-client.log), [server audit](server-audit.log) and
[public certificate metadata](issued-certificates.json) establish the chain:

| Exchange | Native observation | Server / certificate evidence |
| --- | --- | --- |
| First enrollment | One trust anchor; RSA-4096 key generation; config and signClient/v2 transfers succeed; state reaches `complete` | Exactly one issued leaf at this point, fingerprint `6d595f5c…3315718` |
| First CoT connection | `CotService.addStreaming` adds the test endpoint; native log says connection is up | Authentication succeeds and session opens with that exact issued fingerprint; a 704-byte CoT event is accepted |
| First-leaf reconnect | `CotService.reconnectStreams` invoked | Another authenticated session opens with the same first-leaf fingerprint |
| Native renewal by re-enrollment | Same public enrollment API invoked again with saved scope credentials; fresh RSA-4096 key generation and signing complete | Second leaf `ece9d5ec…069d2a7`; both leaf and public-key hashes differ; exactly two leaves in the same scope |
| New-leaf connection | Enrollment completion automatically replaces the stream; native log reports connection up | First-leaf session closes; session opens with the second leaf, then accepts a 705-byte CoT event |
| New-leaf reconnect | Explicit native `reconnectStreams` invoked again | Another successful authenticated session uses the second leaf; further CoT events are accepted |

Public certificates were read from the app's stored client bundle through
its certificate APIs; private keys were not exported by the harness. Their
DER fingerprints exactly match the enrollment and TLS authentication audit
records. Both subjects are `CN=rt19b_native`. The temporary CA expiry caps
both leaf expiries, so the renewal demonstrates key/leaf replacement and
continued connectivity, not a later expiration date.

## Qualification limits

The native enrollment log explicitly reports `hostverification=off` for
both requests. The SDK bytecode for this public enrollment path passes its
quick-connect flag to the native enrollment call; this run used the ordinary
non-quick-connect path. The harness did not change hostname-verification
settings, system trust or permissions. A correct app-scoped CA was required,
but **strict hostname validation is not qualified**. This also corrects the
earlier follow-up's broad statement that hostname checks remained enabled:
that statement must not be applied to this native enrollment path. No
negative wrong-host or untrusted-CA challenge was run here.

Renewal here means operator-initiated re-enrollment through the public native
API while the existing leaf remains valid. Expiry-triggered scheduling,
expired-leaf recovery and a manual renewal UI were not exercised. No claim
is made about manual form UX, channel inheritance, profile reassignment,
mission reconnect or other app builds. The existing RT-19 OTS result remains
the reference observation; OTS was not rerun in this task.

## Restoration and validation

[Restoration verification](restoration.txt) records exact pre-test path and
SHA-256 inventories for 35 internal shared_prefs/databases/files files and
70 external atak files, checked with ATAK stopped before restart. Package
permission grant/flag lines and AppOps modes matched before/after. The
original `localhost:18089:ssl` stream connected after restart. Runtime logs
and access timestamps naturally change after the app resumes.

Only original reverse mappings `8083→8083` and `18089→18089` remain; no adb
forward remains. The temporary server was stopped and the device-side UI
dump removed. Private backups, temporary databases, CA/server keys, secrets,
raw logs and the temporary harness were deleted after extraction and
verification. Existing reference services were not changed.

Validation comprised the locked build, native trust readbacks, two native
enrollment completions, four fingerprint-correlated TLS admissions, accepted
CoT events, public-key comparison, restored file inventories, permission-mode
comparison, original stream reconnect, evidence sanitization, local Markdown
links and `git diff --check`. No production code changed. Backlog integration
remains coordinator-owned.
