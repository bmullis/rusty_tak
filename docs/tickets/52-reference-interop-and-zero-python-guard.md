# RT-52 · TypeScript reference interop tooling, evidence cleanup, and zero-Python CI guard

Deliver Wave 5 (final wave) of the Zero-Python Migration Plan by porting the remaining reference interoperability helpers under `tools/reference/` to strict Node 24 TypeScript under [`tools/ts/`](../../tools/ts/), removing historical Python scripts under `docs/evidence/**/*.py` (preserving Markdown evidence reports and fixtures), and adding a zero-Python CI guard in [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) so no `.py` files can be reintroduced into the repository.

**Owner label** `ready-for-agent`
**Blocked by** [RT-50](50-ts-tak-cli-mcp-and-ci-python-removal.md), [RT-51](51-rust-state-backup-and-ts-ops.md)
**External prerequisite** None for automated CI checks; optional local reference server / ATAK device for live interop re-verification.

## Acceptance

- [ ] Port active `tools/reference/` interop scripts to strict Node 24 TypeScript under `tools/ts/` and remove all Python files from `tools/reference/`.
- [ ] Remove historical `docs/evidence/**/*.py` scripts while keeping every Markdown evidence report, fixture JSON, and image artifact intact and updating any broken links.
- [ ] Add a zero-Python CI check in [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) that fails if `git ls-files '*.py'` returns any tracked Python file.
- [ ] Verify `git ls-files '*.py'` is empty and full Rust, `tools/browser-map`, `tools/ts`, and E2E CI checks pass with zero Python files remaining in the repository.
