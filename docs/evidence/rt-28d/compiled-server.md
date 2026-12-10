# RT-28d compiled plugin catalog

Follow-up: [native Package Management qualification](native/README.md) now adds
Pixel observations for listing, incompatible-plugin refusal, exact downloads
and denial cases; its explicit limitations supersede the native-work status below.

Observed 2026-12-10 UTC (2026-12-09 America/Phoenix). This is the compiled-server
portion only. No Pixel, ADB, QA port, existing reference stack, plugin loading
or device installation was used. The coordinator owns backlog and integration;
this change does not close RT-28d native acceptance.

## Implementation and boundary

[Operator guide](../../plugin-catalog.md), [catalog module](../../../src/plugin.rs),
and [executable HTTPS tests](../../../tests/plugins_http.rs).
The catalog is opt-in on the existing HTTPS listener. Local CLI provisioning
atomically stores operator metadata, exact APK bytes and a PNG icon in a
separate bounded SQLite database. It rejects unsafe ZIP paths and excessive
archive expansion, validates the expected digest, and preserves the explicitly
provisioned TAK prerequisite. APK signature and binary manifest inspection are
operator responsibilities; the server never interprets plugin code.

Index and artifact reads require the verified TLS leaf, current enabled device
policy and channel receive membership. Anonymous/forged-header/Basic-only reads
get 401, unregistered or disabled devices get 403, and send-only or unrelated
channel readers see 404. Revoking receive membership immediately hides entries
on subsequent requests. Local removal updates repository discovery and indexes.

The [reference contract](upload.md) supplied the 13-column CSV format and
versioned routes. Intentional differences are correct digest/prerequisite
publication, a generated all-version index, current authorization checks, and
normal HEAD representation metadata. A version prefix on artifact URLs retains
the captured reference's non-filtering lookup behavior. HTTP Range returns the
requested slice of the same published bytes. No web administration/upload API
or install flags were added.

## Real HTTPS evidence

The test starts the real `rusty-tak` executable with both listeners on
`127.0.0.1:0`; OS-assigned ephemeral ports are discovered from its startup
output. Each run generates private temporary CA/server/client credentials,
verifies the localhost server certificate and requires actual TLS certificate
verification for device identity. It kills and waits for only its own server,
then restarts with the same stores. Temporary credentials and database files
are deleted by the test harness.

[Signed-fixture capture](compiled-https-capture.txt) records two rounds, before
and after restart, with these retained [pinned fixtures](fixtures/pins.json):

| Fixture | Exact bytes | Published and downloaded SHA-256 | Preserved prerequisite |
| --- | --- | --- | --- |
| compatible | 12,815 | `8bd43301e38ad9ce378a2ff824111166e06432d86f6243e496e49e791afcf714` | `com.atakmap.app@5.5.1.CIV` |
| incompatible | 12,815 | `9735ffecc20514a77749ff6ffd13e9133986deff67b1926c36f9d3ce58ed50ec` | `com.atakmap.app@0.0.0.CIV` |

Both downloads equal the original APK bytes, not just their hashes. Versioned
indexes contain the matching row plus its PNG; the all-version index has both
rows. Tests assert the 13-column layout, digest, prerequisite, byte count, safe index
member names, repository versions, artifact HEAD length/no body, single-range
206, missing resources, denied readers, revocation and removal. Operator-side
negative checks cover traversal/backslash/absolute archive members, wrong
digest, missing prerequisite and oversized input. A separate automated test
fills the 128-entry catalog, verifies replacement at capacity, rejects a 129th
entry, and verifies aggregate capacity rejection leaves committed rows intact.

Reproduce the optional signed-fixture test with the externally retained APKs:

```sh
RT28D_FIXTURES=/Users/brian/.local/share/rusty-tak/rt28d-fixtures-20261209-v4 \
  cargo test --locked --test plugins_http pinned_signed_catalog_https -- --ignored --nocapture
```

No APKs or signing keys are committed. Default Cargo tests use a generated inert
ZIP fixture and exercise the same HTTPS flow; the signed test is explicitly
ignored by default and was run successfully here with both enforced pins.

## Validation

Toolchain: rustc `1.94.1 (e408947bf 2026-03-25)`, Cargo
`1.94.1 (29ea6fb6a 2026-03-24)`, local macOS arm64.

- [Locked Cargo suite](compiled-cargo-test.txt): 59 passed, 0 failed, 1 optional test ignored; exit 0.
- [Pinned signed APK HTTPS/restart test](compiled-https-capture.txt): exit 0.
- [Formatting](compiled-fmt.txt): `cargo fmt --check`, exit 0.
- [Clippy](compiled-clippy.txt): `cargo clippy --locked --all-targets -- -D warnings`, exit 0.
- `git diff --check`: exit 0.

The full-suite capture omits routine audit/monitor events and substitutes the
checkout path; it contains no private credentials or APK bytes. Initial local
compilation caught an unsupported SQLite `usize` decode and was corrected to
`i64` before the passing recorded runs.

## Open acceptance criteria

After RT-19 and coordinator release, native ATAK Package Management still must
demonstrate visible compatible/incompatible behavior, native download/digest
handling and the intended refusal of the incompatible fixture. The labels in
this report describe pinned metadata; they are not observed native acceptance.
Production-client signing-policy qualification also remains open, as described
in the fixture evidence. No plugin execution is necessary or authorized by
this server implementation task. No backlog checkbox was changed here.
