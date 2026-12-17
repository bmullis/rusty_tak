# RT-28b local directory qualification

Latest: [OTS 1.7.0 AD-schema streaming, official policy parity, and Rusty TAK continuous-session enforcement](policy-and-ots-qualification.md) records conclusive live OTS 1.7.0 scalar-`cn` + SSL streaming and LDAPS transport results, Official TAK Server 5.7-RELEASE-14 native `ppolicy` and `updateinterval=5` continuous-session observations, and Rusty TAK's native account-disable (`pwdAccountLockedTime` / `userAccountControl` + optional `user_filter`) and opt-in continuous-session (`refresh_interval_secs`) implementation.

Earlier: [official 5.7 directory exchanges and supported OTS configuration experiments](official-directory.md). The official runtime is exercised; disabled-marker and reference-policy differences remain explicit.

Follow-up: [live OTS results and opt-in fresh admission](fresh-admission-and-ots.md), including observed OTS group-mapping failure, transport differences and passing fresh/cached Rust scenarios.

## Scope and selected behavior

This is a local operator LDAP bridge for pre-created certificate identities, not an HTTPS login or certificate-enrollment implementation. Run `directory --store PATH --config JSON --id SHA256 --dn DN --password-file PATH` after creating the device and target channels with the existing commands. The operator, not a client-supplied CoT UID or certificate CN, selects the certificate-to-directory-DN association. Once associated, a different DN is rejected. No QA device stack is changed.

The selected backend is LDAP simple bind over verified LDAPS using an explicit CA. It rejects empty passwords, binds as the user to authenticate, then as the configured reader to query eligibility and groups. The synthetic schema requires `inetOrgPerson` and `employeeType=active`; missing, disabled, unauthorized or ambiguous accounts deny access. It is **not** an AD account-control implementation. Only exact group DNs listed in the configuration grant existing channel permissions. Multiple mapped groups union their directions. A directory-managed certificate's memberships are owned by the bridge; each refresh replaces all of them.

Example nonsecret configuration (paths refer to private operator files):

```json
{
  "url": "ldaps://127.0.0.1:PORT",
  "ca": "/private/rt28b/ca.crt",
  "service_dn": "uid=reader,dc=example,dc=test",
  "service_password_file": "/private/rt28b/service.pass",
  "group_base": "dc=example,dc=test",
  "groups": {
    "cn=blue,dc=example,dc=test": {"channel": "blue", "mode": "both"}
  }
}
```

## Cached admission baseline (original qualification)

Successful authentication grants a fixed 60-second lease, measured using SQLite's host wall clock. Every explicit refresh first commits revocation and removes old memberships, before reading configuration or contacting LDAP. Invalid credentials, disabled accounts, missing permitted groups, configuration failure, untrusted TLS and directory outage cannot issue a new lease. A generation counter prevents an older concurrent refresh overwriting a newer decision. Operator device disable always wins.

Issued certificates remain cryptographically valid but need both enabled device state and an unexpired directory lease for application access. Admission and the existing 100ms session watcher check the lease; channel delivery checks it again. Expiry or a failed refresh therefore blocks traffic and closes idle connections. Group changes become effective on explicit refresh, or access expires within 60 seconds without one. There is no background refresh and no retained user password. An undetected directory outage or account change can leave the **previously issued lease** usable, including a reconnect, until its expiry; this is bounded caching, not a claim of synchronous directory validation at every new TLS connection. Clock rollback can extend leases; this local wall-clock assumption needs operational treatment before production deployment.

Existing non-directory devices keep their existing local policy. Directory association is per certificate: no automatic inheritance through enrollment/renewal is implemented. Do not enroll alternate local-policy certificates for a directory principal and claim they are directory managed. Directory password login, automatic service refresh and certificate-issuance binding remain follow-up work. The follow-up now qualifies fresh certificate admission for CoT and HTTPS requests.

## Reproduction and observed evidence

Run `cargo build --locked`, then `python3 docs/evidence/rt-28b/scenario.py`. Docker and OpenSSL are required. The script creates an isolated mode-0700 temporary directory, random passwords, a private CA, four client certificates and a digest-pinned LDAP container. Docker allocates a loopback-only LDAPS port; Rust binds a separate loopback ephemeral CoT port. The script stops/removes its own container and server and retains private temporary evidence outside git. It never changes existing containers.

LDAP image: `osixia/openldap:1.5.0` at `sha256:18742e9c449c9c1afe129d3f2f3ee15fb34cc43e5f940a20f3399728f41d7c28`. The reader is a dedicated non-admin account with an explicit read-only ACL; password attributes permit authentication but are not readable by it. Sender and recipient are active blue-group members with both directions; disabled is a blue member with `employeeType=disabled`; outsider is active with no permitted group. Passwords, seed password attributes, CA keys and service credentials are generated only in the private temporary directory. The published JSON contains only paths, ports, names and outcomes.

The first fixture failed because its plaintext readiness probe observed OpenLDAP's bootstrap listener before TLS initialization completed; the smallest symptom was `tls handshake eof` and no access grant. The fixture now requires a validated TLS handshake before proceeding. Python 3.14 also rejected fixture certificates without full key identifiers; the CA/leaf generation now includes them. The default directory ACL hid entries from the reader, so the fixture explicitly grants that account read/search access while retaining password-attribute protection. These were fixture failures, and no verification bypass was added.

## Observed result and checks

The final [observations.json](observations.json) run passed on 2026-12-09: LDAP `127.0.0.1:32776`, CoT `127.0.0.1:49850`. Expected and observed outcomes matched for valid sender/recipient authentication and byte-exact delivery, invalid/empty passwords, disabled account, unauthorized outsider, untrusted directory certificate, group-removal refresh, and outage refresh. Both removal and outage disconnected the already-connected affected client. These are scripted Python TLS observations, not ATAK map-display evidence.

Validation used `rustc 1.94.1 (e408947bf 2026-03-25)`: `cargo test --locked` passed all 33 integration tests, including two directory regression tests ([log](cargo-test.txt)); `cargo fmt --check` passed; `cargo clippy --locked --all-targets -- -D warnings` passed ([log](clippy.txt)); `git diff --check` passed. The private workspace is named in the observation artifact; no test container remained running after cleanup.

## Reference evidence and open comparisons

**Source evidence, not observed runtime behavior:** OTS 1.7.0 source pin `9133c42f40a5519c77469fa03013b0fb1e54f9bf`, [ldap_api.py](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/ots_api/ldap_api.py), SHA-256 `bb5e7e51ffb813cc4b8556d2093d4947ed82ba91dad954dd85d8770b138dbbf8`, was fetched and hash-verified. Its save-user callback replaces roles at login, maps configured group names to roles, and handles the admin group separately. The login endpoint validates the LDAP form before login. That source does not establish existing certificate-session revocation on directory outage or disabled-account behavior. Installed OTS image pin is `ghcr.io/brian7704/opentakserver@sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`.

**Updated:** live OTS LDAP login/group lookup has now been exercised in a new isolated stack; see the [observed failure and differences](fresh-admission-and-ots.md). OTS certificate/delivery parity remains open. Existing reference stacks were left unchanged. Official TAK Product Center Server 5.7-RELEASE-14 live directory comparison is now recorded in the [official follow-up](official-directory.md), with policy differences and bounded-test limits; the [inventory's immutable T2 source](../../rt-28-capability-inventory.md) is documentation evidence only. The local 60-second lease rule is a selected Rust behavior, not demonstrated parity with either reference. RT-28b must remain open until these comparison and integration gaps are resolved.
