# Local OpenTAKServer reference

For a fresh disposable rebuild, use the committed [RT-04 fixture](../tools/reference/README.md#disposable-ots-rebuild-rt-04).
Its [two-run evidence](evidence/rt-04-reference-rebuild.md) verifies new credentials,
parser readiness and mutual TLS on isolated port 24089. The historical notes
below describe the separate QA runtime on port 18089.

Server-side setup verified on 2026-12-09. The running Docker Compose project is
`rustytak-reference`. It publishes only `127.0.0.1:18089`, for mutual TLS CoT.
Android import, adb reverse, and the synthetic sender exchange remain separate
client-side checks; this document does not claim that ATAK displayed a marker.

## Pinned runtime

- OpenTAKServer image: `ghcr.io/brian7704/opentakserver:1.7.0`, digest
  `sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`.
  Both Python distribution metadata and `opentakserver.__version__` report `1.7.0`.
- Tagged source: `1.7.0`, commit `9133c42f40a5519c77469fa03013b0fb1e54f9bf`.
- RabbitMQ image: `rabbitmq:4-management`, digest
  `sha256:d74949457982b2e9d353f8c983f6b490b3b19b83c75209761c338df4c886fc52`.
- Docker Desktop on Apple silicon; OTS explicitly uses `linux/amd64` emulation.
  SQLite is shared by the web service, TLS handler, and parser in the private
  bind-mounted data directory. This is a local test deployment.

## Private artifacts

For this run, set `REF` to
`/var/folders/1b/pcqhkh6d7gq8r7_tg0nqgn9h0000gn/T/rusty-tak-ref.sDVNEkzEE4/runtime`.
The parent temporary directory and runtime directory have mode `0700`; credential
files have mode `0600`. None of these secrets are checked into the repository.

| Relative path under `REF` | Purpose |
| --- | --- |
| `compose.json` | Four-service runtime definition |
| `rabbitmq.conf` | OTS queue compatibility setting |
| `data/config.yml` | Server settings and private CA password |
| `data/credentials.json` | Random PKCS#12 password and generated account passwords |
| `data/ca/ca.pem` | Public CA certificate for sender verification |
| `data/ca/certs/rustytak-sender/rustytak-sender.pem` | Sender client certificate |
| `data/ca/certs/rustytak-sender/rustytak-sender.nopass.key` | Sender PEM private key |
| `data/ca/certs/rustytak-android/rustytak-android.p12` | Separate Android client identity |
| `data/ca/certs/rustytak-android/rustytak-android_CONFIG.zip` | OTS-generated nested TAK data package |
| `provision.py` | Certificate and user provisioning routine |
| `verify.py` | Hostname-verified positive and negative TLS checks |
| `data/logs/opentakserver.log` | Runtime log |

The package contains `localhost:18089:ssl`, the CA truststore and Android identity.
It is sensitive because its preferences contain the PKCS#12 password. The intended
Android transport is `adb reverse tcp:18089 tcp:18089`, performed by the client
operator. No Android commands were run during server provisioning. OTS's stock
package also advertises profile/update HTTPS endpoints; those ports are not
published, so those optional services are outside this CoT-only runtime.

## Repeat setup and operate

Retain the private runtime directory for repeat runs. From that directory:

```sh
docker compose -f compose.json up -d rabbitmq web
docker exec rustytak-reference-web-1 curl -fsS http://127.0.0.1:8081/api/health
docker compose -f compose.json up -d tls parser
python3 verify.py
docker exec rustytak-reference-rabbitmq-1 rabbitmqctl list_queues name consumers
docker compose -f compose.json ps
```

Wait for the web health response before first provisioning. To reissue test
credentials, stop `tls` and `parser`, copy `provision.py` into the web container,
and run it there; this replaces client certificates and packages, so redistribute
them before restarting clients:

```sh
docker compose -f compose.json stop tls parser
docker cp provision.py rustytak-reference-web-1:/tmp/provision.py
docker exec rustytak-reference-web-1 python /tmp/provision.py
docker compose -f compose.json up -d tls parser
```

The provisioner uses OTS's own CA implementation, issues a server certificate with
DNS SAN `localhost`, and installs it in the filenames the TLS handler expects.
It creates distinct users `rustytak-sender` and `rustytak-android` with the `user`
role and explicit enabled IN/OUT memberships in `__ANON__`. It replaces the
initial administrator password. It uses the configured random CA password for
PKCS#12 generation. Client account passwords rotate on reissue;
certificate authentication is used for this test.

For a fresh rebuild, preserve `compose.json`, `rabbitmq.conf`, `provision.py`,
and `verify.py` in a new private runtime directory and create a fresh `data`
directory. Populate `data/config.yml` as JSON (valid YAML) with these values,
generating `OTS_CA_PASSWORD` locally with `secrets.token_hex(16)`:

```json
{
  "OTS_DATA_FOLDER": "/data",
  "OTS_CA_FOLDER": "/data/ca",
  "SQLALCHEMY_DATABASE_URI": "sqlite:////data/ots.db",
  "OTS_RABBITMQ_SERVER_ADDRESS": "rabbitmq",
  "OTS_CA_PASSWORD": "<new random private value>",
  "OTS_SSL_STREAMING_PORT": 18089,
  "OTS_SSL_VERIFICATION_MODE": 2,
  "OTS_ENABLE_TCP_STREAMING_PORT": false,
  "OTS_MEDIAMTX_ENABLE": false,
  "OTS_ENABLE_PLUGINS": false,
  "OTS_LISTENER_ADDRESS": "0.0.0.0"
}
```

Use the image digests above instead of mutable tags when recreating the exact
runtime. All three OTS containers mount `./data:/data`, set `OTS_DATA_FOLDER=/data`,
and use entrypoints `opentakserver`, `eud_handler --ssl`, and `cot_parser`.
Only the TLS service publishes `127.0.0.1:18089:18089`. RabbitMQ has no host
ports and uses its container-local default account on the project bridge network.
Its configuration must include
`deprecated_features.permit.transient_nonexcl_queues = true`; without this,
the pulled RabbitMQ release rejects the parser queue and the parser exits.
Keep runtime directories private and restore file permissions after provisioning.

Stop the reference with `docker compose -f compose.json down` when the client
experiment is finished. This leaves the bind-mounted data available for reruns.
The server was deliberately left running for the coordinator.

## Observed checks and limitations

After an OrbStack stop/restart, the host endpoint returned
`UNEXPECTED_EOF_WHILE_READING` although the TLS container accepted authenticated
TLS 1.2 and 1.3 connections internally and RabbitMQ had one parser consumer.
Recreating only the TLS container did not recover it. Running
`docker compose -f compose.json down` followed by `docker compose -f compose.json up -d`
recreated the project network and restored the host endpoint without changing
certificates or the bind-mounted database. This isolates the observed failure to
the host/container network path; the exact OrbStack forwarding fault was not
identified. After recovery, `python3 verify.py` passed both positive checks and
the missing-certificate rejection, and RabbitMQ again reported one parser
consumer. The runtime Compose file now makes TLS and parser startup depend on
RabbitMQ health, as the web service already did.

- Both issued client identities completed TLS 1.2 handshakes with trusted CA and
  `localhost` hostname verification enabled.
- A connection with no client certificate failed with a handshake alert; the
  server logged `PEER_DID_NOT_RETURN_A_CERTIFICATE`.
- The web health endpoint returned `{"status":"healthy"}` internally.
- RabbitMQ reported `cot_parser` with one consumer after the compatibility fix.
- Docker reported all four services running; only localhost port 18089 is mapped.
- Both ZIP layers passed CRC checks; the package's connection string was parsed
  and confirmed as `localhost:18089:ssl`.
- The image emitted ignored gevent/Python 3.13 post-fork assertions while invoking
  OpenSSL during certificate creation. Certificate creation and the checks above
  succeeded. No upstream code was modified.
- An untrusted-client-certificate case, client display, delivery, reconnect,
  enrollment, and isolation between channels were not tested here.
