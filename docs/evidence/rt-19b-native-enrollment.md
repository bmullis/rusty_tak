# RT-19b compiled-server enrollment

Observed 2026-12-09 MST (2026-12-10 UTC), using Rust 1.94.1
(`e408947bf`, 2026-03-25) and Cargo 1.94.1 (`29ea6fb6a`, 2026-03-24).

The [RT-19 capture](rt-19/followup/README.md#first-enrollment-divergence-and-minimal-fixture)
identified a bare base64 CSR with 64-column wrapping and a final LF. Wrapping
that body directly in PEM introduced a blank line before the END boundary.
The server now removes only trailing XML whitespace from bare bodies before
wrapping them. It validates the bare body's alphabet explicitly, then retains
the existing rcgen CSR parser and signature verification. PEM handling and
scope authorization are unchanged. No dependency changes are required.

The new `native_line_endings_preserve_signature_and_scope_checks` integration
test starts the compiled binary with temporary stores and a fresh CA. It
generates fresh synthetic signed CSRs and sends HTTPS POST requests with
`Content-Type: application/octet-stream` and `Accept: application/xml`.
These fixtures model the captured wire formatting; they use rcgen-generated
EC keys, not the captured RSA-4096 key or device identity. No captured request,
private key or enrollment credential is committed as a new fixture.

| Check through compiled listener | Observed result |
| --- | --- |
| Bare CSR, 64 columns, final LF or CRLF | 200 with XML enrollment response |
| Same bodies with trailing space, tab, CR and LF | 200 |
| Issued leaf used with the retained fresh private key | Verified mTLS handshake to CoT succeeds |
| CSR requests another CN, SAN, CA and serverAuth privileges | Leaf has scoped CN, no SAN or CA authority, clientAuth only |
| Altered signature, invalid base64, trailing junk, Unicode whitespace or whitespace-only body | Empty 400 |
| Correct credential with another device UID | Empty 403 |
| Database after successful and rejected requests | Exactly four leaves and scope mappings; no channel memberships or rejected-request devices |

The first regression run also exposed that the PEM dependency accepts Unicode
whitespace. The explicit bare-body alphabet check ensures that only XML
whitespace is allowed in this path. Existing enrollment tests cover missing
and incorrect credentials, expired/disabled scopes, transactional rollback,
renewal grant inheritance, relay, restart and scope-wide revocation.

Validation commands:

```sh
cargo test --locked --test enrollment
cargo test --locked
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
git diff --check
```

All commands passed: four enrollment integration tests and 60 tests across
the full locked suite, with no failures; format, Clippy and diff checks were
clean.

At the time of this compiled-server run, only that acceptance criterion was
complete. The [subsequent native run](rt-19b-native/README.md) qualifies native
API enrollment, reconnect, re-enrollment and restoration, with explicit
hostname-verification and UI/scheduling limits. The Pixel was not
accessed and no QA settings were changed during the compiled-server run.
Native app enrollment, reconnect using the issued identity, and native
renewal were still open at that point; the automated mTLS check alone was not
native ATAK qualification.
