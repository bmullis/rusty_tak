# RT-51 · Native Rust `rusty-tak state backup/restore` and TypeScript ops tooling

Deliver Wave 4 of the Zero-Python Migration Plan by replacing `tools/state_backup.py` and `tools/test_state_backup.py` with native Rust `rusty-tak state backup` and `rusty-tak state restore` subcommands backed by Rust integration tests, and porting `tools/release_rehearsal.py` and `tools/container/check_container.py` to strict Node 24 TypeScript under [`tools/ts/`](../../tools/ts/).

**Owner label** `ready-for-agent`
**Blocked by** [RT-48](48-ts-harness-and-preview.md)
**External prerequisite** Docker / OrbStack runtime for executing `check_container.ts` locally.

## Acceptance

- [ ] Implement native `rusty-tak state backup` and `rusty-tak state restore` CLI subcommands covering all managed SQLite stores (devices, points, packages, profiles, plugins, history, videos, emergencies, geofences) with atomic SQLite backup API snapshots, manifest checksums, and Rust integration tests, then remove `tools/state_backup.py` and `tools/test_state_backup.py`.
- [ ] Port `tools/release_rehearsal.py` and `tools/container/check_container.py` to strict TypeScript under `tools/ts/` and remove the Python originals.
- [ ] Update [`docs/deployment.md`](../deployment.md), [`docs/track-history.md`](../track-history.md), [`docs/video-feeds.md`](../video-feeds.md), [`docs/emergencies.md`](../emergencies.md), and [`docs/geofences.md`](../geofences.md) to document `rusty-tak state backup/restore` and the TypeScript ops commands.
- [ ] Verify `cargo fmt --all --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `pnpm --dir tools/ts typecheck && pnpm --dir tools/ts test`, and local release/container smoke checks pass cleanly.
