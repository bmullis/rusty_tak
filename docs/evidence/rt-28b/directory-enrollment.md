# RT-28b directory-backed certificate enrollment

The Rusty TAK binary built from `16bf041` plus the directory enrollment
change issued and renewed certificates through the ordinary HTTPS enrollment
endpoint. The client verified the server CA and hostname, generated its own
keys and supplied signed CSRs. The LDAP fixture used the pinned OpenLDAP image
from [RT-28b](README.md) and generated a private CA and credentials per run.

```sh
cargo build --locked --offline
python3 -B docs/evidence/rt-28b/scenario.py --enrollment
python3 -B docs/evidence/rt-28b/scenario.py --fresh
cargo test --locked --offline
cargo fmt --check
cargo clippy --locked --offline --all-targets -- -D warnings
```

The first two scenarios use loopback and temporary stores. The validated
run used OpenSSL 3.6.4 and Rust 1.94.1 on macOS arm64.

| Check | Observed result |
| --- | --- |
| Two eligible users enroll | Both HTTP 200. The issued certificates exchange a CoT event and the new sender can authenticate to HTTPS. |
| Renewal after process restart | HTTP 200 with a distinct certificate. It receives the current directional group mapping and reconnects for another CoT exchange. |
| Cached mode | Enrollment returns 401. An existing directory-enrolled leaf returns 403 for the profile route in cached mode. |
| Wrong password, empty password, disabled account or outsider | HTTP 401. |
| Wrong UID or malformed CSR | HTTP 403 or 400 respectively. |
| Mapped channel absent | HTTP 500 with no partial authorization. |
| Group removed, account disabled, LDAP outage or untrusted LDAP CA | Renewal returns HTTP 401. |
| Scope disabled by the operator | Renewal returns 401. Both issued leaves for that scope are disabled and the profile route returns 403. |
| Explicit channel edit on a directory-enrolled leaf | Rejected. |

The [sanitized observations](directory-enrollment-observations.json) record
the HTTP responses and delivery results. The existing directory bridge
scenario also passed live. The locked Cargo suite passed 60 tests with one
optional test ignored. Formatting, Clippy and whitespace checks passed.

This qualifies the scripted client exchange with real LDAP and the compiled
server. Native client UI qualification and equivalent group delivery on the
pinned OpenTAKServer reference remain open. The [operator guide](../../enrollment.md)
describes opt-in configuration and the 60-second directory admission lease.
