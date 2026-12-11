# Repository CI

[CI](workflows/ci.yml) runs for pull requests targeting `main` and pushes to
`main`. Both jobs use Ubuntu 24.04, `contents: read`, and checkout without
persisted credentials. They need no repository secrets, external TAK servers,
or QA devices. New runs cancel older runs for the same PR or branch.

The Rust job loads `rust-toolchain.toml` through rustup and runs formatting,
locked tests, and locked Clippy across all targets with warnings denied. The
integration job builds the server with the same pinned toolchain, installs
Node 24 and pnpm 12.5.1, and builds the frontend from its frozen lockfile with
dependency lifecycle scripts disabled. Python 3.12 matches Ubuntu 24.04;
the MCP client is pinned to 1.26.0.

The integration checks use the existing temporary-directory fixtures, generated
TLS credentials, synthetic tracks, and dynamically allocated loopback ports:

```sh
cargo fmt --all --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
(cd tools/browser-map && pnpm install --frozen-lockfile --ignore-scripts && pnpm build)
python -m pip install 'mcp==1.26.0'
python tools/browser-map/check_isolation.py target/debug/rusty-tak
python tools/browser-map/check_cli.py
```

Use an isolated Python environment when reproducing the commands locally.
The HTTPS check verifies compiled assets, mTLS, directional channel isolation,
UID reuse, grant revocation/reassignment, and restart behavior. It does not
launch a graphical browser. The CLI/MCP check verifies start/status, marker
updates across both interfaces, shutdown authorization, and fixture cleanup.
The CLI intentionally rebuilds the frontend and server as part of its normal
startup path. Job timeouts are 15 minutes for Rust and 20 for integration.

## Validation before publication

On 2026-12-11, equivalent commands passed on Apple silicon macOS and in a
fresh Ubuntu 24.04 ARM64 container with Rust 1.94.1, Python 3.12.3, OpenSSL
3.0.13, Node 24.21.0, pnpm 12.5.1, and MCP 1.26.0. The Linux Rust suite
reported 60 passed, zero failed, and one existing ignored test requiring
external pinned signed APKs (`RT28D_FIXTURES`). Formatting,
strict Clippy, server build, frozen frontend build, HTTPS isolation, and
CLI/MCP passed; CLI/MCP also passed a second Linux run. No fixture adjustment
or alternate runner was required. Vite reports its existing large-chunk warning.

Actionlint 1.7.11 passed. Every action SHA was verified against its official
repository's release tag with `git ls-remote`:

| Action | Release | Commit |
| --- | --- | --- |
| [actions/checkout](https://github.com/actions/checkout/tree/v6.1.0) | v6.1.0 | `d23441a48e516b6c34aea4fa41551a30e30af803` |
| [actions/setup-node](https://github.com/actions/setup-node/tree/v6.5.0) | v6.5.0 | `249970729cb0ef3589644e2896645e5dc5ba9c38` |
| [actions/setup-python](https://github.com/actions/setup-python/tree/v6.3.0) | v6.3.0 | `ece7cb06caefa5fff74198d8649806c4678c61a1` |

The GitHub-hosted Ubuntu x64 runner and action orchestration still need their
first published run. Local container checks establish Linux compatibility,
not a hosted-run result. No push, PR, repository settings, or branch-protection
changes are part of this implementation.
