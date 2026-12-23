# RT-04 reference rebuild — 2026-12-09

## Scope and identities

This is a synthetic transport/reference-environment check. No Android device,
APK, personal location, or QA service was used. The client is CPython 3.14.7
standard-library `ssl`; TLS is constrained to 1.2 with server chain and
`localhost` hostname verification enabled. Both synthetic client certificates
are issued by OTS and belong to distinct enabled users with IN/OUT membership
in `__ANON__`.

- Host: Darwin arm64, Docker engine 29.4.0, Compose v5.1.2.
- OTS: 1.7.0, `linux/amd64` emulation, image digest
  `sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`.
- RabbitMQ image digest:
  `sha256:d74949457982b2e9d353f8c983f6b490b3b19b83c75209761c338df4c886fc52`.
- Versioned official [OTS certificate authority source](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/certificate_authority.py)
  was consulted for the provisioning API. Source commit and image identity are
  inherited from the [original pinned reference](../reference-server.md);
  installed distribution version is independently asserted on every run.
- Fixture: `rebuild_ots.py` and `provision_ots.py` (ported to
  [rebuild_ots.ts](../../tools/ts/reference/rebuild_ots.ts) and
  [provision_ots.ts](../../tools/ts/reference/provision_ots.ts) in RT-52).

## Configuration and procedure

Copy only the two harness files into an empty temporary directory. Run from
`/tmp`, without access to an existing runtime config or credentials:

```sh
python3 <TMP_DIR>/rustytak-rt04-clean-_o6_qxfb/rebuild_ots.py
```

The portable invocation from a clean checkout is
`python3 tools/reference/rebuild_ots.py`. No dependencies beyond Python and
Docker/Compose are installed on the host. This verification used cached pinned
images; a cold registry download was not exercised.

The harness creates two new data directories, random CA/account passwords and
fresh certificates. It uses an isolated random Compose project, publishes only
`127.0.0.1:24089`, shares SQLite inside each round, and enables RabbitMQ's
`transient_nonexcl_queues` compatibility setting. Web, parser and TLS use the
same OTS image; TCP streaming, plugins and MediaMTX are disabled. Web and
RabbitMQ have no published ports. Generated credentials, packages, database and
logs are kept outside Git in a mode-0700 temporary parent and deleted after
the run. OTS processes run as container root, matching the original local
fixture; this is not deployment-hardening evidence.

Expected: healthy internal web service, OTS version 1.7.0, one parser consumer,
two authenticated TLS handshakes, a missing-certificate handshake rejection
corroborated by the OTS log, then complete project teardown. Repeat with new
data and prove different CA and sender certificate fingerprints.

## Harness correction

The first development run passed parser, both positive TLS checks and the
negative TLS check, then failed its log assertion because it inspected Docker
stdout. OTS records this denial in its file log. The corrected harness waits
for `PEER_DID_NOT_RETURN_A_CERTIFICATE` under the disposable `data/logs` directory.
That first project was torn down by the harness. No upstream code was changed.

## Actual results

The clean-copy command exited 0 at approximately 22:55 UTC. Both rounds used
project `rustytak-rt04-7b52cf3f`; each independently printed:

```text
PASS OTS 1.7.0; cot_parser consumers=1
PASS rustytak-sender: TLS 1.2 with CA and localhost verification
PASS rustytak-recipient: TLS 1.2 with CA and localhost verification
PASS missing client certificate denied: SSLV3_ALERT_HANDSHAKE_FAILURE
PASS server log: PEER_DID_NOT_RETURN_A_CERTIFICATE
PASS stack stopped and project volumes removed
```

Public certificate SHA-256 fingerprints over DER bytes:

| Round | CA | Sender |
| --- | --- | --- |
| 1 | `79755fc8b9cf1de5215581c3595bf9b29da00945898cae6c471ffcf3ade8695d` | `a3299fc3d53de453b186a35ad91e5598c9a02eea33a80e486f29ded455210a50` |
| 2 | `2ee00018ab22a8f74d0f15e77892110611da4dc386ff3d871a839ed2fe85f999` | `6e9bacd02a3e237602ab19a09319a5533616b1dafcc8719173fb9a85c6402596` |

The final assertions printed:

```text
PASS recreated stack with different CA and sender certificates
PASS disposable credentials and logs removed
```

Both acceptance criteria are complete. The coordinator owns the shared backlog
checkbox and should link this evidence when integrating the ticket. No Rust
code changed, so Cargo checks are not applicable to this fixture-only change.

## Limits

This ticket establishes a repeatable reference environment. It does not claim
CoT relay, ATAK map display, HTTPS authentication, enrollment, untrusted-client
certificate rejection, TLS 1.3 qualification, or channel isolation. Existing
device evidence remains in the parity tracker and was not rerun. The existing
`rustytak-reference` project on QA port 18089 was left running and untouched.
