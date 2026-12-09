# Reference tools

## Device-profile observation (RT-14)

Run `python3 tools/reference/profile_reference.py` for the scoped pinned OTS
profile workflow on loopback HTTPS 31443 and CoT 31489. It exercises synthetic
profile creation, another identity and missing-certificate requests, replacement,
removal and stack restart. Only sanitized synthetic preferences and ZIP entry
names are printed. See [RT-14 results and limitations](../../docs/evidence/rt-14-device-profiles.md).

## Authenticated loopback HTTPS replay (RT-07)

Run `python3 tools/reference/https_reference.py` to build a fresh pinned OTS
fixture, replay an authenticated `/api/me` request and a denied request, restart
the whole stack/network, and repeat. Defaults are loopback 27443 for HTTPS and
27089 for CoT; `--port` and `--cot-port` select alternatives excluding 18089 and
24089. TLS chain and hostname verification are always enabled. The isolated
Nginx proxy uses an additional digest-pinned image. Credentials and logs are
temporary and removed on normal exit. Only allowlisted response fields and
public certificate fingerprints are printed.

The [sanitized manifest](https_requests.json) defines replay requests. See
[RT-07 evidence and endpoint discovery](../../docs/evidence/rt-07-reference-https.md)
for authentication setup, restart semantics, workflow owners and limitations.
The original RT-04 command below retains its default behavior.

## Scripted comparison (RT-05)

From the checkout root with Python 3.11+, Cargo and Docker/Compose:

```sh
sh tools/reference/compare_exchange.sh --output /tmp/rt-05-exchange.json
```

This installs pinned PyTAK in a disposable venv and compares identical events
against a fresh OTS instance and the local Rust binary, including reconnect.
Default loopback ports 25089 and 25090 must be free (including any recent socket
teardown); override with `--ots-port` and `--rust-port` if needed. QA 18089 is
rejected. Credentials and services are removed; the JSON evidence survives.
See [observed results and explicit parity gaps](../../docs/evidence/rt-05-scripted-exchange.md).

## Disposable OTS rebuild (RT-04)

From a clean checkout with Python 3.11+ and a running Docker engine with Compose:

```sh
python3 tools/reference/rebuild_ots.py
```

This runs two independent fresh installations using the OTS and RabbitMQ image
digests recorded in [the original setup](../../docs/reference-server.md). Images
are pulled if absent. On Apple silicon OTS runs with `linux/amd64` emulation.
Allow several minutes and Internet access for an uncached image pull. No Python
packages need installing on the host. The synthetic client is Python's standard
library `ssl`, not ATAK or PyTAK.

Each installation starts RabbitMQ and OTS web, waits for internal web health,
provisions a fresh CA/server certificate and two synthetic user identities,
starts TLS and the parser, confirms one `cot_parser` consumer, verifies both
client handshakes with CA and hostname verification, and verifies a missing
client certificate is denied by both the client and server log. The stack is
stopped between installations, including its network and anonymous volumes.
The final check compares CA and sender certificate fingerprints across runs.

Only `127.0.0.1:24089` is published. `--port` selects another unused test port;
QA port 18089 is forbidden. A random `rustytak-rt04-*` Compose project isolates
each invocation. The fixture never uses Android, ADB, existing identities, or
the existing `rustytak-reference` project. Credentials, generated data packages,
database and raw logs live under a private system temporary directory, protected
by umask 077 and a 0700 parent, and are deleted on normal exit (including test
failure). Standard output contains only synthetic names and public certificate
fingerprints; it can be saved as nonsecret evidence.

An abrupt termination or Docker outage can prevent cleanup. Use the printed
project name with `docker compose -p PROJECT -f TEMP/round-N/compose.json down
--volumes --remove-orphans` before removing its temporary directory. Do not
remove other projects or run a global Docker prune. The fixture is a local CoT
transport reference, not a hardened deployment; internal RabbitMQ uses its
default account on an isolated project network. TLS 1.2 is selected so rejection
is synchronous during the handshake. Relay, real client display, enrollment,
HTTPS and channel isolation are outside this test.

## Synthetic TEST-001 sender

This single-shot sender implements the fixture in [the parity baseline](../../docs/parity.md#first-milestone-baseline) using **PyTAK 7.6.1** and Python 3.11 or newer. It sends one XML CoT event, drains the transport, closes the connection and exits. It does not reconnect or send periodic events. Each invocation uses fresh UTC timestamps and a five-minute expiry, UID `rustytak-test-001`, callsign `TEST-001`, latitude `35.0000`, and longitude `-110.0000`.

Install and invoke from the repository root:

```sh
python3 -m venv /tmp/rustytak-sender
/tmp/rustytak-sender/bin/python -m pip install -r tools/reference/requirements.txt
/tmp/rustytak-sender/bin/python tools/reference/send_test_001.py \
  tls://localhost:8089 \
  --ca /absolute/path/ca.pem \
  --cert /absolute/path/sender.pem \
  --key /absolute/path/sender.key
```

Use a local test server's DNS name or IP address matching its certificate SAN; IP literals require an IP SAN. Supply PEM files and an unencrypted test private key, protected with filesystem permissions. Both peer-chain and hostname verification are required, with no insecure CLI bypass. The default total timeout is ten seconds (`--timeout` overrides it). A nonzero exit reports a failed attempt. A successful exit records a transport write, not server routing or recipient display. PyTAK can emit optional `cryptography` and `aiohttp` dependency warnings; neither extra is needed for this PEM-based transport.

For the OTS comparison, provision separate sender and recipient certificates and put both in the same authorized channel as described in the baseline. Record the actual OTS version/configuration and ATAK build, then observe UID and location on the recipient. This utility does not provision those identities or alter server configuration.

## Loopback smoke evidence — 2026-12-09

Executed from the repository root using the supplied environment:

```sh
/var/folders/1b/pcqhkh6d7gq8r7_tg0nqgn9h0000gn/T/rusty-tak-ref.sDVNEkzEE4/sender/bin/python tools/reference/smoke_test.py
```

The smoke test uses `openssl` to create disposable CAs and server/client certificates, starts a Python TLS receiver bound to an ephemeral loopback port, invokes the sender as a subprocess, and deletes the credentials afterward. Run it with any Python environment containing the pinned dependency.

Observed result (exit 0):

```text
PASS hostname=localhost, trust=ca, expected_success=True
PASS hostname=127.0.0.1, trust=ca, expected_success=False
PASS hostname=localhost, trust=untrusted, expected_success=False
PASS exactly one authenticated CoT event; UID, callsign, location and fresh expiry preserved
```

The positive case verifies client authentication at the receiver and exactly one complete event. The negative cases verify rejection of a hostname mismatch and an untrusted server chain before an event reaches the receiver. This is **sender smoke evidence only**, using a Python standard-library receiver, not OpenTAKServer. It makes no OTS, Rusty TAK server, or ATAK compatibility claim; those parity runs remain pending.
