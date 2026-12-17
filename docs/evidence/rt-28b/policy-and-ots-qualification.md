# RT-28b: OTS 1.7.0 AD-schema streaming, official policy parity, and Rusty TAK continuous-session enforcement

Tested 2026-12-17 against Rusty TAK branch `bmullis/rt-28b-directory-groups`, unmodified OpenTAKServer 1.7.0 (`ghcr.io/brian7704/opentakserver@sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`), adapted Official TAK Server 5.7-RELEASE-14 (`5187abd46d827d37cfc5708805eced197a837e49`), and the pinned OpenLDAP image (`osixia/openldap@sha256:18742e9c449c9c1afe129d3f2f3ee15fb34cc43e5f940a20f3399728f41d7c28`) with its bundled `ppolicy` overlay enabled. All runs used disposable mode-0700 temporary workspaces, fresh synthetic credentials/CAs, and loopback-only or container-private ports. Neither the QA reference stack nor any Android device was modified or contacted.

Artifacts: [OTS AD-schema & streaming observations](ots-ad-observations.json) · [Official 5.7 policy observations](official-policy-observations.json) · [Rusty TAK policy observations](rust-policy-observations.json).

## Reproduction

```sh
cargo build --locked
python3 -B docs/evidence/rt-28b/scenario.py --ots-ad
RT28B_OFFICIAL_SRC=/tmp/rt28b-official-build-.../src python3 -B docs/evidence/rt-28b/scenario.py --official-policy
python3 -B docs/evidence/rt-28b/scenario.py --rust-policy
python3 -B docs/evidence/rt-28b/scenario.py --fresh
python3 -B docs/evidence/rt-28b/scenario.py --enrollment
python3 -B docs/evidence/rt-28b/scenario.py
cargo fmt --all --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

Nonsecret topology and identity setup:

- **Synthetic directory (`dc=example,dc=test`)**: pinned `osixia/openldap:1.5.0` with `ppolicy` overlay (`cn=default,ou=policies,dc=example,dc=test`, `pwdLockout: TRUE`). Identities: `sender` and `recipient` (active members of `cn=blue` and, in the OTS AD-schema run, `cn=ots_blue_WRITE`, `cn=ots_blue_READ`, `cn=ots_blue`), `outsider` (active, no groups), `disabled` (`employeeType=disabled`, group member), `locked` (`employeeType=active`, natively locked with `pwdAccountLockedTime: 000001010000Z`, group member), and `adminuser` (`cn=ots_admin` in the OTS run). Dedicated `uid=reader,dc=example,dc=test` service bind account (read-only ACL; `userPassword` never readable).
- **OTS 1.7.0 AD-schema & streaming fixture (`ots_ad_live.py`)**: private Docker network; unmodified OTS `web`, `cot_parser`, and `eud_handler --ssl` plus `rabbitmq` and `nginx` (HTTPS `127.0.0.1:32780`, SSL streaming `127.0.0.1:32781`, OpenLDAP `127.0.0.1:32779`). A transparent LDAPS proxy (`directory-ad:636`) forwards every bind and search verbatim to the pinned OpenLDAP container over verified LDAPS and rewrites **only** the `2.5.4.3` (`cn`) `attributeTypes` line in `cn=subschema` to add `SINGLE-VALUE` (matching Active Directory's `cn` schema). The proxy presents an unrelated synthetic CA and mismatched hostname (`CN=wrong-host.invalid`, `SAN=DNS:wrong-host.invalid`) to test OTS LDAPS peer verification live.
- **Official TAK Server 5.7-RELEASE-14 policy fixture (`official_policy_live.py`)**: rebuilt from commit `5187abd46d827d37cfc5708805eced197a837e49` using the retained `rt26-official-continuation-cache:5.7` Gradle cache (`DISABLE_ESLINT_PLUGIN=true ./gradlew --no-daemon -x test bootWar bootJar shadowJar`); rebuilt artifact SHA-256s are recorded in [official-policy-observations.json](official-policy-observations.json). PostgreSQL, config, messaging, and probe containers share only the OpenLDAP container namespace (internal ports `28089` password TLS `auth="ldap"`, `28090` certificate TLS `x509groups="true"`, `636` verified LDAPS with `trust.jks`, `updateinterval="5"`, `x509addAnonymous="false"`).
- **Rusty TAK policy fixture (`rust_policy_live.py`)**: loopback OpenLDAP (`127.0.0.1:32774`), CoT mTLS (`127.0.0.1:50248`), HTTPS (`127.0.0.1:50247`), `--directory-admission fresh`, `"user_filter": "(objectClass=inetOrgPerson)"`, and `"refresh_interval_secs": 2`.

---

## Source-pinned inspection (not runtime evidence)

### OpenTAKServer 1.7.0 (`9133c42f40a5519c77469fa03013b0fb1e54f9bf`)

Exhaustive search across the installed `opentakserver` 1.7.0 package and `flask_ldap3_login` 1.0.2 / `ldap3` 2.9.1 establishes four architectural constraints in the pinned release:

1. **No LDAP-to-`GroupUser` synchronization exists**: across the entire package, `GroupUser()` rows are constructed only in `opentakserver/blueprints/ots_api/group_api.py:253` (`PUT /api/groups`) and `opentakserver/blueprints/ots_api/user_api.py:317` (`PUT /api/users/groups`). Both routes immediately return HTTP 400 when `OTS_ENABLE_LDAP` is true (`group_api.py:230`, `user_api.py:292`). `ldap_api.py:14-50` (`save_user`) writes only Flask-Security `role`/`roles_users` rows and explicitly excludes groups ending in `_read` or `_write`.
2. **All streaming and active-channel paths read only local `GroupUser` rows**: `eud_handler/client_controller.py:385` (queue binding on connect) and `client_controller.py:691` (CoT publish) query `GroupUser` with no `OTS_ENABLE_LDAP` branch; when empty, both fall back to `__ANON__.OUT`. `marti_api/group_marti_api.py:173` (`PUT /Marti/api/groups/active`) likewise queries `GroupUser` and returns HTTP 400 when empty.
3. **Marti group listing passes bare certificate CN as a DN**: `group_marti_api.py:64` calls `ldap_manager.get_user_groups(username)` using `cert.get_subject().commonName`, whereas `flask_ldap3_login/__init__.py:548` formats `(&{group_filter}({members_attr}={user_dn}))` expecting a full DN when `members_attr=member` on `groupOfNames`.
4. **SSL CoT authentication gaps**: in `client_controller.py:175-211`, the `<auth>` LDAP branch assigns `self.user = save_user(...)` but leaves the local variable `user = None`, causing line 208 (`if not user: self.close_connection()`) to disconnect immediately. For mTLS certificates (`self.common_name`), `client_controller.py:206` queries only the local SQLite `user` table and never contacts LDAP.
5. **Unverified LDAPS cannot be overridden via `config.yml`**: `app.py:110-112` and `eud_handler/eud_handler.py:102-104` only call `ldap_manager.init_app(app)`. `flask_ldap3_login/__init__.py:118-123` calls `add_server(..., use_ssl=app.config["LDAP_USE_SSL"], app=app)` without `tls_ctx` and defines no TLS/CA configuration key; `ldap3.Server` defaults `tls=None` to `ldap3.Tls(validate=ssl.VerifyMode.CERT_NONE)`.

### Official TAK Server 5.7-RELEASE-14 (`5187abd46d827d37cfc5708805eced197a837e49`)

Inspection of `com.bbn.marti.groups` and `com.bbn.marti.nio.codec.impls` explains all observed differences between password and certificate LDAP modes:

1. **Password port (`LdapAuthCodec` + `AbstractAuthenticator`)**: `AbstractAuthenticator.java:65` schedules periodic re-authentication every `updateinterval` seconds via `Resources.authThreadPool.scheduleWithFixedDelay`. `LdapAuthenticator.java:997` re-binds as the user with the in-memory password; `AbstractAuthCodec.java:343-348,391-396` calls `forceClose()` and `cleanup()` on empty groups or authentication failure. `LdapAuthenticator.java:357-360` only sets `com.sun.jndi.ldap.connect.timeout` when `enableConnectionPool` is enabled and sets no JNDI read timeout.
2. **Certificate port (`X509AuthCodec` + `X509Authenticator`)**: `X509AuthCodec.java:201-258` re-runs `doTlsAuth()` lazily on incoming/outgoing frames once `updateinterval` has elapsed. `LdapAuthenticator.java:615-642` (`getGroupInfoBySearch`) catches LDAP/TLS exceptions and returns an empty map; in DS mode it queries only `(&(member=<dn>)(objectClass=groupOfNames))` without reading the user entry or `pwdAccountLockedTime`. `X509Authenticator.java:319` guards `assignGroups` with `if (!groupInfo.isEmpty())` (skipping removal on an existing session when all groups disappear), and lines `364-382` fall back to `doAnonAssignment(user)` (`__ANON__`) whenever `useGroupCache` is false and `groupManager.getGroups(user).isEmpty()` — even when `x509addAnonymous="false"` (which only controls adding `__ANON__` alongside non-empty LDAP groups at line `351`). That explains the earlier [LDAPS trust rerun](ldaps-trust-rerun.md) where unrelated LDAP CA failure placed both `recipient` and `outsider` into `__ANON__`.

---

## Live observed behavior

### 1. OpenTAKServer 1.7.0 with AD-like scalar `cn`, `_READ`/`_WRITE` groups, and live SSL streaming

| Check | Expected for isolated named-group delivery | Observed on unmodified OTS 1.7.0 |
| --- | --- | --- |
| Direct OpenLDAP `ppolicy` bind control | Active `sender` rc 0; locked `locked` rc != 0 | `sender` rc 0; `locked` rc 49 |
| LDAPS peer & hostname verification (`directory-ad` serving unrelated CA + `CN=wrong-host.invalid`) | Reject untrusted CA / mismatched hostname | **Accepted**: 22 LDAPS subschema-rewritten exchanges completed without error (`ldaps_untrusted_wrong_host_accepted=true`) |
| `POST /api/ldap_login`: active `sender`, `recipient`, `outsider`, `adminuser` | Allow login; map groups | HTTP 200 and `/api/me` 200 for all four (scalar `cn` eliminated the OpenLDAP `AttributeError`); `sender`/`recipient` received roles `["ots_blue", "user"]`, `outsider` `["user"]`, `adminuser` `["administrator"]`; `ots.db` `groups=0`, `groups_users=0` |
| `POST /api/ldap_login`: `disabled`, `locked` (`ppolicy`), wrong password | Deny | HTTP 400 and `/api/me` 401 for all three |
| `POST /Marti/api/tls/signClient/v2` enrollment | Issue for active, deny disabled/locked | HTTP 200 + cert issued for `sender`, `recipient`, `outsider`; HTTP 401 for `disabled` and `locked` |
| `GET /Marti/api/groups/all` with enrolled cert `CN=sender` | Return `ots_blue` IN/OUT | HTTP 200, **`data: []` (0 groups)** (`get_user_groups("sender")` did not match full-DN `member`) |
| `GET /Marti/api/groups/all` with diagnostic cert `CN=uid=sender,dc=example,dc=test` | Return `ots_blue` IN/OUT | HTTP 200, returned `ots_blue` `IN` and `OUT` (`type: LDAP`); `ots.db` remained `groups=0`, `groups_users=0` |
| `PUT /Marti/api/groups/active` and admin `POST/PUT /api/groups`, `PUT /api/users/groups` | Manage or synchronize directional channels | All four returned **HTTP 400**: `PUT /Marti/api/groups/active` returned an empty response body (`""` in [ots-ad-observations.json](ots-ad-observations.json)) while the OTS server log recorded `WARNING - User sender doesn't belong to any groups, defaulting to __ANON__`; the three admin group routes returned HTTP 400 with `LDAP is enabled, please use your LDAP server...` |
| Live `eud_handler --ssl` mTLS CoT: `sender` sends `rt28b-ots-ad-001` | Deliver to `recipient`, deny `outsider` | RabbitMQ bound `ots-sender-uid`, `ots-recipient-uid`, and `ots-outsider-uid` **only** to `groups __ANON__.OUT`; **`recipient_delivered=true` and `outsider_delivered=true`** |
| Live `eud_handler --ssl` CoT `<auth>` with valid LDAP password (unregistered cert CN) | Authenticate and route | **Closed immediately** (`closed_immediately=true`) |
| Native `ppolicy` lock applied to `sender` after enrollment | Deny new login and new mTLS CoT | `POST /api/ldap_login` returned HTTP 400, **but a brand-new mTLS CoT session for `sender` still connected and delivered `rt28b-ots-ad-locked-002` to `recipient` (`recipient_delivered_despite_ldap_lock=true`)** |

