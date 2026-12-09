# RT-11 package evidence — 2026-12-09

The implementation and this report are committed on `bmullis/rt-11-data-packages`.
The workflow started from `bb3c0c5`; RT-09 through `dab0689` was merged before
compiled-server checks. The coordinator receives the final commit ID with this
report. Toolchain: rustc 1.94.1 (`e408947bf`), Cargo 1.94.1 (`29ea6fb6a`), CPython
3.14.7, Darwin arm64. Rust clients use locked rustls 0.23.48 and generated rcgen
credentials. No Android, WinTAK or iTAK qualification is claimed.

## Reference exchange captured before Rust implementation

```sh
python3 tools/reference/package_reference.py > docs/evidence/rt-11-reference-capture.txt
```

The script uses the RT-07 fixture, OTS 1.7.0 image digest
`sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`,
source commit `9133c42f40a5519c77469fa03013b0fb1e54f9bf`, and the pinned
RabbitMQ/Nginx images described in [RT-07](rt-07-reference-https.md).
Only isolated loopback ports 32443/32489 are used; the existing QA stack is
untouched. Every HTTPS request verifies the fixture CA and localhost hostname.
The script initially gives the sender and recipient IN/OUT membership in
`__ANON__`; only fixture permission administration uses direct SQLite. Every
package write, metadata update, search and download uses normal HTTPS routes.
After removing all recipient memberships, it repeats discovery and download,
then restores membership before the persisted stack restart.

The [raw sanitized capture](rt-11-reference-capture.txt) includes methods,
paths, statuses, content types, dispositions and complete textual bodies.
Binary bodies are projected to their exact byte count and SHA-256. The
deterministic fixture is [rt11.zip](../../tests/fixtures/rt11.zip): 148 bytes,
SHA-256 `5cc8834c17b5a19123e24794a1697f48dbab4f14a23e42d96b66fa7a14931f2e`,
containing `synthetic.txt` with `RT-11 synthetic package\n`.
The script generates those exact bytes and constructs a single `assetfile`
multipart part with filename `rt11.zip` and media type `application/zip`.
No supplied hash or creator UID is needed for the reference upload.

| Request | Observed OTS response |
| --- | --- |
| Sender multipart `POST /Marti/sync/missionupload` | 200, text/html, absolute metadata/tool URL using configured port 8443 (the fixture externally publishes 32443). |
| Empty upload | 400 JSON `{"error":"A file is required","success":false}`. |
| Recipient `GET /Marti/api/sync/search?hash=...` | 200 version-3 resource envelope; filename/name `rt11.zip`, size 148, matching hash and uid, mimeType `application/zip`, submitter `anonymous`, null creatorUid/tool/expiration, empty groups, nodeId and submissionTime. |
| Recipient GET content and metadata/tool | 200, original archive digest and size. |
| Recipient HEAD content | 200, empty text/html body. |
| Missing hash GET | 404 JSON with `success:false` and `No data package found with hash ...`. |
| PUT metadata/tool with `missionpackage` | 200 empty body; subsequent search has `keywords:["missionpackage"]`, tool remains null. |
| No certificate, no token, no cookie | Search, GET and HEAD of existing content still return 200. |
| Recipient after all channel memberships removed | Search and content still return 200 and expose the same bytes. |
| Clean stack/network restart using persisted private data | Recipient retrieves identical archive and keyword metadata without uploading again. |

The first capture established the protocol and missing access control before
Rust implementation; later replays added explicit channel removal, metadata
GET and disposition capture. All disposable containers, networks, volumes,
credentials and raw private artifacts are removed by the fixture.

## Rust checks

```sh
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
git diff --check
```

`tests/packages_http.rs` launches the compiled executable with generated
server/client certificates, private device/package stores, explicit alpha
sender/recipient grants and a separate beta identity. It uses the actual shared
HTTPS listener on an ephemeral loopback port with CA and hostname verification.
The request body's ZIP is byte-identical to the reference fixture.

| Acceptance/check | Expected and observed Rust result |
| --- | --- |
| Upload and metadata update | 200, reference-shaped absolute metadata URL; owner keyword PUT returns 200. |
| Process restart | Kill/wait the executable, start it again against the same stores; second alpha identity retrieves exactly 148 bytes with the reference SHA-256 and persistent keywords. |
| Allowed search / metadata GET / HEAD | Matching metadata envelope and digest; metadata GET returns original ZIP; HEAD returns 200 empty. |
| Outside beta identity | Both full search and hash-filtered search return an empty data array; guessed content and metadata IDs return 404. |
| Missing identity / wrong direction | No certificate gets 401; receive-only identity cannot upload (403); send-only identity cannot download (404). |
| Oversized HTTP body | Header declares more than the limit, server returns 413 before body transmission; no additional package appears. |
| Interrupted HTTP body | Client disconnects after a partial body; only the previously committed package remains discoverable. |
| Live membership removal | Subsequent recipient download returns 404. |
| Shared router preservation | Enrollment config returns 200 before upload and after package checks; existing enrollment tests cover enroll/renew/restart/revocation. |
| API persistence and failures | `tests/packages.rs` also checks a fresh-process reader, duplicate hash conflict without replacement, mismatched digest rejection, keyword write denial, revocation, incomplete multipart, reset readers, actual archive size limit, and missing storage returning 503 without recreating the database. |

The initial full-suite run caught an unintended 413 change on oversized
enrollment requests. The transport now retains the established 400 response
for non-package routes and uses 413 only for package uploads. The final locked
suite passed all 31 integration tests; formatting, Clippy with warnings denied
and diff whitespace checks passed. The final commit ID is reported to the
coordinator with this evidence.

## Differences and integration

OTS does not enforce the ticket's package access policy in this pinned setup.
Rust deliberately denies anonymous and cross-channel access, derives identity
from the verified leaf instead of creatorUid, computes and checks the digest,
and refuses duplicate-hash replacement. The required `channel` query is a Rust
extension; native-client channel selection remains unqualified. Rust's
submitter is the certificate fingerprint, nodeId is `rusty-tak`, and timestamps
describe its own transaction. Missing/forbidden IDs return an empty 404 body to
avoid disclosure rather than OTS's detailed error JSON. Rust accepts the single
ZIP multipart shape exercised here; see [operator contract](../data-packages.md)
for bounds, unsupported shapes and the 100-row discovery limit.

`Store::route` composes with the RT-09 listener and calls
`Request::authorized_device`. `src/main.rs` adds package initialization and
optional package store/origin configuration while preserving enrollment
fallback. `src/https.rs` changes only the package upload body limit and its 413
response. No second production router was built. Coordinator integration must
compose these small shared-file edits with concurrent RT-12/RT-14 route wiring
and update RT-11's ticket/backlog checkboxes together, linking this report.
The scripted acceptance criteria are exercised; native-client compatibility
and a production-scale storage/performance claim remain outside this evidence.

## Integrated verification

Package and profile routes coexist with enrollment on the same HTTPS listener. All 35 locked tests, formatting and Clippy passed on the integrated tree, including the compiled-binary package, profile and enrollment tests.
