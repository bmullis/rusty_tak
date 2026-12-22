# RT-46 · Admin MVU deepening, `MapViewport` adapter, and TypeScript CI

Deliver Wave 3 of the architecture-deepening track in [`tools/browser-map/`](../../tools/browser-map/) by deepening [`admin.ts`](../../tools/browser-map/admin.ts) behind a single dispatch seam, encapsulating the ~35 mutable MapLibre globals in [`main.ts`](../../tools/browser-map/main.ts) inside a declarative `MapViewport` adapter, enabling strict TypeScript checking over test files, adding Node unit tests for real MVU state transitions, and gating TypeScript typecheck and unit tests explicitly in [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml)—with zero new npm dependencies.

**Owner label** `ready-for-agent`
**Blocked by** None
**External prerequisite** None for automated verification; live Pixel 9 ATAK-CIV `5.5.1.8` QA is owned by the coordinator.

## Acceptance

- [ ] Deepen [`tools/browser-map/admin.ts`](../../tools/browser-map/admin.ts) by moving `AdminMessage` and `adminUpdate` into `admin.ts` behind a single dispatch seam (`dispatch: (msg: AdminMessage) => M` or equivalent single-function interface), collapsing the 59-callback `AdminActions<M>` interface to 1 and improving locality so new admin interactions do not require pass-through wiring in [`tools/browser-map/main.ts`](../../tools/browser-map/main.ts).
- [ ] Encapsulate the ~35 mutable MapLibre GL globals, sources, layers, markers, popups, and basemap-switching state in [`tools/browser-map/main.ts`](../../tools/browser-map/main.ts) behind a `MapViewport` adapter with a declarative `sync(projection)` interface (plus lifecycle mount/unmount and pointer-event subscription hooks), preserving offline `.mbtiles` / dark topo basemaps, pin placement accuracy, heading indicators, breadcrumb trails, range rings, geofence polygons, and TOC anchor markers.
- [ ] Remove `"exclude": ["*.test.ts"]` from [`tools/browser-map/tsconfig.json`](../../tools/browser-map/tsconfig.json) so `tsc --noEmit` typechecks all test files under the same strict compiler settings (`strict`, `exactOptionalPropertyTypes`) as production modules.
- [ ] Add Node unit tests alongside [`tools/browser-map/cop.test.ts`](../../tools/browser-map/cop.test.ts) exercising real `adminUpdate` MVU state transitions (section navigation, draft/confirm flows, bulk selection, audit filters, and error/unconfigured handling) and `MapViewport` projection/diffing logic without requiring a live browser.
- [ ] Add an explicit TypeScript typecheck and Node unit tests step/job in [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) using the existing frozen toolchain (`pnpm install --frozen-lockfile --ignore-scripts`, `tsc --noEmit`, and `node --test`) with zero new npm dependencies, keeping all GitHub Actions SHA-pinned.
- [ ] Verify the built frontend (`pnpm build`), Node unit tests, and Playwright Chrome E2E suites (`check_admin_console.py`, `check_cop.py`, `check_sse.py`, `check_watchlist.py`, `check_geofences.py`) pass across desktop (`1280×800`) and handheld (`390×844`) viewports with 0 console errors and 0 horizontal overflow.
