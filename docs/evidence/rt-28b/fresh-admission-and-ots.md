# RT-28b follow-up: live OTS lookup and fresh admission

Subsequent evidence: [official directory qualification and OTS configuration experiments](official-directory.md) closes the runtime-availability gap for the tested exchanges without claiming full policy parity.

This follow-up starts at integrated main `34abdf4` and retains the [original local qualification](README.md). It adds an opt-in fresh-directory check at Rust application admission and exercises unmodified OTS 1.7.0 with the same synthetic directory schema. Official TAK Server remains assigned to RT-26 and unqualified here.

## Reproduce

```sh
cargo build --locked
python3 docs/evidence/rt-28b/scenario.py --ots
python3 docs/evidence/rt-28b/scenario.py --fresh
python3 docs/evidence/rt-28b/scenario.py
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
```

Each invocation generates its own mode-0700 temporary directory, private CA, passwords and certificate keys. The OTS variant starts a private Docker network, RabbitMQ, OTS web and an HTTPS nginx frontend; neither OTS HTTP nor RabbitMQ exposes a host port. The directory and HTTPS host ports bind only to loopback. All created containers and networks are removed in `finally`; private logs and credentials stay in the temporary directory. The Rust fresh scenario enables the existing HTTPS bootstrap using an unused, immediately disabled enrollment scope, solely to test certificate-authenticated profile admission.

| Component | Immutable image |
| --- | --- |
| LDAP | `osixia/openldap@sha256:18742e9c449c9c1afe129d3f2f3ee15fb34cc43e5f940a20f3399728f41d7c28` |
| OTS 1.7.0 | `ghcr.io/brian7704/opentakserver@sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341` |
| RabbitMQ | `rabbitmq@sha256:d74949457982b2e9d353f8c983f6b490b3b19b83c75209761c338df4c886fc52` |
| HTTPS frontend | `nginx@sha256:a8b39bd9cf0f83869a2162827a0caf6137ddf759d50a171451b335cecc87d236` |

Observed ports on 2026-12-09: OTS directory `127.0.0.1:32786`, HTTPS `127.0.0.1:32787`; fresh Rust directory `127.0.0.1:32789`, CoT `127.0.0.1:53746`, HTTPS `127.0.0.1:53745`; cached Rust directory `127.0.0.1:32783`, CoT `127.0.0.1:52854`. See [OTS observations](ots-observations.json), [fresh observations](fresh-admission.json), and [cached observations](cached-admission.json) for private workspace locations and assertions.

## OTS: ordinary configuration and observed behavior

No OTS source, Flask callback, dependency, or LDAP schema was patched. OTS loads ordinary `config.yml` using its normal entrypoint. Nonsecret LDAP settings are:

```yaml
OTS_ENABLE_LDAP: true
LDAP_HOST: directory
LDAP_PORT: 636
LDAP_USE_SSL: true
LDAP_BASE_DN: dc=example,dc=test
LDAP_USER_DN: ''
LDAP_GROUP_DN: ''
LDAP_BIND_USER_DN: uid=reader,dc=example,dc=test
LDAP_ALWAYS_SEARCH_BIND: true
LDAP_USER_OBJECT_FILTER: '(&(objectClass=inetOrgPerson)(employeeType=active))'
LDAP_GROUP_OBJECT_FILTER: '(objectClass=groupOfNames)'
LDAP_GROUP_MEMBERS_ATTR: member
LDAP_USER_SEARCH_SCOPE: SUBTREE
LDAP_GROUP_SEARCH_SCOPE: SUBTREE
LDAP_FAIL_AUTH_ON_MULTIPLE_FOUND: true
OTS_LDAP_PREFERENCE_ATTRIBUTE_PREFIX: blue
```

`LDAP_BIND_USER_PASSWORD` is generated and written only to the private mode-0600 configuration. The dedicated reader can search/read entries but cannot read password attributes or write policy. Users and groups are the original synthetic `sender`, `recipient`, `disabled`, `outsider`, and `cn=blue,dc=example,dc=test`. Sender/recipient would map to Rust `blue` with send and receive permissions; outsider has no allowed group. The disabled marker is the configured `employeeType` filter, not an assertion about OpenLDAP password-policy lockouts or Active Directory account flags.

Requests use CA- and hostname-verified HTTPS, obtain a CSRF token through `GET /api/login`, then submit `POST /api/ldap_login`. A subsequent `GET /api/me` establishes whether the cookie session is authenticated. Responses and cookies are not dumped into public evidence. No authentication-token field was returned for these requests; session success is measured independently. Role names are read from the local OTS SQLite artifact without exposing password hashes or tokens.

| Case | Expected local Rust policy | Observed OTS 1.7.0 |
| --- | --- | --- |
| Active blue member | Allow authentication and group mapping | LDAP reader bind, user bind and group search succeed; HTTP 500 in role mapping; `/api/me` 401 |
| Invalid or empty password | Deny | HTTP 400; `/api/me` 401 |
| Disabled account, active filter configured | Deny | HTTP 400; `/api/me` 401 |
| Active outsider, no permitted group | Deny application access | HTTP 200 login, generic `user` role, `/api/me` 200 |
| Sender after removing its sole group, next login | Deny application access | HTTP 200 login, generic `user` role, `/api/me` 200 |
| Directory stopped, new login | Deny | HTTP 400; `/api/me` 401 |
| Existing outsider cookie while directory stopped | Rust fresh requests recheck directory | OTS `/api/me` remains 200 |

