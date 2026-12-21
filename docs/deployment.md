# Deployment Guide

Deploy Rusty TAK without installing a Rust or Node.js toolchain using prebuilt GitHub Release archives, the published OCI container image (`ghcr.io/bmullis/rusty_tak`), or Docker Compose ([`compose.yml`](../compose.yml)).

All deployment methods preserve Rusty TAK's security posture:

- **Mutual TLS required:** The CoT listener (`--bind`) and browser map/Admin Console (`--map-bind`) authenticate clients with X.509 client certificates verified against your `--client-ca` bundle and enforce directional channel grants from `--device-store`.
- **Zero embedded secrets:** Neither release archives nor container images include default certificates, private keys, or pre-populated SQLite stores.
- **Non-root execution:** The container runs as UID/GID `10001:10001` (`rusty-tak`) with all Linux capabilities dropped and supports a read-only root filesystem.
- **Fail-closed loopback defaults:** `--bind`, `--https-bind`, `--health-bind`, `--metrics-bind`, and `--udp-ingest` reject non-loopback addresses by default. Bridged container port forwarding uses the explicit opt-in `--allow-non-loopback-bind` flag on `--bind` while keeping host port publication bound to `127.0.0.1`, and `--health-bind`, `--metrics-bind`, and `--udp-ingest` remain strictly loopback-only regardless of `--allow-non-loopback-bind`.

## 1. Prebuilt GitHub Release binaries

Tagged releases (`v*`) built by [`.github/workflows/release.yml`](../.github/workflows/release.yml) publish checksummed `.tar.gz` archives for:

| Target triple | Platform |
| --- | --- |
| `x86_64-unknown-linux-gnu` | Linux x86_64 (glibc, Ubuntu 24.04+) |
| `aarch64-unknown-linux-gnu` | Linux ARM64 (glibc, Ubuntu 24.04+) |
| `aarch64-apple-darwin` | macOS Apple Silicon |

Each archive contains the `rusty-tak` binary, prebuilt browser map & Admin Console assets (`map-assets/`), `README.md`, `LICENSE-MIT`, and `LICENSE-APACHE`.

### Download and verify `SHA256SUMS`

```sh
VERSION="v0.3.0"
TARGET="x86_64-unknown-linux-gnu"   # or aarch64-unknown-linux-gnu / aarch64-apple-darwin
BASE_URL="https://github.com/bmullis/rusty_tak/releases/download/${VERSION}"

curl -fsSLO "${BASE_URL}/rusty-tak-${VERSION}-${TARGET}.tar.gz"
curl -fsSLO "${BASE_URL}/SHA256SUMS"

# Linux:
sha256sum --ignore-missing -c SHA256SUMS
# macOS:
# shasum -a 256 --ignore-missing -c SHA256SUMS

tar -xzf "rusty-tak-${VERSION}-${TARGET}.tar.gz"
cd "rusty-tak-${VERSION}-${TARGET}"
./rusty-tak --version
```

### Initialize stores and run natively

Provision your server certificate/key and client CA bundle in a private operator directory (outside Git), initialize the SQLite policy store, register client certificates, and grant directional channel memberships (see [device access](device-access.md) and [channels](channels.md)):

```sh
./rusty-tak device init --store /var/lib/rusty-tak/devices.sqlite
CLIENT_ID=$(./rusty-tak device create \
  --store /var/lib/rusty-tak/devices.sqlite \
  --cert /etc/rusty-tak/certs/client.pem)
./rusty-tak channel create --store /var/lib/rusty-tak/devices.sqlite --name ops
./rusty-tak channel set \
  --store /var/lib/rusty-tak/devices.sqlite \
  --name ops --id "${CLIENT_ID}" --mode both
```

Optionally grant an operator certificate access to the integrated **Admin** workspace (`Map | Admin`, see [Operator Admin Console](browser-admin.md)):

```sh
./rusty-tak device set-admin \
  --store /var/lib/rusty-tak/devices.sqlite \
  --id "${CLIENT_ID}" --admin true
```

Start Rusty TAK on loopback with optional readiness probe and browser map:

```sh
./rusty-tak \
  --bind 127.0.0.1:8089 \
  --cert /etc/rusty-tak/certs/server.pem \
  --key /etc/rusty-tak/certs/server.key \
  --client-ca /etc/rusty-tak/certs/client-ca.pem \
  --device-store /var/lib/rusty-tak/devices.sqlite \
  --health-bind 127.0.0.1:8090 \
  --map-bind 127.0.0.1:8444 \
  --map-assets ./map-assets
```

## 2. Container image (Docker / OCI)

