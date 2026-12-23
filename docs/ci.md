# Repository CI

[CI](../.github/workflows/ci.yml) runs for pull requests targeting `main` and pushes to
`main`. Both jobs use Ubuntu 24.04, `contents: read`, and checkout without
persisted credentials. They need no repository secrets, external TAK servers,
or QA devices. New runs cancel older runs for the same PR or branch.

The Rust job loads `rust-toolchain.toml` through rustup and runs formatting,
locked tests, and locked Clippy across all targets with warnings denied. The
TypeScript job installs Node 24 and pnpm 12.5.1 and runs `tsc --noEmit` and
Node unit tests across `tools/browser-map` and `tools/ts`. The integration job
builds the server with the same pinned toolchain, installs Node 24 and
pnpm 12.5.1, builds the frontend from its frozen lockfile with dependency
lifecycle scripts disabled, and runs the TypeScript CLI/MCP check and headless
Chromium Playwright E2E suite with zero Python dependencies.

The integration checks use the existing temporary-directory fixtures, generated
TLS credentials, synthetic tracks, and dynamically allocated loopback ports:

```sh
cargo fmt --all --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
(cd tools/browser-map && pnpm install --frozen-lockfile --ignore-scripts && pnpm typecheck && pnpm test && pnpm build)
(cd tools/ts && pnpm install --frozen-lockfile --ignore-scripts && pnpm typecheck && pnpm test)
node tools/ts/check_cli.ts
pnpm --dir tools/ts test:e2e
```

The HTTPS check verifies compiled assets, mTLS, directional channel isolation,
UID reuse, grant revocation/reassignment, and restart behavior. The CLI/MCP
check verifies start/status, marker updates across both interfaces, shutdown
authorization, and fixture cleanup. The CLI intentionally rebuilds the frontend
and server as part of its normal startup path. Job timeouts are 15 minutes for
Rust, 10 minutes for TypeScript, and 25 minutes for integration.

## Local validation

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

See the pull request’s **Checks** tab for results from GitHub’s hosted runner.

## Directional-channel test synchronization

The first [hosted run](https://github.com/bmullis/rusty_tak/actions/runs/48783109938)
passed integration but failed the directional-channel test waiting for an
accepted-event notification. Inspection found that `audit.open()` in
`src/relay.rs` precedes insertion into the relay's peer map. Counting six
session-open messages and sleeping 50 ms therefore did not establish that
all six recipients were registered.

`tests/device_access.rs` now waits for each session's local heartbeat echo
before publishing channel traffic. The echo traverses the registered session's
writer, works without channel grants, and cannot leak to other sessions. Its
accepted-event notification is consumed before asserting data-frame acceptance.
The fresh duplicate created after grant removal uses the same barrier. Data
writes are explicitly flushed before waiting on server notifications, so a
successful buffered write alone is not treated as transmission completion.
All existing routing, denial, duplicate-session, revocation, and restart
assertions and their timeouts remain in place; no retries were added.

Validation on 2026-12-11 used Rust 1.94.1 on Apple silicon macOS and Ubuntu
24.04 ARM64:

- The original test passed 12 runs on each platform, with four processes in
  parallel. The exact hosted accepted-event timeout was not reproduced.
- A temporary 250 ms sleep immediately after `audit.open()` made the original
  test fail its expected-delivery read on both platforms. With the heartbeat
  barrier, the same delayed-registration probe passed. The injected sleep was
  removed; production code is unchanged.
- The revised test passed 12 runs on each platform with four processes in
  parallel. Full `cargo test --locked`, `cargo fmt --all --check`, and
  `cargo clippy --locked --all-targets -- -D warnings` passed on both platforms.

The targeted command is:

```sh
cargo test --locked --test device_access \
  directional_channels_persist_and_live_changes_cover_duplicate_sessions -- --exact
```

The probe establishes a real registration race, but its expected-delivery
failure differs from the hosted accepted-event timeout. A new hosted run is
still needed to determine whether this synchronization fix resolves that
failure as well.

## Hosted device-store fixtures

On PR #4 the directional-channel test timed out on sender 0 immediately after
removing channel grants. The server audit recorded all six watchers closing
their sessions during the update, including devices whose grants were untouched.
The device store treats an unavailable authorization read as a reason to close
the session. SQLite reads have a 100 ms lock budget, so a slow write commit can
interrupt this routing test on a hosted disk. The audit records the closure
reason collectively and does not identify a specific SQLite error.
[Hosted diagnostic run](https://github.com/bmullis/rusty_tak/actions/runs/48810363459).

The Ubuntu Rust job sets `DEVICE_TEST_TMPDIR=/dev/shm` for disposable
device-access fixtures. Each test still creates its own on-disk-format SQLite
database and exercises the server and CLI in separate processes. Local runs
default to the system temporary directory. The store-removal test continues
to exercise fail-closed behavior.
