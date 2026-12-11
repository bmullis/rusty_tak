# RT-28b LDAPS trust rerun

Tested December 10, 2026 at Rusty TAK `16bf041` using the existing isolated
[OpenLDAP and OpenTAKServer fixture](fresh-admission-and-ots.md#reproduce) and
the [adapted official TAK Server 5.7-RELEASE-14 fixture](official-directory.md#isolation-and-reproduction).
All identities and credentials were generated for this run. No QA host service
or QA device participated.

```sh
cargo build --locked --offline
python3 -B docs/evidence/rt-28b/scenario.py --fresh
python3 -B docs/evidence/rt-28b/scenario.py --ots
python3 -B docs/evidence/rt-28b/scenario.py --official-trust-check
```

The host used OpenSSL 3.6.4 and Rust 1.94.1. The Rust scenario published the
directory on `127.0.0.1:32768` and used dynamically assigned loopback CoT and
HTTPS listeners. The OTS run used `127.0.0.1:32770` for the directory and
`127.0.0.1:32771` for HTTPS. The official server's CoT ports remained internal
to its disposable Docker network namespace.

## Rusty TAK and OpenTAKServer

Rusty TAK denied the untrusted LDAP certificate and restored authenticated
delivery when the trusted CA was supplied. The fresh-admission scenario also
passed its disabled-account, invalid-password, outsider, removed-group and
directory-outage cases. A fresh failed admission revoked the applicable
existing session, and successful admission left the lease expiry intact.

OTS 1.7.0 again reached the LDAP group lookup over LDAPS with no trust store
configured for the generated directory CA. The grouped user's login returned
HTTP 500 because the role-mapping callback received a list-valued group name.
An active outsider received the generic browser role. This did not establish
directional CoT group delivery on OTS.

## Official server

The trust check keeps the client-facing TLS trust and LDAP server unchanged.
It starts the server with an LDAPS JKS containing a single unrelated CA,
verified by exporting that entry and comparing it to both generated
certificates. It probes LDAP-backed certificate and password sessions, plus
an outsider with no directory group. It then restores the correct LDAPS
trust-store setting, restarts the config and messaging processes and checks
delivery again. Probes that receive connection refused during startup are
excluded from the application-policy observations.

With the unrelated CA configured, the Java messaging file log reported
`SSLHandshakeException` and `PKIX path building failed`. The LDAP service
recorded six failed TLS negotiations from the official server's namespace
during the three post-startup probes. The client-facing CoT connections in
those probes all negotiated TLS 1.3.

| Official server case | Unrelated LDAP CA | Correct CA restored |
| --- | --- | --- |
| Directory member with certificate authentication | Marker delivered | Marker delivered |
| Directory member with password authentication | Marker absent in the eight-second window | Marker delivered |
| Directory outsider with certificate authentication | Marker delivered | Marker absent in the eight-second window |

The first attempt stopped on the unexpected certificate delivery. A fresh
fixture reproduced that result and exercised the password and outsider
controls. The certificate-authenticated delivery therefore continued even
though the upstream directory TLS connection was rejected in this test.
Rusty TAK's fresh policy denied application admission when it could not
verify the directory peer.


Docker stopped during the corrected-trust restart. Recovery restarted the
same isolated LDAP, database, config and messaging containers with the
correct JKS, then ran all three controls using the same synthetic fixture.
The [sanitized observations](ldaps-trust-observations.json) retain only the
established-session outcomes. The disposable containers and temporary
credential files were removed. Python syntax and repository whitespace
checks passed. This rerun changed the qualification harness and evidence.

RT-28b remains open for equivalent OTS group delivery, the remaining
official directory policy checks and directory-backed enrollment.