The [minimal LDAP exchange projection](ots-ldap-exchanges.txt) records verified server-side TLS establishment, successful binds and group searches. The first grouped-user divergence is `ldap_api.py:40`, `AttributeError: 'list' object has no attribute 'startswith'`: OpenLDAP's `cn` is returned as a list, and OTS's save-user callback expects a string. The exception is recorded in the observation JSON. We did not bypass this failure to manufacture a successful group-mapping result. No OTS CoT delivery claim follows from a generic browser role.

**Transport difference:** the OTS LDAP client accepted this newly generated private CA without installing it in the OTS trust store or configuring a TLS context. The pinned Flask-LDAP3-Login initialization calls `add_server` without `tls_ctx`; OTS's ordinary `LDAP_USE_SSL` setting produced encryption but did not establish peer verification. Rust rejects an untrusted LDAP certificate. The test frontend verifies HTTPS normally; this does not repair OTS-to-LDAP trust. Verified OTS directory transport remains a qualification gap, not an endorsed insecure configuration for real credentials.

The initial OTS harness had a RabbitMQ readiness probe run as root before its cookie was initialized, causing a cookie ownership failure. The probe now runs as `rabbitmq`. This fixture correction changed no OTS authentication behavior.

## Rust admission choices

The server accepts `--directory-admission cached` (also the compatibility default), or `--directory-admission fresh --directory-config /private/config.json`. Fresh requires a device store and the same nonsecret JSON configuration used by the operator bridge. Supplying a directory config with cached mode or omitting it with fresh mode is rejected. The mode and config path contribute to the audit configuration fingerprint. The service password remains in the referenced private file and is reread for each fresh check; user passwords are never retained by the server.

Fresh admission applies only to certificates already associated with a directory DN by successful operator authentication. It requires an enabled device and an unexpired existing lease, then performs verified LDAPS service bind, active-account lookup and exact mapped-group lookup. It atomically replaces directional channel memberships and **does not extend the original 60-second lease**. Group lookup failure, disabled account, invalid service credential, missing configuration or outage denies admission and revokes the lease/memberships when the observed generation is still current. Existing CoT sessions then close through the 100ms watcher. A concurrent policy update changes the generation; stale results deny the current admission instead of overwriting newer state. Missing mapped channels also fail closed.

The check runs before a CoT session enters the relay and at certificate-authenticated HTTP request authorization, including profile, package and mission handlers. Direct profile/package library entry points use it too. Network calls run outside SQLite's write transaction, with three-second connect and per-operation limits. Routing and idle watchers retain local checks and do not perform LDAP I/O per frame. Cached mode deliberately admits reconnects until lease expiry even after an undetected group change; the cached scenario verifies that behavior explicitly.

The fresh scenario observed successful real mTLS delivery and HTTPS profile admission (204 with no assigned profile), service-credential denial, a newly disabled account denied by HTTPS (403), group removal denied on a new CoT connection, and directory outage denied while the previous lease was still valid. Each failed fresh check revoked the affected existing session. A persisted-artifact assertion confirmed admission left the lease expiry unchanged. Unit/integration regression checks additionally cover missing configuration at common HTTPS authorization and direct profile/package entry points, with ordinary local devices unaffected.

## Checks and remaining gaps

`cargo test --locked` passes 52 tests (3 unit, 49 integration); [log](admission-cargo-test.txt). `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings` ([log](admission-clippy.txt)), and `git diff --check` pass, using `rustc 1.94.1 (e408947bf 2026-03-25)`. Real LDAP/OTS runs are the separate Python scenarios above, not mocked Cargo tests.

- OTS live authentication and lookup are observed, but its group-mapping exception blocks equivalent allowed-group behavior for this fixture. OTS browser roles have not been qualified as directional CoT delivery permissions here.
- Ordinary OTS LDAPS configuration accepted an untrusted CA; a supported verified directory-transport deployment still needs qualification.
- Official TAK Server live authentication/group comparison was open at this stage; the [subsequent run](official-directory.md) now records password/certificate delivery, group denial and the disabled-marker difference. Native account-disable and continuous-session policy parity remain unqualified.
- Directory-backed password enrollment/renewal remains unimplemented. Associations are per certificate, and separately enrolled local-policy certificates do not inherit directory restrictions.
- Fresh admission is not continuous directory polling. An already-open session may retain its current permissions until another admission detects a change, explicit refresh, or the original lease expires. Directory changes during an in-flight lookup have the usual snapshot race; successful lookup is not a distributed transaction with the directory.
- Fresh mode checks the synthetic active-account marker and group policy; it does not interpret AD lockout flags, detect password changes through a service bind, or qualify arbitrary directory schemas. Wall-clock rollback can extend the local lease; no production clock-hardening claim is made.

The ticket and shared backlog must remain open for the reference and enrollment gaps.
