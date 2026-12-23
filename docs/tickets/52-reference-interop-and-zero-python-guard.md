# RT-52 · TypeScript reference interop tooling, evidence cleanup, and zero-Python CI guard

Deliver Wave 5 (final wave) of the Zero-Python Migration Plan by porting the remaining reference interoperability helpers under `tools/reference/` to strict Node 24 TypeScript under [`tools/ts/`](../../tools/ts/), removing historical Python scripts under `docs/evidence/**/*.py` (preserving Markdown evidence reports and fixtures), and adding a zero-Python CI guard in [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) so no `.py` files can be reintroduced into the repository.

**Owner label** `ready-for-agent`
**Blocked by** [RT-50](50-ts-tak-cli-mcp-and-ci-python-removal.md), [RT-51](51-rust-state-backup-and-ts-ops.md)
**External prerequisite** None for automated CI checks; optional local reference server / ATAK device for live interop re-verification.

## Acceptance

- [x] Port active `tools/reference/` interop scripts to strict Node 24 TypeScript under `tools/ts/` and remove all Python files from `tools/reference/`.
- [x] Remove historical `docs/evidence/**/*.py` scripts while keeping every Markdown evidence report, fixture JSON, and image artifact intact and updating any broken links.
- [x] Add a zero-Python CI check in [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) that fails if `git ls-files '*.py'` returns any tracked Python file.
- [x] Verify `git ls-files '*.py'` is empty and full Rust, `tools/browser-map`, `tools/ts`, and E2E CI checks pass with zero Python files remaining in the repository.

## Verification

- Ported all 22 `tools/reference/**/*.py` scripts to strict Node 24 TypeScript under [`tools/ts/reference/`](../../tools/ts/reference/) with shared mTLS/HTTPS/CoT/TAK Protocol v1/ZIP helpers in [`tools/ts/reference/lib.ts`](../../tools/ts/reference/lib.ts), updated [`tools/ts/tsconfig.json`](../../tools/ts/tsconfig.json) to include `reference/**/*.ts`, updated [`tools/reference/compare_exchange.sh`](../../tools/reference/compare_exchange.sh) and [`tools/reference/README.md`](../../tools/reference/README.md), added unit tests in [`tools/ts/lib/reference_tools.test.ts`](../../tools/ts/lib/reference_tools.test.ts) (byte-for-byte TAK v1 golden fixture match against `tests/fixtures/rt28a-event.pb`, XML/comparison/ZIP/APK/CoreConfig/Schema checks, and `--help` smoke tests across all 22 scripts), and deleted all 22 `tools/reference/**/*.py` files plus `tools/reference/requirements.txt` (preserving non-Python fixtures).
- Removed all 23 historical `docs/evidence/**/*.py` scripts while preserving every Markdown evidence report, fixture JSON/XML, log, and PNG artifact, and updated all 23 relative Markdown links across 15 evidence docs (0 broken relative links across `README.md`, `docs/`, and `tools/`).
- Added the `Enforce zero tracked Python files` guard (`git ls-files '*.py'`) in [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) (all actions 40-char SHA-pinned) and stabilized `assertCopMarkerGeometry` in [`tools/ts/e2e/check_cop.ts`](../../tools/ts/e2e/check_cop.ts) to sample `ALPHA-INF`, `RALLY-NORTH`, and all 5 track bounding rects atomically in one `page.evaluate(...)` frame.
- Verified with zero new dependencies in `tools/ts/package.json`, `tools/browser-map/package.json`, or `Cargo.toml`:
  - `test -z "$(git ls-files '*.py')"` (0 tracked `.py` files).
  - `pnpm --dir tools/ts install --frozen-lockfile --ignore-scripts && pnpm --dir tools/ts typecheck && pnpm --dir tools/ts test` (50/50 tests passed across 17 suites).
  - `pnpm --dir tools/browser-map install --frozen-lockfile --ignore-scripts && pnpm --dir tools/browser-map typecheck && pnpm --dir tools/browser-map test && pnpm --dir tools/browser-map build` (35/35 tests passed, build clean).
  - `cargo fmt --all --check && cargo build --locked && cargo test --locked --lib` (59/59 passed).
  - `node tools/ts/check_cli.ts` (`CLI and MCP start, status, marker update, shutdown denial and cleanup passed.`), `node tools/ts/e2e/check_cop.ts target/debug/rusty-tak` (passed, 0 console errors), `node tools/ts/reference/smoke_test.ts` (4/4 mTLS smoke cases passed), `node tools/ts/reference/rt28a/golden.ts` (exact hex match), `node tools/ts/reference/rt27_probe.ts target/debug/rusty-tak` (exit 0, all 25 federation cases passed with clean exits), and `sh -n tools/reference/compare_exchange.sh && sh tools/reference/compare_exchange.sh --help` (exit 0).
