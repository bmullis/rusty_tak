# RT-50 · TypeScript `./tak` CLI, `tak_mcp` server, `check_cli`, and CI Python removal

Deliver Wave 3 of the Zero-Python Migration Plan by porting `./tak` (`tools/browser-map/tak_cli.py`), the stdio MCP server (`tools/browser-map/tak_mcp.py`), and `tools/browser-map/check_cli.py` to strict Node 24 TypeScript under [`tools/ts/`](../../tools/ts/), removing `tools/browser-map/local_map.py`, `tools/browser-map/demo.py`, and all remaining Python scripts from `tools/browser-map/`, updating Orca MCP and local CLI documentation, and removing Python setup, linting, and integration dependencies from [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml).

**Owner label** `ready-for-agent`
**Blocked by** [RT-49](49-ts-browser-map-e2e.md)
**External prerequisite** None for automated verification.

## Acceptance

- [ ] Port `tak_cli.py`, `tak_mcp.py`, and `check_cli.py` to strict Node 24 TypeScript under `tools/ts/` using shared `MapHarness` / `ui_contracts.ts` primitives and update `./tak` to invoke the TypeScript entrypoint directly.
- [ ] Remove all remaining Python scripts from `tools/browser-map/` (`tak_cli.py`, `tak_mcp.py`, `check_cli.py`, `local_map.py`, `demo.py`) and update [`docs/local-cli.md`](../local-cli.md) and Orca MCP wiring documentation.
- [ ] Remove the `python` job and Python installation steps from [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml), running the TypeScript `check_cli` integration check in the `integration` job instead.
- [ ] Verify the `./tak` lifecycle, stdio MCP round-trip (`tak_up`, `tak_status`, `tak_send`, `tak_doctor`, `tak_down`), `check_cli`, and full `tools/ts/` typecheck/unit/E2E suites pass locally with zero Python dependency in CI.
