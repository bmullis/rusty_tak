# RT-28b: official directory authentication and supported OTS configuration

The [LDAPS trust rerun](ldaps-trust-rerun.md) records application behavior with an unrelated LDAP CA in the official fixture.

This evidence-only continuation uses the [working RT-26 official runtime recipe](../rt-26/official-5.7-continuation/README.md), without rebuilding or editing its source, original runtime, images or certificates. Rust's verified LDAPS and [fresh admission implementation](fresh-admission-and-ots.md) are unchanged. No enrollment functionality was added.

Final uninterrupted run: 2026-12-10 UTC (December 9 in Phoenix), host directory port `127.0.0.1:32769`. Evidence: [observations and received events](official-observations.json), [redacted CoreConfig](official-CoreConfig.xml), [LDAP bind/search exchanges](official-ldap-exchanges.txt), [official authentication log excerpt](official-messaging-excerpt.txt), and [94-update schema initialization](official-schema.txt). Fourteen initial connection-refused probes preceded readiness; they are startup observations only. All ten post-startup cases completed.

## Isolation and reproduction

```sh
python3 docs/evidence/rt-28b/scenario.py --official
python3 docs/evidence/rt-28b/scenario.py --ots --ots-cn-only
python3 docs/evidence/rt-28b/scenario.py --ots --ots-no-groups
```

The official fixture uses independent APFS copy-on-write files for the validated WAR/schema manager and nonsecret startup files. It asserts their SHA-256 values before launch. The source artifacts under `/tmp/rt26-official-runtime/a` remain read-only. A new mode-0700 temporary directory holds fresh CA/server/client keys, database password, trust-store password and directory credentials. Neither the existing RT-26 identities nor any QA identity is reused.

The directory container owns a separate network namespace. Its PostgreSQL, config, messaging and Python client containers join **only that namespace**; no official TAK or database port is published on the host. Password-authenticated TLS uses `127.0.0.1:28089`; certificate/group-lookup TLS uses `127.0.0.1:28090`; directory uses `localhost:636`; database uses `127.0.0.1:5432`. The directory's allocated host port and private workspace are in the observation JSON. A configured HTTPS port `28443` is unused because the API profile is not started. These resources are independent of RT-28a and the original RT-26 deployment.

All images are reused locally: official Java base `eclipse-temurin@sha256:8fa8154a51eb54bcc7d2579576ed1003beeb81e1efd6b9b2e2bee92d3e42ece3`, PostGIS `postgis/postgis@sha256:a2fc46b52819d25add4ed93d3da83e106e17ea3ace6883cce3791631c9820bb2`, and the [previously pinned OpenLDAP image](README.md). The client is Python-only from retained image ID `sha256:aba912311cb843648d30f0817e36120f4627fb2ea38ad91e83a190344b75bf16`; no FTS server runs.

Official source: `5187abd46d827d37cfc5708805eced197a837e49`, 5.7-RELEASE-14. WAR SHA-256: `7c1ecac74e88a98ef73d34ca4b2d5e773dea06c741e71c39e305df2581ea2401`; schema-manager SHA-256: `b08ea6ce9a3437fceb1bf381b067ef353351664bd8ed72482ad1e83933dae30e`. This is the validated, adapted source build described by RT-26, not a claim of byte-identical packaged-release qualification.

## Supported official configuration

The fixture uses ordinary `CoreConfig.xml` LDAP options: `style="DS"`, `nestedGroupLookup="true"`, `groupBaseRDN="dc=example,dc=test"`, `userstring="uid={username},dc=example,dc=test"`, `groupprefix="cn=blue"`, and case-insensitive `groupNameExtractorRegex="(?i)cn=(.*?)(?:,|$)"`. A dedicated service reader supports certificate-based group lookup. The password port has `auth="ldap"`; the certificate port uses normal X.509 authentication with LDAP group lookup. No file users grant channel permissions and anonymous-group fallback is disabled.

LDAPS uses a separate configured JKS trust store containing the new synthetic CA. The LDAP URL is `ldaps://localhost:636`, matching the server certificate's SAN. The Python TAK clients verify both CA and hostname and present their new client certificates. Observed client transport is recorded per case; no verification bypass is present in these probes or in Rust. A negative untrusted-LDAP-CA test against the official Java client was not run, so the trust-store configuration alone is not claimed as a complete negative TLS qualification.

DS password-mode group searches run under the authenticated user's bind, so this fixture explicitly allows authenticated directory users to read directory entries; the password-attribute ACL still permits authentication without exposing password values. The service account has no directory write privilege. This differs from the original Rust fixture's reader-only lookup ACL and is recorded rather than silently treating the setups as identical.

Sender and recipient belong to `cn=blue,dc=example,dc=test`, granting the extracted `blue` group both directions. Outsider has no group. The synthetic `disabled` identity remains in blue and has `employeeType=disabled`; this is an application eligibility marker, **not a directory-enforced password lock**. Rust and the OTS active-user search filter explicitly interpret that marker; ordinary official DS configuration in this test does not.

