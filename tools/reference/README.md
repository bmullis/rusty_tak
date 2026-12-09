# Synthetic TEST-001 sender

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
