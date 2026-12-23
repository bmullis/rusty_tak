# RT-32 · Publish container image and prebuilt release binaries

Lower deployment friction for TAK operators without a Rust or Node toolchain while preserving Rusty TAK's single-binary, non-root, mTLS-only security posture and directional-channel boundaries.

**Owner label** `ready-for-agent`
**Blocked by** [RT-18](18-rehearse-a-local-release.md) and the [repository CI workflow](../../.github/workflows/ci.yml)
**External prerequisite** None for local container builds, smoke tests, and workflow validation; publishing tagged release archives and GHCR images requires a maintainer `v*` tag push with GitHub Actions `contents: write` and `packages: write` permissions.

## Acceptance

- [x] Add a multi-stage `Dockerfile` that builds the browser map bundle (frozen dependencies) and a locked release `rusty-tak` binary, runs as a non-root user in a minimal runtime image with explicit volume mounts for TLS certificates and SQLite stores, embeds no secrets, and defines a working readiness/health check.
- [x] Add an example `compose.yml` bound to loopback by default that documents certificate and SQLite store volume mounts and optional `--map-bind` (browser map) and `--udp-ingest` flags.
- [x] Add a GitHub Actions release workflow (`.github/workflows/release.yml`, triggered on `v*` tags) that builds and attaches checksummed (`SHA256SUMS`) release archives for Linux (`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` or `musl`) and macOS (`aarch64-apple-darwin`) and publishes an OCI container image to GHCR (`ghcr.io/bmullis/rusty_tak`).
- [x] Add an automated smoke test verifying the built container starts with synthetic fixtures, passes readiness/health checks, and fails closed (refuses startup) when required mTLS flags or certificate files are missing or invalid.
- [x] Write an operator deployment guide (`docs/deployment.md`) covering container, Compose, and prebuilt binary operation and link it from [docs/README.md](../README.md) and [README.md](../../README.md).
- [x] Pass `cargo fmt --all --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked`.

## Implementation and verification

- Added opt-in loopback-only `--health-bind <LOOPBACK:PORT>` (`GET /readyz` returning `200` when `Monitor` reports `ready=true`, `503` otherwise, `404`/`405` on other paths/methods) in [`src/monitor.rs`](../../src/monitor.rs) and explicit opt-in `--allow-non-loopback-bind` for bridged container `--bind` in [`src/listener.rs`](../../src/listener.rs) and [`src/main.rs`](../../src/main.rs) while preserving default loopback-only rejection and strict loopback enforcement for `--health-bind` and `--udp-ingest` (covered by [`tests/health_and_bind.rs`](../../tests/health_and_bind.rs)).
- Added [`.dockerignore`](../../.dockerignore), multi-stage [`Dockerfile`](../../Dockerfile) (frozen `pnpm@12.5.1` browser map build, locked Rust `1.94.1` release binary, `debian:bookworm-slim` runtime running as `10001:10001` with `/readyz` `HEALTHCHECK`), and hardened loopback-bound [`compose.yml`](../../compose.yml).
- Added SHA-pinned [`.github/workflows/release.yml`](../../.github/workflows/release.yml) producing checksummed `.tar.gz` archives (`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`) with `SHA256SUMS` and multi-arch (`linux/amd64`, `linux/arm64`) GHCR images (`ghcr.io/bmullis/rusty_tak`).
- Added and ran `tools/container/check_container.py` (later ported to [`tools/ts/check_container.ts`](../../tools/ts/check_container.ts) in [RT-51](51-rust-state-backup-and-ts-ops.md)) against Docker (non-root `10001:10001`, zero embedded secrets, container CLI SQLite initialization, `HEALTHCHECK` -> `healthy`, `/readyz` HTTP `200`, host-to-container mTLS CoT & browser map isolation, clean `SIGTERM` exit, and fail-closed startup rejection).
- Documented operator deployment in [`docs/deployment.md`](../deployment.md) and linked it from [`docs/README.md`](../README.md) and [`README.md`](../../README.md).
