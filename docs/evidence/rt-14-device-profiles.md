# RT-14 profile workflow — 2026-12-09

Implemented durable assignments, local operator commands and the production
HTTPS mount. The [binary verification below](#production-https-integration)
completes the local acceptance criteria after RT-09 integration. The coordinator
owns integration and the backlog.

## Pinned reference capture

Run `python3 tools/reference/profile_reference.py`. This reuses RT-07's pinned
OTS 1.7.0 image, RabbitMQ, Nginx and disposable credential provisioning; see
[the exact image identities and TLS configuration](rt-07-reference-https.md).
Only loopback 31443 (HTTPS) and 31489 (CoT) are published, under a random
`rustytak-rt14-*` project. Python 3.14.7's standard-library HTTPS client verifies
the fixture CA and localhost hostname. No native TAK client is claimed.

The fixture inserts a synthetic global `device_profiles` row using SQLite
inside the disposable web container: key `rustytakSyntheticProfile`, value
`alpha`, class `class java.lang.String`, enrollment false, connection true,
active true, current publish time. This is fixture setup, not evidence for the
OTS administrative HTTP API. Its schema has no identity assignment column.

Every request is a fresh HTTPS connection, `GET`, `Accept: application/zip`;
no tokens, cookies or caller-supplied certificate headers are used. Nginx supplies
the verified peer certificate header, or an empty value for no certificate.

| Case | Request target | Client certificate | Actual result |
| --- | --- | --- | --- |
| Initial profile | `/Marti/api/device/profile/connection?syncSecago=0` | `rustytak-sender` | 200, `application/zip`, synthetic value `alpha` |
| Guess another profile name | Same target plus `&name=rustytakSyntheticProfile` | `rustytak-recipient` | 200, same synthetic value `alpha` |
| Missing certificate | Initial target | None | 200, same synthetic value `alpha` |
| Replace row value | Initial target | Sender | 200, value `beta` |
| Remove row | `/api/connection?syncSecago=0` | Sender | 200 ZIP, synthetic entry absent |
| Clean stack/network restart | Initial target, before rewriting restored row | Sender | 200, persisted value `alpha` |

Returned archive structure, identical in all cases:

```text
MANIFEST/manifest.xml
5c2bfcae3d98c9f4d262172df99ebac5/preference.pref
5c2bfcae3d98c9f4d262172df99ebac5/truststore-root.p12
```

Only the synthetic entry and archive names are printed. The full ZIP contains
generated CA material/passwords and is never saved or committed. OTS generates
a fresh manifest UUID, so archive digest equality is not an OTS contract here.
Both initial and restarted runs passed all five request cases; teardown removed
the isolated stack, volumes and private temporary data. The initial exploratory
run modified SQLite through the host bind mount and returned stale `alpha`
after replacement; the committed fixture executes mutations in the container,
and replacement then consistently returned `beta` before and after restart.
The successful run's [sanitized capture](rt-14-reference-capture.txt) preserves
the exact targets, identities, statuses, MIME types and synthetic projections.

This deployment does **not** deny cross-identity or anonymous profile access.
The Rust assignment requirement deliberately strengthens these observed global
semantics; no claim of OTS per-device assignment parity is made. Enrollment,
positive syncSecago incremental filtering, LDAP preferences and native-client
profile import remain outside this capture.

## Rust operator workflow and integration contract

```sh
cargo run --locked -- profile init --store profiles.sqlite
cargo run --locked -- profile assign --store profiles.sqlite --devices devices.sqlite --id LEAF_SHA256 --name synthetic --file tests/fixtures/profile-alpha.zip
cargo run --locked -- profile remove --store profiles.sqlite --id LEAF_SHA256
```

The device must already be enabled in RT-08's store. Assignment atomically
replaces one identity's name and archive; removal is idempotent. A separate
SQLite database holds bounded (4 MiB maximum) opaque archive bytes. The server
does not extract or validate ZIP content: operator-provided archives must be
TAK-compatible. Startup never silently creates a missing profile database.

Mount `profile::Store::handle(&devices, verified_leaf, method, target)` on the
shared router. Supply leaf DER only from successful TLS authentication, never
an HTTP header or client UID. The module rechecks device authorization for each
request, derives the same SHA-256 certificate identity as RT-08, and selects
only that identity's row. Profile names and query parameters do not select rows.

Supported GET routes are `/Marti/api/device/profile/connection` and
`/api/connection`. Each returns the full current assignment, regardless of
syncSecago. Response fields are status, optional content type, optional SHA-256
hex digest of exact archive bytes, and body. The adapter must emit Content-Length,
`Cache-Control: no-store`, and quoted ETag with that digest for successful responses.

| Situation | Status/body |
| --- | --- |
| Authorized identity with assignment | 200, `application/zip`, exact archive and SHA-256 |
| Authorized identity without assignment, including guessed name | 204, empty, no digest |
| No authenticated leaf supplied | 401, empty |
| Unknown or disabled device | 403, empty |
| Authorization or profile store unavailable | 503, empty |
| Other method / route | 405 / 404, empty |

These denial and no-assignment statuses are Rust policy, not observed OTS parity.
The production HTTPS listener permits absent client certificates for enrollment;
profile requests without a verified leaf return 401. Presented certificates are
TLS-validated before HTTP. An already materialized in-flight response can finish if assignment
or authorization changes concurrently; every subsequent request reads current state.

## Initial module verification (historical)

`tests/profiles.rs` uses real local operator subprocesses and a one-request
test-only TLS/HTTP adapter built on the existing listener configuration. It
verifies server CA/hostname and client certificates, then passes the verified
leaf into the production handler. Each request creates a new listener and
reopens both stores, proving durable data survives service reconstruction.
Synthetic committed archives contain a manifest and a single alpha/beta
preference, with no credentials or device data.

Checks cover exact bytes and digest after reconstruction, another enabled
identity guessing the profile name, replacement with a new digest, removal,
disabled and unknown identities, missing authentication, invalid methods/routes,
oversized assignment rejection, unavailable authorization storage and fail-closed
startup. The shared CLI has profile commands but no profile HTTPS serving flag.

Validation on Darwin arm64, Rust 1.94.1:

```sh
python3 tools/reference/profile_reference.py
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
git diff --check
```

All commands passed; Cargo ran 15 integration tests. Fixture archive SHA-256:
alpha `3f4bc60e3366f65cf8236573488a848dfdb0a61e9b72b000b5707a39bec3111c`;
beta `7200fa4e4f5779ca7a68871cb073219de469b374e6947d3d07d96da4431bf5b5`.

Before closing RT-14, mount the handler in the integrated RT-09 HTTPS service
and repeat the client request/restart/replace/remove cases through that actual
binary. Native ATAK/WinTAK/iTAK profile import remains unqualified. No parity row
or ticket/backlog checkbox is promoted by this module-only delivery.

## Production HTTPS integration

Base: verified RT-09 on main at `dab0689` (implementation `81a23ee`).
The production binary now accepts `--profile-store PATH` alongside
`--https-bind`, `--enrollment-ca-key` and `--device-store`. The profile store
must already exist and validate; startup fails before announcing listeners if
it is missing. Without the option, profile routes return 404. The configuration
audit digest includes the profile store path.

The dispatcher mounts both observed GET routes and sends only rustls's verified
leaf DER to the existing handler, which checks current enabled device policy
and current assignment on each request. Neither query names nor forwarded
certificate headers select an identity. It emits exact binary bodies,
Content-Length, application/zip, Cache-Control: no-store and a quoted SHA-256
ETag. Empty responses have no ETag. HTTP reason phrases now include 204, 405
and 503. The optional-client-certificate TLS configuration and scoped enrollment
handler are unchanged.

`tests/profiles.rs` now launches the compiled `rusty-tak` binary on ephemeral
loopback CoT and HTTPS ports instead of using a test HTTP adapter. It generates
a private temporary CA, server/client keys and enrollment secret locally, uses
synthetic committed archives, validates server CA/localhost and deletes the
temporary directory after stopping its child processes. Every HTTP request uses
a new connection; mutations occur while the service is running.

| Binary check | Observed result |
| --- | --- |
| Matching enabled leaf, before and after two process restarts | 200, exact alpha bytes and quoted digest |
| Different enabled leaf guessing the assigned name | 204, no archive |
| Missing leaf with forged certificate header | 401, no ETag |
| CA-valid leaf absent from device store | 403 |
| Anonymous enrollment config with profiles mounted | 200 |
| Replace alpha with beta while running | 200, exact beta and new digest |
| Restart after replacement, retrieve via alias route | 200, exact beta and digest |
| Remove assignment, then repeat after process restart | 204 |
| Profile store unavailable while running | 503; restoring it restores 200 |
| Start binary with missing configured profile store | Nonzero exit, no ready output, no database created |
| Disable assigned device while running | 403 on next request |
| Device policy store unavailable while running | 503 |

`tests/enrollment.rs` now enables the profile mount for all three existing
enrollment regressions, exercising scoped issuance, renewal, disable, relay,
restart, malformed requests and credential failures on the shared router.
Module checks retain invalid route/method and oversized assignment coverage.

Validation: Darwin arm64, rustc/Cargo 1.94.1; `cargo test --locked`,
`cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`
and `git diff --check` all passed. The suite contains 27 integration tests.
Alpha and beta SHA-256 values are unchanged from the module evidence above.

Remaining qualifications: native ATAK/WinTAK/iTAK import is untested; profiles
remain fingerprint-keyed and are not reassigned automatically on renewal.
Full archives are returned regardless of syncSecago. OTS reference observations
above are unchanged; this work makes no new interoperability claim.