Multi-architecture (`linux/amd64`, `linux/arm64`) images are built natively in parallel on `ubuntu-24.04` (`linux/amd64`) and `ubuntu-24.04-arm` (`linux/arm64`) runners from [`Dockerfile`](../Dockerfile), pushed by digest, and merged into a single multi-arch OCI manifest published on release tags to `ghcr.io/bmullis/rusty_tak`.

- **Non-root user:** `rusty-tak` (`10001:10001`)
- **Binary:** `/usr/local/bin/rusty-tak` (entrypoint)
- **Bundled browser map assets:** `/usr/share/rusty-tak/map-assets`
- **Volumes:** `/etc/rusty-tak/certs` (mount read-only), `/var/lib/rusty-tak` (writable SQLite stores), and optional `/etc/rusty-tak/maps/basemap.mbtiles` (mount read-only `:ro` for `--map-mbtiles`)
- **Health check:** Polls `$RUSTY_TAK_HEALTH_URL` (default `http://127.0.0.1:8090/readyz`) every 10s; returns HTTP `200` (`{"ready":true}`) when `--health-bind 127.0.0.1:8090` is configured and the CoT listener is serving, and HTTP `503` (`{"ready":false}`) during startup or shutdown drain.

### Build locally or pull from GHCR

```sh
# Pull a tagged release image:
docker pull ghcr.io/bmullis/rusty_tak:latest

# Or build locally from a clean checkout:
docker build -t rusty-tak:local .
```

### Initialize SQLite stores with the container CLI

Create operator directories on the host owned or accessible by UID/GID `10001:10001` (`certs/` readable, `data/` writable), place `server.pem`, `server.key`, `client-ca.pem`, and your client certificates in `./certs`, and initialize `./data/devices.sqlite`:

```sh
mkdir -p certs data
# On Linux hosts, match the container's non-root UID/GID:
# sudo chown -R 10001:10001 data

docker run --rm \
  -v "$(pwd)/certs:/etc/rusty-tak/certs:ro" \
  -v "$(pwd)/data:/var/lib/rusty-tak" \
  rusty-tak:local \
  device init --store /var/lib/rusty-tak/devices.sqlite

CLIENT_ID=$(docker run --rm \
  -v "$(pwd)/certs:/etc/rusty-tak/certs:ro" \
  -v "$(pwd)/data:/var/lib/rusty-tak" \
  rusty-tak:local \
  device create --store /var/lib/rusty-tak/devices.sqlite --cert /etc/rusty-tak/certs/client.pem)

docker run --rm \
  -v "$(pwd)/data:/var/lib/rusty-tak" \
  rusty-tak:local \
  channel create --store /var/lib/rusty-tak/devices.sqlite --name ops

docker run --rm \
  -v "$(pwd)/data:/var/lib/rusty-tak" \
  rusty-tak:local \
  channel set --store /var/lib/rusty-tak/devices.sqlite --name ops --id "${CLIENT_ID}" --mode both
```

### Run the hardened container

```sh
docker run -d \
  --name rusty-tak \
  --user 10001:10001 \
  --read-only \
  --tmpfs /tmp:noexec,nosuid,size=16m \
  --security-opt no-new-privileges:true \
  --cap-drop ALL \
  -p 127.0.0.1:8089:8089 \
  -p 127.0.0.1:8444:8444 \
  -v "$(pwd)/certs:/etc/rusty-tak/certs:ro" \
  -v "$(pwd)/data:/var/lib/rusty-tak" \
  rusty-tak:local \
  --bind 0.0.0.0:8089 \
  --allow-non-loopback-bind \
  --cert /etc/rusty-tak/certs/server.pem \
  --key /etc/rusty-tak/certs/server.key \
  --client-ca /etc/rusty-tak/certs/client-ca.pem \
  --device-store /var/lib/rusty-tak/devices.sqlite \
  --health-bind 127.0.0.1:8090 \
  --map-bind 0.0.0.0:8444 \
  --map-assets /usr/share/rusty-tak/map-assets
```

Verify container readiness and logs:

```sh
docker inspect --format '{{.State.Health.Status}}' rusty-tak
docker logs --tail 20 rusty-tak
```

## 3. Docker Compose (`compose.yml`)

[`compose.yml`](../compose.yml) provides a hardened, loopback-bound Compose definition ready to customize:

1. Place your TLS files (`server.pem`, `server.key`, `client-ca.pem`) under `./certs`.
2. Initialize `./data/devices.sqlite` (and optional `./data/points.sqlite`) using `docker compose run --rm`:
   ```sh
   docker compose run --rm rusty-tak device init --store /var/lib/rusty-tak/devices.sqlite
   ```
