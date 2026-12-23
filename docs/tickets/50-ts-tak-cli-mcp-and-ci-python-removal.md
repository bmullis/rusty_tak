# RT-50 · TypeScript `./tak` CLI, `tak_mcp` server, `check_cli`, and CI Python removal

Deliver Wave 3 of the Zero-Python Migration Plan by porting `./tak` (`tools/browser-map/tak_cli.py`), the stdio MCP server (`tools/browser-map/tak_mcp.py`), and `tools/browser-map/check_cli.py` to strict Node 24 TypeScript under [`tools/ts/`](../../tools/ts/), removing `tools/browser-map/local_map.py`, `tools/browser-map/demo.py`, and all remaining Python scripts from `tools/browser-map/`, updating Orca MCP and local CLI documentation, and removing Python setup, linting, and integration dependencies from [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml).

**Owner label** `ready-for-agent`
**Blocked by** [RT-49](49-ts-browser-map-e2e.md)
**External prerequisite** None for automated verification.

## Acceptance

- [x] Port `tak_cli.py`, `tak_mcp.py`, and `check_cli.py` to strict Node 24 TypeScript under `tools/ts/` using shared `MapHarness` / `ui_contracts.ts` primitives and update `./tak` to invoke the TypeScript entrypoint directly.
- [x] Remove all remaining Python scripts from `tools/browser-map/` (`tak_cli.py`, `tak_mcp.py`, `check_cli.py`, `local_map.py`, `demo.py`) and update [`docs/local-cli.md`](../local-cli.md) and Orca MCP wiring documentation.
- [x] Remove the `python` job and Python installation steps from [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml), running the TypeScript `check_cli` integration check in the `integration` job instead.
- [x] Verify the `./tak` lifecycle, stdio MCP round-trip (`tak_up`, `tak_status`, `tak_send`, `tak_doctor`, `tak_down`), `check_cli`, and full `tools/ts/` typecheck/unit/E2E suites pass locally with zero Python dependency in CI.

## Summary & Verification

- Ported `./tak` CLI to [`tools/ts/tak_cli.ts`](../../tools/ts/tak_cli.ts), stdio MCP server to [`tools/ts/tak_mcp.ts`](../../tools/ts/tak_mcp.ts), and CLI+MCP integration suite to [`tools/ts/check_cli.ts`](../../tools/ts/check_cli.ts) (`pnpm --dir tools/ts check:cli`), reusing [`tools/ts/demo.ts`](../../tools/ts/demo.ts) (extended with bearer-authenticated `/__tak/status` & `/__tak/down` control endpoints), [`tools/ts/lib/map_harness.ts`](../../tools/ts/lib/map_harness.ts), and [`tools/browser-map/ui_contracts.ts`](../../tools/browser-map/ui_contracts.ts) with `effect@4.2.1` `Schema` validation and `await using` cleanup.
- Rewrote root [`./tak`](../../tak) as a `#!/usr/bin/env node` launcher invoking `tools/ts/tak_cli.ts` directly so Orca MCP wiring (`"command": "/abs/path/to/rusty_tak/tak", "args": ["mcp"]`) works with zero Python dependencies.
- Added unit tests in [`tools/ts/lib/tak_mcp.test.ts`](../../tools/ts/lib/tak_mcp.test.ts) covering JSON-RPC 2.0 framing/error codes (`-32700`, `-32600`, `-32601`, `-32602`, `-32002`), protocol version negotiation (`2025-11-25`, `2025-06-18`, `2025-03-26`, `2024-11-05`), strict `Schema` argument validation, sequential stdio pipelining, CLI parsing, `0700` workspace ownership checks, and atomic advisory file locking with stale-PID recovery.
- Deleted all five remaining Python files from `tools/browser-map/` (`tak_cli.py`, `tak_mcp.py`, `check_cli.py`, `local_map.py`, `demo.py`), removed the `python` job and all Python/`pip`/`mcp` steps from [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) (all remaining actions 40-char SHA-pinned), added `/tools/ts` to [`.github/dependabot.yml`](../../.github/dependabot.yml), and updated active documentation.
- Observed local verification:
  - `pnpm --dir tools/browser-map install --frozen-lockfile --ignore-scripts && pnpm --dir tools/browser-map typecheck && pnpm --dir tools/browser-map test && pnpm --dir tools/browser-map build`: 35/35 unit tests passed, Vite build succeeded.
  - `pnpm --dir tools/ts install --frozen-lockfile --ignore-scripts && pnpm --dir tools/ts typecheck && pnpm --dir tools/ts test`: 37/37 unit tests passed, `tsc --noEmit` clean.
  - `cargo build --locked`: succeeded.
  - `./tak doctor` and `./tak --json doctor`: `ready: true`, `node_supported: true`, `pnpm_supported: true` (Cargo, Node 24, pnpm 12, OpenSSL 3; zero Python check).
  - `node tools/ts/check_cli.ts` (`pnpm --dir tools/ts check:cli`): `CLI and MCP start, status, marker update, shutdown denial and cleanup passed.`
  - `pnpm --dir tools/ts test:e2e`: `All 9 browser-map E2E suites passed.`
  - `tools/browser-map/*.py`: zero files; `.github/workflows/ci.yml`: zero references to `python`, `pip`, `ruff`, or `mypy`.