### 2. Official TAK Server 5.7-RELEASE-14 vs. Rusty TAK (native `ppolicy` & continuous sessions)

| Scenario | Official 5.7 Password (`28089`, `updateinterval=5`) | Official 5.7 Certificate (`28090`, `updateinterval=5`) | Rusty TAK (`--directory-admission fresh`, `user_filter`, `refresh_interval_secs=2`) |
| --- | --- | --- | --- |
| Native `ppolicy`-locked user (`employeeType=active`, `pwdAccountLockedTime=000001010000Z`) — new session | Denied (`delivered=false`, `sender_closed=true`) | **Allowed** (`delivered=true`, `sender_closed=false`) | **Denied** (CLI auth denied; fresh mTLS & HTTPS denied) |
| Continuous session: control delivery before change | `before_delivered=true` | `before_delivered=true` | Delivered; periodic refresh kept valid session alive without extending the 60s lease |
| Continuous session: LDAP group removal while connected | **Revoked & closed** (`sender_closed_before_send=true`, `after1=false`, `after2=false`) | **Still delivered** (`sender_closed=false`, `after1=true`, `after2=true`) | **Revoked & closed** (idle `recipient` received EOF automatically without new connect or CLI refresh) |
| Continuous session: native `ppolicy` lock applied while connected (`employeeType` stays `active`) | **Revoked & closed** (`sender_closed_before_send=true`, `after1=false`, `after2=false`) | **Still delivered** (`sender_closed=false`, `after1=true`, `after2=true`) | **Revoked & closed** (idle `sender` received EOF automatically; fresh HTTPS returned 403) |
| Continuous session: directory paused (`pkill -STOP slapd`) / stopped (`docker stop`) | **Still delivered** within 10s pause window (`sender_closed=false`, `after1=true`, `after2=true`) | Not re-run here (unrelated CA failed open to `__ANON__` in [LDAPS trust rerun](ldaps-trust-rerun.md)) | **Revoked & closed** (bounded 3s LDAPS timeout; both open sessions received EOF automatically) |

