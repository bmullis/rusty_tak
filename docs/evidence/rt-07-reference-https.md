# RT-07 HTTPS reference requests — 2026-12-09

## Reproduction and scope

Run `python3 tools/reference/https_reference.py` from a clean checkout with
Python 3.11+ and Docker Compose. The client uses the Python standard library;
no host packages or existing credentials are required. The fixture reuses
[RT-04 provisioning](rt-04-reference-rebuild.md) and its pinned OTS 1.7.0 and
RabbitMQ image digests. The source snapshot is OTS tag `1.7.0`, commit
`9133c42f40a5519c77469fa03013b0fb1e54f9bf`, independently cloned for discovery.
The added Nginx image is pinned to
`sha256:a8b39bd9cf0f83869a2162827a0caf6137ddf759d50a171451b335cecc87d236`.

Only loopback ports 27089 (CoT) and 27443 (HTTPS) are published. Override them
with `--cot-port` and `--port`; QA 18089 and RT-04 24089 are rejected. A random
`rustytak-rt07-*` Compose project isolates the fixture. Nginx terminates HTTPS
using the OTS-issued localhost certificate and proxies to the unpublished web
service. Optional client certificates are verified against the fixture CA;
Nginx replaces `X-Ssl-Cert` with the TLS client's escaped certificate, never a
caller-provided header. The tested requests use application token authentication,
not certificate authentication. Certificate-based HTTPS workflows remain untested.

The fixture starts from fresh private data, verifies RT-04's CoT checks, then
logs in via `POST /api/login?include_auth_token`. It replays the committed
[request manifest](../../tools/reference/https_requests.json), tears down all
containers/network/anonymous volumes, starts again with the same private
database and CA, logs in anew, and repeats the requests. Thus this tests a clean
process/network restart with persisted identities, not a second new CA (RT-04
already covers fresh identities). Final teardown removes the isolated stack and
the temporary credentials, database, packages and raw logs. No QA/Android state
is touched. Abrupt termination recovery follows the RT-04 README instructions,
using this invocation's project and temporary directory.

HTTPS setup persists fresh random `SECURITY_PASSWORD_SALT` and `SECRET_KEY`
values in the private config, shared by the provisioner and web process. OTS
otherwise generates [process-specific defaults](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/defaultconfig.py); that is sufficient for RT-04's
certificate-only checks but is incompatible with shared password login.
OTS's [username validator](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/UsernameValidator.py)
also rejects hyphens in usernames, so RT-07 adds the
login-valid synthetic account `rustytak_https` while retaining RT-04's two
certificate identities. Development logins with `rustytak-sender` returned
400 with a generic authentication failure. Login first retrieves `/api/login` for its CSRF token and cookie,
then submits the ordinary JSON login form. Replay requests do not reuse login
cookies, so the denial case cannot accidentally inherit authentication.

An earlier fingerprint check also caught that OTS appends its CA to the server
PEM; the corrected check hashes just the leaf certificate. Failed development
runs were torn down and their private artifacts deleted.

## Sanitized exchange

All requests use `https://localhost:27443`, CA verification and hostname
verification. Each connection also compares the peer leaf certificate's DER
SHA-256 to the provisioned leaf. The same checks occur before the denied request;
a successful TLS handshake alone is not counted as an application success.

| Request | Authentication | Expected response | Committed response projection |
| --- | --- | --- | --- |
| `GET /api/me`, `Accept: application/json` | `Authentication-Token: <runtime token>` from normal login | 200 | `{"username":"rustytak_https","active":true}` |
| `GET /api/me`, `Accept: application/json` | No token and no cookie | 401 | Body omitted; status asserted |

The login password and token are injected in memory from freshly provisioned
synthetic credentials. Neither is written to the manifest or stdout. `/api/me`
returns another token, so output deliberately uses an allowlist of response
fields, not full body logging. The manifest stores method, path, authentication
choice, expected status and optional response fields/values; edit it to replay
additional JSON GET requests on this disposable fixture. More complex workflow
bodies, CSR signing, binary packages and certificate identity selection belong
in the implementation tickets below. Raw request/response dumps must remain
private until reviewed and sanitized, including embedded profile passwords.

## Endpoint discovery and implementation ownership

These are **source candidates**, not observed ATAK/WinTAK/iTAK exchanges or
claims of workflow parity. Links point to the exact inspected snapshot. Each
implementation ticket owns its workflow-specific request/response capture,
identity/permissions, synthetic input, result and denial case; RT-07 supplies
the HTTPS transport and the ordinary application authentication baseline.

