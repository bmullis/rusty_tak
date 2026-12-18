# Loopback-only UDP CoT ingest bridge

Rusty TAK provides an opt-in, **loopback-only** UDP Cursor on Target (CoT) XML ingest bridge (`RT-31`) so local sensor gateways — such as ADS-B receivers, AIS feeds, mesh bridges, or local scripts — can publish CoT events into Rusty TAK without implementing mutual TLS or weakening Rusty TAK's authenticated core.

## Security model

UDP datagrams carry no transport authentication. To preserve Rusty TAK's mutual-TLS and directional-channel security boundaries, the UDP ingest bridge enforces four invariants:

1. **Loopback-only binding:** `--udp-ingest` only accepts explicit loopback IP addresses (`127.0.0.1:<port>` or `[::1]:<port>`). Non-loopback addresses such as `0.0.0.0:8087`, LAN IPs, `[::]:8087`, or IPv4-mapped IPv6 addresses are rejected at startup so unauthenticated network UDP can never be exposed accidentally.
2. **Bound device identity:** `--udp-ingest` always requires `--udp-ingest-identity <SHA256>` and `--device-store <PATH>`. Every ingested datagram is attributed to that operator-managed device identity, never to the CoT `uid` attribute.
3. **Per-datagram fail-closed authorization:** Before parsing or relaying each datagram, Rusty TAK queries `--device-store` in a single read-only SQLite snapshot. The ingest identity must be registered, enabled, directory-admitted (when directory admission is in use), and hold a `send` grant on at least one configured channel. Disabling the identity or revoking its `send` grant takes effect immediately on the next datagram; database errors fail closed.
4. **Sanitized audit logging (`audit_v1`):** Startup, shutdown, denied datagrams, and malformed datagrams emit `audit_v1` records (`event=udp_ingest`, `actor=server`) to both stderr and the 500-entry Admin Console audit ring buffer. Accepted ingests emit `audit_v1` (`outcome=accepted`) to stderr only so high-rate sensor traffic never evicts security, admin, or lifecycle entries from the in-memory ring buffer. Raw CoT XML, callsigns, UIDs, and coordinates are never logged.

> **Host trust boundary:** Any local process on the same host can send UDP datagrams to loopback. Run the UDP ingest bridge only on hosts where local processes are trusted to publish under the configured `--udp-ingest-identity`, and scope that identity's channel grants strictly to the target sensor channel(s) using `send`-only membership.

## CLI flags

Both flags are optional and must be supplied together alongside `--device-store`:

- `--udp-ingest <LOOPBACK:PORT>` — Explicit loopback IP and port to bind (for example `127.0.0.1:8087`, `[::1]:8087`, or `127.0.0.1:0` for an ephemeral port).
- `--udp-ingest-identity <SHA256>` — Lowercase 64-character hexadecimal SHA-256 device identity registered in `--device-store`. Cannot match a reserved `--federation-peer` identity.

Once bound, Rusty TAK prints:

```text
UDP CoT ingest listening on 127.0.0.1:8087
```

## Setup and usage

Provision a dedicated certificate identity for the sensor gateway and grant it `send` access on the intended channel (see [device authorization](device-access.md) and [directional channels](channels.md)):

```sh
SENSOR_ID=$(target/debug/rusty-tak device create \
  --store /private/operator/devices.sqlite \
  --cert /private/operator/sensor-gateway.pem)

target/debug/rusty-tak channel create \
  --store /private/operator/devices.sqlite \
  --name sensors

target/debug/rusty-tak channel set \
  --store /private/operator/devices.sqlite \
  --name sensors \
  --id "$SENSOR_ID" \
  --mode send
```

Start Rusty TAK with the loopback UDP ingest bridge enabled:

```sh
target/debug/rusty-tak \
  --bind 127.0.0.1:8089 \
  --cert /private/operator/server.pem \
  --key /private/operator/server-key.pem \
  --client-ca /private/operator/client-ca.pem \
  --device-store /private/operator/devices.sqlite \
  --udp-ingest 127.0.0.1:8087 \
  --udp-ingest-identity "$SENSOR_ID"
```

### Sending a CoT XML datagram

Each UDP datagram must contain **one** UTF-8 CoT XML `<event ...>...</event>` document (at most 64 KiB, optional XML declaration and surrounding XML whitespace allowed). Unknown `<detail>` elements are preserved unchanged.

With Python:

```python
import datetime
import socket

now = datetime.datetime.now(datetime.timezone.utc)
stale = now + datetime.timedelta(minutes=5)
fmt = lambda t: t.strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"

cot = (
    f'<event version="2.0" uid="adsb-demo-001" type="a-f-A-C" how="m-g" '
    f'time="{fmt(now)}" start="{fmt(now)}" stale="{fmt(stale)}">'
    f'<point lat="35.002000" lon="-109.994000" hae="3000.0" ce="10.0" le="10.0"/>'
    f'<detail><contact callsign="ADSB-001"/><adsb icao="a1b2c3"/></detail>'
    f'</event>'
)

with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
    sock.sendto(cot.encode("utf-8"), ("127.0.0.1", 8087))
```

With `nc` (netcat):

```sh
printf '<event version="2.0" uid="sensor-001" type="a-f-G-U-C" how="m-g" time="2026-12-18T20:00:00.000Z" start="2026-12-18T20:00:00.000Z" stale="2026-12-18T20:05:00.000Z"><point lat="35.002" lon="-109.994" hae="100.0" ce="10.0" le="10.0"/><detail><contact callsign="SENSOR-01"/></detail></event>' \
  | nc -u -w0 127.0.0.1 8087
```

## Channel routing, browser map, and limits

- **mTLS TAK clients:** Accepted datagrams are routed through the same bounded relay as mTLS sessions. Only connected clients holding a `receive` grant on a channel where `--udp-ingest-identity` holds `send` receive the event. Clients that negotiated TAK Protocol v1 (`--encoding tak-v1`) automatically receive the converted protobuf frame; XML clients receive the original CoT XML bytes verbatim.
- **Browser map:** When `--map-bind` is enabled, valid `a-*` tracks ingested over UDP are observed under `--udp-ingest-identity` and appear in `/map/api/tracks` for authorized viewers holding `receive` on an overlapping channel. Revoking the ingest identity's `send` grant or disabling the identity immediately hides its tracks from `/map/api/tracks` as well as denying new datagrams.
- **Datagram validation and resilience:** Datagrams that are empty, exceed 64 KiB, contain invalid UTF-8, `DOCTYPE`, incomplete/malformed XML, trailing non-whitespace bytes, or multiple `<event>` roots are rejected and audited as `event=udp_ingest outcome=malformed` without stopping the listener.
- **Reserved UIDs and heartbeats:** CoT events targeting reserved shared map object UIDs are dropped and audited as `shared_map_object reserved_uid`. Keepalive heartbeats (`type="t-x-c-t"`) are never fanned out to peer sessions.
- **Clean shutdown:** On `SIGINT` / `SIGTERM`, the server signals the UDP ingest worker and joins it cleanly before exiting, emitting `event=udp_ingest outcome=stopped`.
