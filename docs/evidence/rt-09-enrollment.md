# RT-09 enrollment evidence — 2026-12-09

Build identity: the commit containing this file and `src/enrollment.rs`,
`src/https.rs`, `tests/enrollment.rs`; the completion report provides its SHA.
Initial base: integrated main `371cbb44c170af1cc71f07486eeeb17382e8f71f`;
refreshed to main `bb3c0c5` before final verification to preserve RT-03,
RT-10 schema v2, audit/monitoring and the profile command.
Coordinator owns ticket/backlog checkboxes and integration.

## Pinned reference capture before implementation

Run `python3 tools/reference/enrollment_reference.py`. The fixture reuses RT-04/07
with OTS 1.7.0 image
`sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`,
RabbitMQ `sha256:d74949457982b2e9d353f8c983f6b490b3b19b83c75209761c338df4c886fc52`,
and Nginx `sha256:a8b39bd9cf0f83869a2162827a0caf6137ddf759d50a171451b335cecc87d236`.
Inspected [enrollment source](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/marti_api/certificate_enrollment_api.py)
is commit `9133c42f40a5519c77469fa03013b0fb1e54f9bf`.

The Python 3.14.7 client verifies the generated CA and localhost hostname.
HTTPS uses localhost:29443 and CoT localhost:29089; QA 18089 is untouched.
Each isolated random-named Compose project has a synthetic `rustytak_https`
user with user role and random password. Each round generates an RSA-2048 key
and CSR with CN `rustytak_https`, entirely outside Git. Raw logs, databases,
keys and credentials are deleted after teardown. No native TAK client is used.
The initial capture completed at 23:06 UTC before Rust implementation; the
final script also tests full PEM and uppercase UID and passed at
23:11:59–23:12:22 UTC, before and after a complete stack/network restart.

Signing requests use Content-Type application/octet-stream, the listed Accept
header and private-fixture Basic credentials. No cookie or application token
is reused. The committed script records exact request construction and response
assertions; variable certificate/credential values are not copied into evidence.

| Request | Result in both rounds |
| --- | --- |
| `GET /Marti/api/tls/config`, unauthenticated | 200 application/xml; ns2:certificateConfig, default namespace `http://bbn.com/marti/xml/config`, ns2 `com.bbn.marti.config`, O=`ZZ`, OU=`OpenTAKServer` |
| `POST /Marti/api/tls/signClient/v2?clientUid=rt09-synthetic`, missing/wrong Basic | 401, empty body |
| Same POST, valid Basic, bare base64 CSR, Accept application/json | 200 application/json with signedCert, ca0, ca1; ca0 equals ca1 |
| Same POST with clientUID spelling, full PEM CSR, Accept application/xml | 200 application/xml; XML declaration then enrollment/signedCert and enrollment/ca |
| Repeated POST, bare CSR, Accept text/plain | 200 text/plain with same JSON fields |
| Repeated POST, bare CSR, Accept `*/*` | 200 application/json with same fields |
| Each issued certificate and retained key reconnect to CoT | Verified TLS 1.2 handshake succeeds; synthetic CoT bytes submitted |
| Valid Basic, invalid CSR | 500 JSON with error field; raw exception content omitted |
| Persist active=false on user, then repeat signing | **200: disabled OTS user still receives a certificate** |

Renewal returned distinct serials. Final fixture serials were `014AC8`, `CE9F`,
`D294`, `C52D`; after restart `0178FF`, `015C21`, `2855`, `014706`. OTS validity
was 2026-12-09 through 2036-12-06 (3650 days). Final CA SHA-256:
`a25d5504579f35a79d5f59836540405aef2decd40927beb2ec15a8b7040adb03`.
The script restores active=true between rounds and asserts the observed
disabled-user issuance, preserving the gap. Reference reconnect proves TLS
admission, not map display or application authorization after account disable.

## Rust client-visible verification

Toolchain: rustc 1.94.1 (`e408947bf`), Cargo 1.94.1 (`29ea6fb6a`), Darwin arm64.
Cargo.lock pins dependencies. Tests generate ECDSA credentials with rcgen
0.14.12, connect with rustls 0.23.48 and launch the binary on ephemeral
loopback ports with temporary SQLite state. Operator commands and restart
use real subprocesses.

| Check | Expected and observed |
| --- | --- |
| Config, four Accept values, PEM/base64 CSR, UID spelling aliases | 200 with expected response envelopes and content types |
| Missing, short wrong and correctly sized wrong credentials | Empty 401 |
| Wrong scope UID | 403 without creating a device |
| CSR requests attacker CN, CA, serverAuth and SAN | Scoped username CN; no CA/SAN; clientAuth only; 30-day expiry and five-minute backdate |
| Malformed CSR and altered signature | 400 |
| New-key renewal | Different certificate, both leaves authorized |
| Initial enrollment and directional grants | No implicit memberships; explicit grants copied on renewal; receive-only updates and removals apply to every sibling leaf |
| Restart then original/renewed key CoT connections | Renewed sender's exact synthetic event reaches original receiver, preserving unknown detail |
| Disable original fingerprint | Both live sessions close; all sibling leaves disabled; renewal 401 |
| Restart after disable | Renewed CoT certificate denied; renewal still 401; repeat grant cannot re-enable |
| Expired credential and pre-issuance scope disable | 401 |
| SQLite trigger aborts mapping insert | 500; inserted device rolls back; zero persisted devices |
| Oversized body, duplicate Content-Length/Authorization, transfer encoding | 400; subsequent config request succeeds |
| CA/key mismatch | Configuration rejected |
| Captured server logs | No credential, Authorization header or CSR marker |

Commands: `cargo test --locked`, `cargo fmt --check`,
`cargo clippy --locked --all-targets -- -D warnings`. Final results accompany
the completion SHA; the suite includes existing framing, mTLS, device policy
and relay regressions. [Operator documentation](../enrollment.md) specifies
expiry, renewal, scope revocation, failure rules and the HTTPS mounting seam.

Final integrated result: all 27 integration tests passed (6 framing, 6 device/
channel, 3 enrollment, 10 mTLS/session/audit/monitoring, 1 profile, 1 startup).
Formatting, warning-denying Clippy, Python AST parsing and `git diff --check`
passed. No RT-09 Compose containers remained after reference cleanup.

## Intentional differences and gaps

Rust denies disabled/expired scopes instead of reproducing OTS's disabled-user
issuance. Credentials scope enrollment to one username/UID, rather than general
account access. CSR privileges are replaced and certificates last 30 days,
capped by CA expiry. Invalid CSR returns empty 400 rather than an
exception-bearing 500. Config organization values identify Rusty TAK. Base64
wrapping, JSON whitespace and incidental HTTP headers are not byte-for-byte
clones; the certificate response structure and content types match.

ATAK, WinTAK and iTAK remain unqualified. Rust reconnect tests use ECDSA while
the reference uses RSA-2048. Expiry is verified from encoded dates and forced
credential expiry, not a month-long soak. Credential rotation/reactivation,
CRLs/OCSP and automatic client renewal scheduling are not implemented.
HTTPS is bounded and loopback-only. Profile/content mounting belongs to a
follow-up; verified TLS leaf and current device-policy helpers are available.
Existing profile assignments remain fingerprint-keyed in their separate store;
automatic profile reassignment across certificate renewal is not included.
No broad parity or native-client qualification claim is made.