3. Uncomment any optional flags in [`compose.yml`](../compose.yml) (`--encoding tak-v1`, `--map-bind` / `--map-assets` / `--point-store`, or `--udp-ingest` / `--udp-ingest-identity`).
4. Start the service and confirm it transitions to `healthy`:
   ```sh
   docker compose up -d
   docker compose ps
   docker compose logs -f
   ```
5. Stop cleanly (sends `SIGTERM` so Rusty TAK marks `ready=false`, drains active sessions, and flushes SQLite WAL state):
   ```sh
   docker compose down
   ```

> **Exposing beyond loopback:** `compose.yml` publishes ports on `127.0.0.1` by default so an accidental start never exposes the server to untrusted networks. Before replacing `127.0.0.1` with a specific LAN/VPN interface IP, ensure your server certificate SAN covers that hostname/IP, `--device-store` is enabled, and firewall rules restrict access to authorized networks.

## 4. Optional features and flags

| Capability | Flags | Notes |
| --- | --- | --- |
| TAK Protocol v1 protobuf | `--encoding tak-v1` | Advertises TAK Protocol v1 alongside legacy CoT XML ([parity](parity.md)). |
| Browser map & Admin Console | `--map-bind 0.0.0.0:8444 --map-assets /usr/share/rusty-tak/map-assets` | Optional `--point-store /var/lib/rusty-tak/points.sqlite` (initialize with `point init`) and at most one of `--map-mbtiles /etc/rusty-tak/maps/basemap.mbtiles` (read-only `:ro` mount supported), `--map-basemap DIR`, or `--map-tiles URL` ([browser map guide](../tools/browser-map/README.md), [Admin Console](browser-admin.md)). |
| Readiness HTTP probe | `--health-bind 127.0.0.1:8090` | Strictly loopback-only `GET /readyz` (`200` when `Monitor` reports `ready=true`, `503` otherwise; `404`/`405` on other paths/methods). Never exposes peer identities or CoT data. |
| Prometheus metrics | `--metrics-bind 127.0.0.1:9090` | Strictly loopback-only `GET /metrics` (`text/plain; version=0.0.4; charset=utf-8`, `Cache-Control: no-store`; `404`/`405` on other paths/methods). Exposes aggregate readiness, CoT connection/session/delivery, SSE client, UDP ingest, federation link, and configured store counters; never exposes fingerprints, callsigns, coordinates, host paths, or secrets, and never evicts the 500-entry in-memory audit ring. |
| Loopback UDP CoT ingest | `--udp-ingest 127.0.0.1:4242 --udp-ingest-identity <SHA256>` | Strictly loopback-only even when `--allow-non-loopback-bind` is set. In containers, run the sensor bridge in a sidecar sharing `network_mode: service:rusty-tak` ([UDP ingest guide](udp-ingest.md)). |
| Enrollment, missions, packages, profiles, plugins | `--https-bind 127.0.0.1:8443 --enrollment-ca-key /etc/rusty-tak/certs/ca.key` | Loopback-only HTTPS surface; see [enrollment](enrollment.md), [missions](missions.md), [data packages](data-packages.md), and [plugin catalog](plugin-catalog.md). |

Collect container/process `stderr` continuously: `audit_v1` records security and operator events and `monitor_v1` emits one-second aggregate readiness and delivery counters without device identifiers or coordinates.

## 5. Automated container smoke test

Run the repository's disposable container smoke test to build [`Dockerfile`](../Dockerfile), initialize a temporary SQLite store with synthetic certificates, verify non-root UID/GID `10001`, wait for Docker `HEALTHCHECK` to report `healthy`, verify `GET /readyz` returns HTTP `200`, exercise host-to-container mTLS CoT and browser map isolation, and verify fail-closed startup rejection:

```sh
python3 tools/container/check_container.py
# Or test an already-built/pulled image tag:
python3 tools/container/check_container.py --image ghcr.io/bmullis/rusty_tak:latest
```

All temporary containers, fixture certificates, and temporary images created by the script are cleaned up automatically in a `finally` block.

## 6. Backup, restore, and upgrades

Follow the offline whole-dataset procedure in [Local durable state recovery](state-recovery.md) before upgrading binaries or container images:

1. Stop the Rusty TAK container or service cleanly (`SIGTERM`) and ensure no operator CLI commands are writing to `/var/lib/rusty-tak`.
2. Back up all configured SQLite stores together with `tools/state_backup.py backup --writers-stopped ...`, and keep TLS private keys and certificates in a separate protected backup.
3. Pull or verify the new binary/image, start it against the existing data volume, verify `ready=true` (`GET /readyz` HTTP `200`), and validate client authentication and directional channel isolation.
