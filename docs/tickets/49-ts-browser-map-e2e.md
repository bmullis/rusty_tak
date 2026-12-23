# RT-49 · TypeScript browser-map Playwright E2E suites and CI switchover

Deliver Wave 2 of the Zero-Python Migration Plan by porting all twelve browser-map Playwright E2E and walkthrough scripts (`check_isolation.py`, `check_admin_console.py`, `check_cop.py`, `check_geofences.py`, `check_mbtiles.py`, `check_sse.py`, `check_toc_wave3.py`, `check_toc_wave4.py`, `check_watchlist.py`, `shared_objects.py`, `shared_points.py`, and `team_overview.py`) onto [`tools/ts/lib/map_harness.ts`](../../tools/ts/lib/map_harness.ts) and [`tools/browser-map/ui_contracts.ts`](../../tools/browser-map/ui_contracts.ts), deleting the replaced Python scripts, and switching the CI E2E job in [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) to execute the TypeScript Playwright suite natively on Node 24.

**Owner label** `ready-for-agent`
**Blocked by** [RT-48](48-ts-harness-and-preview.md)
**External prerequisite** None for automated verification; CI runners install Playwright Chromium via `pnpm --dir tools/ts exec playwright install --with-deps chromium`.

## Acceptance

- [ ] Port all nine `check_*.py` map E2E scenarios (`check_isolation`, `check_admin_console`, `check_cop`, `check_geofences`, `check_mbtiles`, `check_sse`, `check_toc_wave3`, `check_toc_wave4`, `check_watchlist`) to strict TypeScript under `tools/ts/` over `MapHarness` and `ui_contracts.ts`, preserving every desktop (`1280×800`), handheld (`390×844`), mTLS isolation, console/pageerror, and layout assertion.
- [ ] Port `shared_objects.py`, `shared_points.py`, and `team_overview.py` to strict TypeScript under `tools/ts/` and remove all twelve replaced Python files from `tools/browser-map/`.
- [ ] Update [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) so the browser-map E2E suite runs via Node 24 + `tools/ts/` Playwright without Python Playwright dependencies.
- [ ] Verify all ported TypeScript E2E suites pass locally against the compiled server binary with 0 console errors, 0 page errors, and 0 horizontal overflow, and verify `pnpm --dir tools/ts typecheck && pnpm --dir tools/ts test` and remaining Python lint/type checks stay green.
