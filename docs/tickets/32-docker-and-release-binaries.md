# RT-32 · Publish container image and prebuilt release binaries

Lower deployment friction for TAK operators without a Rust or Node toolchain while preserving Rusty TAK's single-binary, non-root, mTLS-only security posture and directional-channel boundaries.

**Owner label** `ready-for-agent`
**Blocked by** [RT-18](18-rehearse-a-local-release.md) and the [repository CI workflow](../../.github/workflows/ci.yml)
**External prerequisite** None for local container builds, smoke tests, and workflow validation; publishing tagged release archives and GHCR images requires a maintainer `v*` tag push with GitHub Actions `contents: write` and `packages: write` permissions.

## Acceptance

- [ ] Add a multi-stage `Dockerfile` that builds the browser map bundle (frozen dependencies) and a locked release `rusty-tak` binary, runs as a non-root user in a minimal runtime image with explicit volume mounts for TLS certificates and SQLite stores, embeds no secrets, and defines a working readiness/health check.
- [ ] Add an example `compose.yml` bound to loopback by default that documents certificate and SQLite store volume mounts and optional `--browser-map-bind` and `--udp-ingest` flags.
- [ ] Add a GitHub Actions release workflow (`.github/workflows/release.yml`, triggered on `v*` tags) that builds and attaches checksummed (`SHA256SUMS`) release archives for Linux (`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` or `musl`) and macOS (`aarch64-apple-darwin`) and publishes an OCI container image to GHCR (`ghcr.io/bmullis/rusty_tak`).
- [ ] Add an automated smoke test verifying the built container starts with synthetic fixtures, passes readiness/health checks, and fails closed (refuses startup) when required mTLS flags or certificate files are missing or invalid.
- [ ] Write an operator deployment guide (`docs/deployment.md`) covering container, Compose, and prebuilt binary operation and link it from [docs/README.md](../README.md) and [README.md](../../README.md).
- [ ] Pass `cargo fmt --all --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked`.
