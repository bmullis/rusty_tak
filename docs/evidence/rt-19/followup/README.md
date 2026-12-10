# RT-19 follow-up — native enrollment, profiles and package retrieval

Observed 2026-12-09 17:24–17:38 MST (2026-12-10 UTC). This extends, and does
not replace, the [first run](../README.md). Enrollment and mission reconnect
qualification remain open. No production code changed.

## Pinned setup and method

The same QA Pixel ran ATAK-CIV `5.5.1.8 (7f381e4d)`, versionCode `1761249075`.
Rust snapshot `f35a37087fc35adbf5586662bf739f058d4afad5` was built with
`cargo build --locked`; binary SHA-256 was
`70119e235415a386304372e535b33a704f2808bb071806986ad65cca5af9376e`.
The existing OTS 1.7.0 image and pinned Nginx image are identified in the first
run. An isolated OTS web clone used a fresh database, explicit generated
security salt/secret, a temporary test user and a copied QA CA. Its HTTPS
sidecar listened only on loopback 19443. The original four QA containers and
their configuration stayed intact. An initial temporary account in the original
QA web fixture returned 401; the isolated fixture removed that authentication
setup ambiguity. The temporary original account was subsequently deleted.

Rust listened on loopback CoT 19089 and HTTPS 19444, with temporary managed
identity, package and profile databases. The existing synthetic Android and
sender leaves had bidirectional membership in channel `rt19`; the enrollment
grant bound `rt19_followup` to the actual client UID, which is redacted here.
The temporary HTTPS leaf included localhost and 127.0.0.1 SANs and was signed
by the QA CA. Trust and hostname checks remained enabled.

Package discovery/download used ATAK's ordinary Tools → Data Packages →
Download → existing QA server → rt19.zip → Download UI. Enrollment and the
first profile requests used the installed debuggable app's own Java APIs via
loopback JDWP: `CertificateEnrollmentClient.enroll` and
`DeviceProfileClient.getProfile` (onConnect=true, autoImport=true,
allowAllHostnames=false). These are **instrumented native client exchanges**,
not independent HTTP substitutes or qualification of the manual enrollment
form. App-scoped `AtakCertificateDatabaseBase` and
`AtakAuthenticationDatabase` APIs provided temporary host trust and known test
credentials. No system trust or permission was changed. A later normal stream
reconnect also fetched and imported the Rust profile.

Device API port was temporarily 19443, mapped to the selected HTTPS endpoint;
enrollment 8446 mapped to OTS 19443, Rust 19444, then an isolated diagnostic
proxy 19446. The proxy preserved the request body and recorded sanitized
metadata. Device stream port 18089 temporarily mapped to Rust 19089 for the
protobuf check. All mappings and app settings were restored.

## Results by evidence type

| Capability | Visual evidence | Downloaded data / native client observation | Server observation and remaining gap |
| --- | --- | --- | --- |
| Enrollment trust | No new retained screenshot | Missing temporary host CA reproduces zero anchors and invalid-enrollment-CA; correct host CA plus its password yields one anchor and reaches HTTP | This establishes a sufficient cause and working app-scoped setup, not the precise historical cause of the first run's form failure |
| OTS enrollment | Registration-complete dialog observed, not retained | Native key generation/config/signing succeeded; [client excerpt](native-client.log) | Config and signClient/v2 returned 200 in [OTS HTTP log](ots-http.log); renewal and use of newly issued identity were not qualified |
| Rust enrollment | No retained failure screenshot | Same native flow fails at signing with Other Error | Config 200; native signClient/v2 body 400. First product divergence is trailing-LF CSR parsing; see below |
| OTS profile | No UI preference assertion | Native downloaded/imported two files, then app preference `rt19SyntheticProfile=alpha` was read back | Connection profile returned 200; generated package also includes CA/preferences. Adjacent groups/all returned 500 in the isolated OTS fixture |
| Rust profile | No UI preference assertion | Native imported [synthetic beta profile](profile-beta.zip), then app preference read back as beta; normal reconnect repeated import | Connection profile returned successfully. Removal/renewal/denied-device scenarios remain outside this run |
| Rust package, RT-19a | [Cropped native detail dialog](rust-package-details.png) shows name, size, digest, and literal `null` user field | [Native download log](package-client.log): one attempt, verified, complete; actual device archive SHA-256 matches the fixture exactly | New native search route lists one permitted package and content route supplies it; the original route 404 is resolved for this build |
| TAK v1 update on Rust | [Cropped synthetic marker](protobuf-marker.png) shows RT19-PROTO and symbol | Native negotiated version 1; native map item moved from 35,-110 to 35.01,-110.02 | Authorized XML sender delivered through Rust's negotiated protobuf stream. This is a Rust client observation, not a new OTS protobuf comparison |
| Mission/Data Sync | First-run Tools/plugin inventory remains the UI evidence | No supported Data Sync entry identified; pinned SDK class inventory search for DataSync/mission-sync found none, installed Android package inventory shows ATAK without a TAK mission plugin | Mission subscribe/reconnect not exercised. Obtain and pin an appropriate supported mission component before closing; this run does not establish which official plugin/version is required or its availability |

