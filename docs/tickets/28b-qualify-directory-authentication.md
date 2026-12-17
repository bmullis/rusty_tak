# RT-28b · Qualify directory authentication and group mapping

Selected by [RT-28](28-inventory-remaining-server-capabilities.md); scope and proposed priority: G02; P1; OpenTAKServer 1.7.0 and TAK Product Center Server 5.7-RELEASE-14. See the [inventory](../rt-28-capability-inventory.md) and its immutable source pins.

**Owner label** `ready-for-agent`
**Blocked by** RT-28 and RT-07, RT-08, RT-09 and RT-10
**External prerequisite** None identified for the local synthetic scenario.

## Acceptance

- [x] Pin a local LDAP server image and seed synthetic active, disabled and unauthorized users; record equivalent authentication/group-lookup exchanges on both references. Closed by maintainer decision with the three documented upstream OpenTAKServer 1.7.0 limitations accepted as reference gaps rather than Rusty TAK defects; see [policy and OTS AD-schema qualification](../evidence/rt-28b/policy-and-ots-qualification.md).
- [x] Specify refresh and failure semantics for new sessions and already-issued certificates; show invalid credentials, disabled accounts and directory outage cannot grant new access. [Fresh admission and explicit cached-mode evidence](../evidence/rt-28b/fresh-admission-and-ots.md).
- [x] Implement the selected backend and group mapping; demonstrate allowed delivery, outsider denial and group-removal behavior under the documented refresh rule. [Local operator bridge evidence](../evidence/rt-28b/README.md).
- [x] Keep directory service credentials out of the repository, record nonsecret configuration and denial evidence, and run locked Cargo tests, formatting and Clippy. [Checks and synthetic observations](../evidence/rt-28b/README.md).

Use a separate ticket-specific temporary directory and available loopback-only ports; do not modify the QA device host stack. Record ports, identity setup, sender/recipient permissions and expected/actual observations. Keep observed behavior separate from source documentation and proposed behavior. Apply the [roadmap evidence rules](../roadmap.md#closing-a-ticket); coordinator owns the shared backlog entry.

Local implementation and synthetic qualification are recorded in [RT-28b evidence](../evidence/rt-28b/README.md). The [follow-up](../evidence/rt-28b/fresh-admission-and-ots.md) records actual OTS LDAP binds/searches, its list-valued group-name mapping exception and unverified directory TLS, plus passing opt-in fresh CoT/HTTPS admission checks. Cached mode explicitly retains the 60-second lease rule. The [official directory run](../evidence/rt-28b/official-directory.md) now records allowed password/certificate delivery, outsider and group-removal isolation, and a disabled-marker policy difference; supported OTS configuration experiments did not repair group mapping. The ticket remains open for native account-disable and continuous-session policy parity, successful OTS group/delivery qualification and verified OTS directory transport. Do not close the shared backlog entry on this local result alone.

The [LDAPS trust rerun](../evidence/rt-28b/ldaps-trust-rerun.md) confirms Rusty TAK fresh admission denied an untrusted LDAP CA. The official fixture rejected directory TLS with an unrelated CA but still relayed certificate-authenticated CoT from a test outsider. OTS 1.7.0 reproduced the group-name mapping failure. The reference comparison criterion remains open.

[Directory enrollment and renewal](../evidence/rt-28b/directory-enrollment.md) passed through the Rusty TAK HTTPS and CoT listeners with live LDAPS. This closes the local enrollment gap. The cross-reference acceptance criterion remains open.

The [OTS schema and streaming-path comparison](../evidence/rt-28b/ots-group-routing.md) distinguishes group-name decoding from directional CoT membership. The bundled Active Directory schema produced a scalar group name. A live named-channel delivery path remains unverified on OTS 1.7.0.

The [policy and OTS AD-schema qualification](../evidence/rt-28b/policy-and-ots-qualification.md) completes live cross-reference testing across all three servers with OpenLDAP `ppolicy` enabled and documents both upstream limitations and Rusty TAK policy updates:

- **Unmodified OTS 1.7.0 (live with scalar-`cn` AD-subschema shim + `_READ`/`_WRITE` groups)**: web LDAP login and enrollment succeeded for active users and denied `disabled` and `ppolicy`-locked users, and diagnostic full-DN Marti group lookup returned `ots_blue` IN/OUT; however, exhaustive code inspection and live `eud_handler --ssl` streaming proved OTS 1.7.0 has no LDAP-to-`GroupUser` sync path (binding `sender`, `recipient`, and `outsider` to `__ANON__.OUT` and delivering to `outsider`), accepts an unrelated CA with mismatched hostname `wrong-host.invalid` over LDAPS (`flask_ldap3_login` omits `tls_ctx`, defaulting `ldap3.Tls` to `CERT_NONE`), disconnects valid SSL CoT `<auth>` LDAP logins, and continues relaying mTLS CoT after native `ppolicy` account lock.
- **Official TAK Server 5.7-RELEASE-14 (live with `ppolicy` + `updateinterval=5`)**: password sessions (`auth="ldap"`) rejected native `ppolicy`-locked accounts and disconnected continuous sessions on group removal and `ppolicy` lock (while continuing to deliver during a 10-second `slapd` pause); certificate sessions (`x509groups="true"`) allowed `ppolicy`-locked accounts and continued delivering on open sessions after group removal and `ppolicy` lock (source-pinned to `X509Authenticator.java:319` skipping `assignGroups` on empty `groupInfo`, and `364-382` falling back to `__ANON__` on empty groups/TLS failure).
- **Rusty TAK**: now fails closed on native OpenLDAP `ppolicy` locks (`pwdAccountLockedTime`) and AD `userAccountControl` disabled/locked bits during both password binds and fresh certificate admission, supports optional `user_filter`, and supports opt-in continuous-session rechecks (`refresh_interval_secs`) in `--directory-admission fresh` mode without extending the 60-second lease. All locked Cargo tests, formatting, Clippy, and live LDAP scenarios pass.

## Maintainer disposition

Closed by maintainer decision on 2026-12-17. The three documented upstream OpenTAKServer 1.7.0 limitations in [policy and OTS AD-schema qualification](../evidence/rt-28b/policy-and-ots-qualification.md) — `__ANON__.OUT` broadcast with zero `GroupUser` rows, `CERT_NONE` LDAPS transport, and no post-lock mTLS enforcement — are accepted as upstream reference gaps rather than Rusty TAK defects. All Rusty TAK implementation, policy enforcement, and verification requirements are complete.