| Workflow / capture owner | Candidate routes | Source and constraints |
| --- | --- | --- |
| [RT-09 enrollment](../tickets/09-enroll-and-renew-a-client-certificate.md) | `GET /Marti/api/tls/config`; `POST /Marti/api/tls/signClient/v2?clientUid=...` | [Enrollment source](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/marti_api/certificate_enrollment_api.py#L65): signing checks Basic auth and accepts a CSR; response shape depends on Accept. Config route itself has no auth check. Capture an actual CSR exchange and renewal here; the older `signClient/` stub is not enrollment evidence. |
| [RT-11 packages](../tickets/11-upload-and-retrieve-a-data-package.md) | `POST /Marti/sync/missionupload`; `GET /Marti/api/sync/search?hash=...`; `GET`/`HEAD /Marti/sync/content?hash=...` | [Package source](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/marti_api/data_package_marti_api.py#L111): multipart upload, hash lookup and binary download. Capture digest preservation and authorization rather than treating route presence as access control. |
| [RT-12 missions](../tickets/12-create-missions-and-manage-subscriptions.md) | `GET /Marti/api/missions`; `PUT /Marti/api/missions/<name>?creatorUid=...`; `PUT /Marti/api/missions/<name>/subscription` | [Mission source](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/marti_api/mission_marti_api.py#L239): verified forwarded certificate identity and an existing EUD matter; application token alone is insufficient. Capture actual mission and subscription transactions here. |
| [RT-13 mission sync](../tickets/13-synchronize-mission-changes-after-reconnect.md) | `GET /Marti/api/missions/<name>/changes`; mission content routes | [Changes source](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/marti_api/mission_marti_api.py#L1035): permission check and `MissionChange` response; capture reconnect behavior and ordering here. |
| [RT-14 profiles](../tickets/14-deliver-assigned-device-profiles.md) | `GET /Marti/api/tls/profile/enrollment`; `GET /Marti/api/device/profile/connection?syncSecago=...` (alias `/api/connection`) | [Profile source](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/marti_api/device_profile_marti_api.py#L168): ZIP response may contain CA passwords. Capture sanitized archive structure and assignment behavior here; never commit the generated ZIP. |

The authentication baseline uses the protected [identity route](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/ots_api/api.py#L259).
This is a scripted OTS HTTP client observation, not a native TAK client build
qualification or Rusty TAK parity result. No parity row is promoted.

## Actual results

Executed on Darwin arm64 with CPython 3.14.7, Docker engine 29.4.0 and Compose
5.1.2. OTS ran under `linux/amd64` emulation. Cached OTS/RabbitMQ images were
used; the pinned Nginx image was pulled during this task.

`python3 tools/reference/https_reference.py` exited 0 using project
`rustytak-rt07-a5be5079`. Both the fresh start and clean restart produced:

| Check | Actual |
| --- | --- |
| Normal login and token-authenticated `GET /api/me` | 200; `username=rustytak_https`, `active=true` |
| `GET /api/me` with no token/cookie | 401 |
| Chain and hostname verification on both requests | Passed, hostname `localhost` |
| Peer certificate matches provisioned leaf on both requests | Passed |

All four replay connections reported server certificate SHA-256
`2ad4f29edc8f0c8207d8e6ac281f441b0c4de7744e56eff8e5c194b11c1b917d`.
The fixture CA fingerprint was
`56a94b4b5767b45188c4016497f71187a0aa4d4d88a2380932093d90b331eb77`.
The run also passed OTS version 1.7.0, parser consumer readiness, both CoT client
handshakes and missing-client-certificate denial with server-log confirmation.
Final output:

```text
PASS HTTPS replay after clean stack/network restart
PASS stack stopped and project volumes removed
PASS disposable HTTPS credentials and logs removed
```

Python syntax, manifest JSON parsing and `git diff --check` passed. The CLI
rejected QA port 18089, RT-04 port 24089 and identical HTTPS/CoT ports with exit 2
before starting a fixture. The existing RT-04 command was also exercised on
isolated port 28089:

```sh
python3 tools/reference/rebuild_ots.py --port 28089
```

It exited 0 with project `rustytak-rt04-ba7781c4`, passed all transport and
server-log checks in both rounds, verified different CA and sender certificates,
and removed the stack and disposable data. This exercises the unchanged default
CoT-only path without activating the optional HTTPS account/configuration.
No RT-07 or regression project containers remained after cleanup.

No Rust code changes; Cargo checks are not applicable. Workflow-specific
captures remain scoped to RT-09/11/12/13/14 as listed above. The coordinator owns
the backlog checkbox and integration link.
