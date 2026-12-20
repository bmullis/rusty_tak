# Expand the browser map and admin console for TOC command and large-exercise operations

[ADR-0001](0001-browser-map-workspace.md) established the single-canvas browser map workspace and [ADR-0002](0002-operator-admin-console.md) integrated the Operator Admin Console as `Map | Admin` inside the `@effect/ui` browser application. As Rusty TAK scales from small team smoke tests to Tactical Operations Center (TOC) watch floors and multi-unit exercises, the browser workspace must serve two distinct operational roles without cluttering either surface or weakening Rusty TAK's mutual-TLS and directional-channel security model.

## Dual-persona design model

The browser application separates day-to-day tactical command from server administration while sharing one authenticated transport, one low-light [design system](../browser-map-design-system.md), and one fail-closed authorization boundary:

| Persona | Primary surface | Operational focus |
| --- | --- | --- |
| **TOC Leadership (Battle Captain, S2/S3, Commander)** | `Map` workspace | Zero-clutter, low-light Common Operating Picture (COP) with TAK affiliation symbology, WGS84 MGRS coordinates, live Zulu DTG clock, tactical distance/bearing ruler, live breadcrumb trails and AAR timeline playback, concentric range rings, channel GeoChat, Big Board wall-display mode, and an authorized video feed drawer. |
| **S6 / Exercise Server Administrator** | `Admin` console | Fleet scale and exercise readiness: live mTLS session visibility and targeted force-disconnect, multi-select bulk device grant/status actions, channel templates and batch enrollment with one-time manifests and ATAK trust/enrollment ZIP packages, certificate and enrollment expiry radar, federation/ingest health telemetry, and shift-handover audit export. |

## Zero-dependency tactical symbology seam

TOC operators rely on immediate visual recognition of CoT affiliation and domain, yet bundling a heavy third-party military-symbol runtime in Wave 1 would inflate the frontend and couple map rendering to an external dependency.

Instead, Rusty TAK introduces a clean, pluggable renderer seam in the browser map frontend:

```ts
renderCotSymbol(cotType: string, options?: CotSymbolOptions): string // crisp inline SVG
```

- **Wave 1 (`RT-36`) implementation**: Shipped a zero-dependency TypeScript/SVG fallback renderer (`defaultCotSymbolRenderer`) mapping standard CoT affiliation prefixes (`a-f-*` Friendly, `a-h-*` Hostile, `a-n-*` Neutral, `a-u-*` Unknown) and primary domain cues (air, ground, sea, unit) to accessible TAK affiliation shapes and low-light colors, while preserving Spot Map shared points and emergency markers cleanly.
- **MIL-STD-2525D/E integration (`@mil-std-icons/core@0.1.0`)**: Wired `@mil-std-icons/core@0.1.0` as the active default `CotSymbolRenderer` via `setCotSymbolRenderer(milStdCotSymbolRenderer)` in `tools/browser-map/cot_symbol.ts` using its `low-light` theme and modular TAK CoT domain symbol sets (`@mil-std-icons/core/sets/*`). SVG elements are built strictly through safe DOM construction (`document.createElementNS`, zero `innerHTML`), emit accessible MIL-STD-2525 descriptions, and fall back to `defaultCotSymbolRenderer` for unmapped or non-standard CoT types without changing map state, filters, or marker lifecycle.

## Preserved Field Atlas and security invariants

Every wave in this roadmap preserves the established workspace and server contracts:

- **Field Atlas low-light UI**: `@effect/ui` components, square-corner surfaces and controls from [tokens.css](../../tools/browser-map/tokens.css), accessible contrast ratios, tabular numerals for timestamps/counts/coordinates, `44 px` minimum handheld targets, and visible keyboard focus rings.
- **Mandatory mTLS and directional channels**: Every browser map and admin request authenticates over mTLS. Read views strictly filter by the caller's current `receive` (`OUT`) grants; write actions (shared objects, GeoChat) require a `send` (`IN`) grant on the target channel; admin routes require an active CLI-granted `admin_roles` entry. Missing or corrupt stores fail closed.
- **Mutation and transport hardening**: All `/map/api/admin/*` and browser-map write endpoints enforce same-origin `Origin`, `Content-Type: application/json`, strict unknown-field rejection, `Cache-Control: no-store`, and the workspace Content Security Policy (CSP). Destructive or disruptive admin actions keep explicit inline confirmation and self-lockout/self-disconnect safeguards.
- **Sanitized auditing and ring-buffer hygiene**: Every access check and mutation emits sanitized `audit_v1` records without logging secrets, PEM certificates, bearer tokens, or raw CoT payloads. Periodic read-only admin health and telemetry polls log to stderr only without re-buffering so the 500-entry in-memory audit ring is never evicted by background console refreshes.
- **Zero cross-channel or unauthenticated leakage**: Optional stores (`--history-store`, `--video-store`, `--emergency-store`, missions, packages, profiles, plugins) expose clean unconfigured states (`configured: false`) when omitted and never leak metadata across channels.

## Staged delivery roadmap

1. **Wave 1 — [RT-36 · TOC Tactical COP essentials](../tickets/36-toc-tactical-cop-essentials.md)**: Pluggable zero-dependency `renderCotSymbol()` affiliation symbology seam, Tracks rail COP filters (Channel, Affiliation, Freshness) with affiliation/overdue summary counts, pure-TS WGS84 → MGRS coordinate readout (HUD + Inspector + click-to-copy), live Zulu DTG clock, tactical distance/bearing ruler (meters/km/nm, degrees and 6400 NATO mils), and TOC Big Board wall-display mode.
2. **Wave 2 — [RT-37 · S6 exercise admin operations](../tickets/37-s6-exercise-admin-operations.md)**: Live mTLS Sessions view with targeted single-session force-disconnect, multi-select bulk device grant and status actions in atomic SQLite transactions, channel templates and batch enrollment with downloadable one-time JSON/CSV manifests and ATAK trust/enrollment ZIP data packages, 24 h / 7 d certificate and enrollment expiry radar, and authenticated Audit Log export (`jsonl` / `csv`).
3. **Wave 3 — [RT-38 · TOC command & AAR playback](../tickets/38-toc-trails-playback-and-geochat.md)**: Channel-scoped live breadcrumb trails (`Off / 15m / 1h / 4h`), Exercise / AAR timeline scrubber playback mode (`Play / Pause`, `1x / 2x / 10x`, Zulu playback timestamp, instant return to Live), configurable concentric range rings and tactical control measures, and authenticated channel GeoChat (`POST /map/api/chat` emitting `b-t-f` CoT plus a compact channel chat feed in the map rail).
4. **Wave 4 — [RT-39 · TOC video feed drawer and Admin federation/ingest health](../tickets/39-toc-video-drawer-and-federation-health.md)**: Browser map Video Feeds drawer (`/map/api/videos` strictly filtered by caller `receive` grants, copyable RTSP/SRT/RTMP URLs, optional CSP-safe HLS/HTTP preview, clean unconfigured fallback) and Admin Federation & Ingest Health view (`/map/api/admin/health` or `/map/api/admin/telemetry` reporting federation peer state, `--udp-ingest` counters, and optional store retention/size summaries with stderr-only poll auditing).