## Observed official exchanges

Each probe opens a new receiver and sender, waits two seconds, sends a fresh uniquely identified CoT event, and observes the receiver for up to eight seconds. Password-port probes first send the ordinary `<auth><cot username="..." password="..." uid="..."/></auth>` message over verified TLS. Password values and raw authentication messages are not published. The observation artifact retains synthetic event XML and matching received events; startup connection refusals are counted separately from policy outcomes.

| Case | Observation |
| --- | --- |
| Active member, certificate lookup | CoT delivered |
| Active member, LDAP password authentication | CoT delivered |
| Invalid password | No delivery; official log reports LDAP error 49 and removes the subscription |
| Outsider, password authentication | No delivery in the observation window |
| Outsider, certificate lookup | No delivery in the observation window |
| `employeeType=disabled`, password authentication | CoT delivered |
| `employeeType=disabled`, certificate lookup | CoT delivered |
| Sender removed from blue, new certificate session | No delivery |
| Sender restored to blue, new certificate session | CoT delivered again |
| Directory process paused, new certificate sessions | No delivery in the observation window |

Group removal is bracketed by successful delivery controls. The directory-unresponsive case pauses `slapd` while keeping the namespace alive, then resumes it; it tests a nonresponsive directory rather than a connection-refused outage. Absence of delivery within the window does not establish a prompt authentication rejection or an eventual timeout bound. Group removal tests new sessions, not uninterrupted existing-session refresh. `updateinterval="5"` is configured, but this run does not establish all periodic-update semantics.

The official server therefore supports this synthetic OpenLDAP group lookup and allowed/outsider delivery scenario, whereas the pinned OTS callback fails on the same directory's list-valued group name. The disabled-marker deliveries are a concrete policy difference from Rust's explicit eligibility check, not proof that the official server ignores every directory's native account-disable mechanism.

## OTS: supported configuration experiments

[Requesting only `cn`](ots-cn-only.json) via `LDAP_GET_GROUP_ATTRIBUTES: [cn]` preserves the grouped-user HTTP 500 and `AttributeError: 'list' object has no attribute 'startswith'`. Limiting returned attributes does not convert OpenLDAP's multivalued `cn` into a scalar.

[Disabling group searches](ots-no-groups.json) via `LDAP_SEARCH_FOR_GROUPS: false` permits the active member to log in (`/api/me` 200), but assigns only the generic `user` role, just as for outsiders. This is a bypass of group lookup, not a repair or qualification of group mapping. The first six login cases completed; shared Docker shutdown interrupted the subsequent outage case, which is explicitly unobserved in this variant. The earlier full OTS run already records outage behavior with group searches enabled.

No OTS code, callback or LDAP schema was patched. No supported scalar-normalization setting was established by these experiments. A compatible supported mapping behavior (for example an upstream fix or a separately qualified directory schema) remains necessary for grouped-user parity. Disabling group lookup cannot satisfy that requirement. The previously observed OTS directory-peer-verification gap also remains open.

## Fixture failures, checks and remaining prerequisites

The first schema attempt mistook PostgreSQL's temporary Unix bootstrap socket for TCP readiness; the final fixture checks `127.0.0.1`. An omitted federation-server TLS element caused a messaging startup null-pointer failure even with federation disabled; retaining a valid synthetic TLS element fixed it. Early connection refusals during those startup attempts are not counted as authorization denial. The shared engine was later stopped externally; this worker waited for the coordinator to restore it and removed only its own surviving stopped resources. No shared-engine restart was performed by this worker.

Python syntax, evidence JSON/XML parsing, artifact hashes, observation checks, secret scanning and `git diff --check` are the relevant checks for this evidence-only change. No Rust files or dependency locks changed, so Cargo was not rerun; the prior locked Rust checks remain linked from the fresh-admission evidence.

Final cleanup found no remaining `rt28b-*` containers or networks. Private credentials/logs and independent artifact clones remain in the recorded temporary directory; public evidence contains neither private keys nor credential values. The final corrected helper was exercised end-to-end after the earlier manually corrected startup run.

Concrete remaining scope:

- No external runtime prerequisite now blocks the demonstrated official LDAP/password/group exchanges; the local cached images and validated artifacts are sufficient. The reproducibility helper is macOS-specific because it uses `cp -c` for independent copy-on-write files under limited disk space.
- A directory-native disabled/locked-account configuration and its certificate-session eligibility policy must be selected and qualified before claiming equivalent disabled-account enforcement. The synthetic marker is insufficient for this official DS setup.
- Official negative LDAP trust/hostname tests, bounded outage rejection and continuous existing-session group refresh remain unqualified.
- OTS needs working supported group-value handling and verified directory transport; the tested configuration changes do not supply them.
- Directory-backed enrollment and renewal remain outside this pass. No new enrollment API or automatic certificate association was implemented.

The coordinator retains ownership of ticket/backlog closure and cross-server parity decisions.