---

## Rusty TAK changes and verification

Informed by the reference comparison above, two focused, fail-closed capabilities were added to Rusty TAK without breaking existing configurations or cached-mode compatibility:

- **Native directory account-disable enforcement** (`src/directory.rs`):
  - `lookup` now requests `pwdAccountLockedTime` and `userAccountControl` (instead of `"1.1"`) and fails closed on both text and binary attributes (normalizing RFC 4512 attribute options before `;`) whenever `pwdAccountLockedTime` is present (including whitespace-only or binary values) or `userAccountControl` is empty, unparseable, or has `ACCOUNTDISABLE` (`0x0002`) / `LOCKOUT` (`0x0010`) set. This enforces native locks on **both** password binds and service-account fresh certificate admissions.
  - Added optional `"user_filter"` in directory `config.json` (defaults to `"(&(objectClass=inetOrgPerson)(employeeType=active))"` when omitted; trimmed and validated eagerly via `ldap3::parse_filter` before connecting).
- **Opt-in continuous-session refresh** (`src/directory.rs`, `src/device.rs`):
  - Added optional `"refresh_interval_secs"` (`1..=60`, bounded to the 60-second lease; fail-closed on `0`, `> 60`, or non-integer before connecting) in directory `config.json`.
  - When `--directory-admission fresh` is active and `refresh_interval_secs` is configured, `Store::watch` uses `checked_add` deadlines and bounded retries on concurrent generation mismatches to periodically call `Store::admit` for directory-leased CoT sessions (idle or active) without extending the 60-second password-authenticated lease. Local non-directory devices are unaffected. On group removal, native account lock/disable, bad config, or directory outage, `admit` revokes the lease/memberships and the watcher shuts down the socket.

