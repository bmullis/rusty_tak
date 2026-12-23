# Contributing to Rusty TAK

Contributions to the Rust server, browser map and operator admin console, local CLI/MCP tooling, protocol fixtures, and documentation are welcome.

By participating in this project, you agree to abide by the [Code of Conduct](CODE_OF_CONDUCT.md).

## Prerequisites

Development and CI are verified on **Linux** (Ubuntu 24.04) and **macOS** (Apple silicon):

- **Rust**: Install via [rustup](https://rustup.rs/). The repository pins the toolchain in [`rust-toolchain.toml`](rust-toolchain.toml) (`rustfmt` and `clippy` included).
- **Node.js 24** and **pnpm 12** for the browser map, operator admin console (`tools/browser-map`), local CLI/MCP server, and TypeScript integration tooling (`tools/ts`).
- **OpenSSL 3** for disposable local certificate generation during tests and local quickstart runs.

## Quick Local Check

Verify your environment from the repository root:

```sh
./tak doctor
```

## Build and Verification

Before opening a pull request, run the full Rust and frontend checks:

```sh
cargo fmt --all --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

For changes under `tools/browser-map` (or any browser/admin API changes), build the frontend with frozen dependencies:

```sh
(cd tools/browser-map && pnpm install --frozen-lockfile --ignore-scripts && pnpm build)
```

### Integration Checks

Build the debug binary (`cargo build --locked`), install the frozen TypeScript tooling dependencies (`pnpm --dir tools/ts install --frozen-lockfile --ignore-scripts`), and run the disposable local integration suites:

```sh
node tools/ts/e2e/check_isolation.ts target/debug/rusty-tak --browser
node tools/ts/check_cli.ts
```

For browser UI and Operator Admin Console changes, run the Playwright end-to-end check (or all nine CI suites via `pnpm --dir tools/ts test:e2e`):

```sh
pnpm --dir tools/ts install --frozen-lockfile --ignore-scripts
node tools/ts/e2e/check_admin_console.ts target/debug/rusty-tak
```

See the [browser map guide](tools/browser-map/README.md), [CLI guide](docs/local-cli.md), and [CI overview](docs/ci.md) for additional verification details.

## Synthetic-Data-Only Policy

All bug reports, pull requests, screenshots, test fixtures, logs, and protocol captures **must use synthetic data only**:

- Never commit or post real certificates, private keys, enrollment tokens, passwords, device serial numbers, or personal host paths.
- Never include real operational coordinates, callsigns, or live network captures.
- Use disposable loopback servers, synthetic coordinates, and generated test fixtures.

## Reporting Bugs and Security Issues

- Use the [issue templates](.github/ISSUE_TEMPLATE/config.yml) for bug reports and feature requests. Include the Rusty TAK commit/version, TAK client version (for example, ATAK-CIV `5.5.1.8`), and minimal synthetic reproduction steps.
- For security vulnerabilities, **do not open a public issue** — follow [SECURITY.md](SECURITY.md).

## Licensing

Rusty TAK is dual-licensed under `MIT OR Apache-2.0` ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)). Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Rusty TAK is dual-licensed as `MIT OR Apache-2.0`, without any additional terms or conditions.