[Client data transcription](client-data.txt) distinguishes tool-observed readbacks
from the retained raw, UID-redacted [native log excerpts](native-client.log).
The package archive is the unchanged [rt19.zip](../rt19.zip), 628 bytes,
SHA-256 `39ba04080c40a583b3ac7a3a153d01e933ac2e8a191adad132589fa0b4a75224`.
It was read directly from ATAK's incoming digest-named file after download;
this proves downloaded archive equality, beyond trusting the displayed digest.
Native processing selected `NoImportNoDelete`; no extraction claim is needed.
The `null` user display is a remaining metadata/presentation observation.

## First enrollment divergence and minimal fixture

The [native signing body](native-signing-body.txt) contains only a public CSR
for synthetic subject `CN=rt19_followup,O=Rusty TAK,OU=Enrollment`; it contains
no private key, token or device UID. It is 1,577 bytes: base64 DER wrapped at
64 columns and ending with LF. Decoding gives a valid 1,162-byte RSA-4096 CSR;
`openssl req -inform DER -noout -verify` passes.

The [diagnostic HTTP capture](enrollment-http.jsonl) records native
`application/octet-stream`, Accept `application/xml`, GET config 200 and POST
signClient/v2 400. `src/enrollment.rs` at this snapshot surrounds a bare body
with `BEGIN CERTIFICATE REQUEST\n{body}\nEND CERTIFICATE REQUEST`; the native
final LF therefore creates an extra blank line before END. Its PEM parser
rejects this before issuance. Replaying the captured request with the same
scoped identity and credentials produced [these results](csr-replay.json):

| Body | Bytes | Rust status |
| --- | ---: | ---: |
| Unmodified native capture | 1577 | 400 |
| Remove only final LF | 1576 | 200 |
| Remove base64 whitespace | 1552 | 200 |

To reproduce, provision a disposable enrollment grant for the chosen test UID,
POST the fixture bytes unchanged to `/Marti/api/tls/signClient/v2?clientUid=...`
with that user's Basic credentials and the two headers above, then replay a
copy with only the final LF removed. Keep credentials out of command output
and Git. The 200 replay is a diagnostic scripted result, **not** native Rust
enrollment success. This follow-up did not change the server parser.

Earlier app-scoped probes also showed that a deliberately wrong CA password
causes a different null-list exception; missing trust reproduced the zero-anchor
failure. Those pre-capture observations are transcriptions, not retained raw
logs. Correct trust solved the local blocker without weakening validation.

## Protobuf observation limits

The sender used the existing RT-06 PyTAK fixture, changing the port to 19089,
UID to `rt19-proto-001` and callsign to `RT19-PROTO`. Native protocol negotiation
at 17:36:11 was accepted before either update. A first point 35,-110 was read
from `MapView.getMapItem`; the [second synthetic event](synthetic-update.xml)
changed it to 35.01,-110.02. The map was centered through the installed app's
`updateView` API for the cropped screenshot. Sender TLS shutdown reported
`APPLICATION_DATA_AFTER_CLOSE_NOTIFY` after delivery; the two native readbacks
and displayed updated marker establish receipt despite that sender teardown
error. No real location, contacts or unrelated map content is retained.

## Restoration and checks

[Restoration verification](restoration.txt) records that, while ATAK was stopped,
all regular-file hashes in restored internal shared_prefs/databases/files and
external atak storage matched the pre-test backup inventories. After restart,
original QA client/CA certificates validated and the original localhost:18089
stream connected. AppOps modes were unchanged, API port was 8443, and the
synthetic profile key was absent. Background permission was denied, preserving
the original mode. Runtime logs/timestamps naturally change after restart.

Temporary services, QA user, debugger forwarding and additional reverse
mappings were removed. Original 8083→8083 and 18089→18089 mappings and all four
reference containers remain. Private backups, credentials, keys and full-screen
captures were excluded from Git and deleted after evidence extraction.

Validation: locked build, public CSR signature verification, downloaded archive
digest, archive integrity, image crop inspection, local Markdown links,
sanitization and `git diff --check`. Backlog remains coordinator-owned. Keep
RT-19 open for Rust native enrollment/renewal and supported mission reconnect.