Checks run on this branch:

- `cargo fmt --all --check`: passed.
- `cargo test --locked`: passed (all unit and integration tests, including new unit tests in `src/directory.rs` for `pwdAccountLockedTime`/`userAccountControl`/`user_filter`/`refresh_interval_secs` and integration test `periodic_refresh_watcher_revokes_directory_session_and_leaves_local_session_open` in `tests/directory.rs`).
- `cargo clippy --locked --all-targets -- -D warnings`: passed with zero warnings.
- Live Rusty TAK regression scenarios against pinned OpenLDAP (`--rust-policy`, `--fresh`, `--enrollment`, and default cached): all passed.
- `git diff --check`: passed. All disposable containers, networks, and temporary credential directories created during these runs were removed.

## Concrete upstream limitations established

This qualification conclusively closes all local harness and policy unknowns for RT-28b and isolates three hard upstream limitations in pinned OpenTAKServer 1.7.0 (plus the Official 5.7-RELEASE-14 X.509 fail-open and DS-certificate-lock differences):

1. **OTS 1.7.0 cannot achieve LDAP-isolated named-channel CoT delivery** even with an AD-compatible scalar `cn` schema and `_READ`/`_WRITE` groups, because no OTS 1.7.0 code path synchronizes LDAP memberships into `GroupUser`, admin membership routes reject requests in LDAP mode, and `eud_handler` always falls back to `__ANON__.OUT` (delivering to outsiders).
2. **OTS 1.7.0 cannot verify LDAPS peer certificates or hostnames** through any `config.yml` option because `flask_ldap3_login` omits `tls_ctx` and `ldap3.Tls` defaults to `ssl.CERT_NONE`.
3. **OTS 1.7.0 does not recheck LDAP on mTLS CoT sessions** (allowing natively `ppolicy`-locked accounts to keep delivering with previously issued certificates), and its SSL CoT `<auth>` path disconnects valid LDAP logins (`user = None` bug at `client_controller.py:208`).

Coordinator retains ownership of ticket/backlog closure decisions in `docs/backlog.md`.
