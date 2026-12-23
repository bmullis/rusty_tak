# RT-51 · Native Rust `rusty-tak state backup/restore` and TypeScript ops tooling

Deliver Wave 4 of the Zero-Python Migration Plan by replacing `tools/state_backup.py` and `tools/test_state_backup.py` with native Rust `rusty-tak state backup` and `rusty-tak state restore` subcommands backed by Rust integration tests, and porting `tools/release_rehearsal.py` and `tools/container/check_container.py` to strict Node 24 TypeScript under [`tools/ts/`](../../tools/ts/).

**Owner label** `ready-for-agent`
**Blocked by** [RT-48](48-ts-harness-and-preview.md)
**External prerequisite** Docker / OrbStack runtime for executing `check_container.ts` locally.

## Acceptance

- [x] Implement native `rusty-tak state backup` and `rusty-tak state restore` CLI subcommands covering all managed SQLite stores (devices, points, packages, profiles, plugins, history, videos, emergencies, geofences) with atomic SQLite backup API snapshots, manifest checksums, and Rust integration tests, then remove `tools/state_backup.py` and `tools/test_state_backup.py`.
- [x] Port `tools/release_rehearsal.py` and `tools/container/check_container.py` to strict TypeScript under `tools/ts/` and remove the Python originals.
- [x] Update [`docs/deployment.md`](../deployment.md), [`docs/track-history.md`](../track-history.md), [`docs/video-feeds.md`](../video-feeds.md), [`docs/emergencies.md`](../emergencies.md), and [`docs/geofences.md`](../geofences.md) (plus [`docs/state-recovery.md`](../state-recovery.md) and [`docs/local-release.md`](../local-release.md)) to document `rusty-tak state backup/restore` and the TypeScript ops commands.
- [x] Verify `cargo fmt --all --check`, `cargo clippy --locked --all-targets -- -D warnings`, `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps --locked`, `cargo test --locked`, `pnpm --dir tools/ts typecheck && pnpm --dir tools/ts test`, and local release/container smoke checks pass cleanly.

## Verification

- Implemented [`src/state_backup.rs`](../../src/state_backup.rs) (wired into [`src/main.rs`](../../src/main.rs) and [`src/lib.rs`](../../src/lib.rs), enabling `rusqlite`'s zero-dependency `backup` feature in [`Cargo.toml`](../../Cargo.toml)) with `--writers-stopped` gate, exclusive `0700` directory and `0600` file creation, SQLite Backup API snapshots across all 9 managed SQLite stores (`devices`, `packages`, `profiles`, `points`, `plugins`, `history`, `videos`, `emergencies`, `geofences`), `PRAGMA integrity_check` before and after transfer, SHA-256 + byte-size `manifest.json` (`version: 1`), `sync_all()` on files/directories, atomic `COMPLETE` (`rusty-tak-state-v1\n`) publication, symlink/path-traversal/unknown-store rejection, and sanitized `audit_v1` (`actor=local_cli`, zero host paths).
- Added [`tests/state_backup.rs`](../../tests/state_backup.rs) (8 tests, including real `SIGKILL` subprocess interruption) and migrated [`tests/missions.rs`](../../tests/missions.rs) off Python onto native `rusty-tak state backup/restore` and native Rust SQLite logical dump comparison; removed `tools/state_backup.py` and `tools/test_state_backup.py`.
- Ported [`tools/ts/release_rehearsal.ts`](../../tools/ts/release_rehearsal.ts) (with `effect@4.2.1` `Schema` manifest & `Cargo.lock` validation and `cargo test --release --locked --offline --test state_backup`), [`tools/ts/check_container.ts`](../../tools/ts/check_container.ts) (reusing `CotConnection`, `HttpResult`, `opensslCommand`, and `await using` container/image/tempdir teardown), and [`tools/ts/lib/ops_tools.test.ts`](../../tools/ts/lib/ops_tools.test.ts); removed `tools/release_rehearsal.py` and `tools/container/check_container.py`.
- Verified `cargo fmt --all --check`, `cargo clippy --locked --all-targets -- -D warnings`, `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps --locked`, `cargo test --locked` (181 passed, 0 failed, 1 ignored, including 8/8 `tests/state_backup.rs` and 2/2 `tests/missions.rs`), `pnpm --dir tools/ts install --frozen-lockfile --ignore-scripts && pnpm --dir tools/ts typecheck && pnpm --dir tools/ts test` (21/21 passed), `node tools/ts/release_rehearsal.ts --help`, and live Docker/OrbStack `node tools/ts/check_container.ts` (`ALL CONTAINER SMOKE CHECKS PASSED`).
