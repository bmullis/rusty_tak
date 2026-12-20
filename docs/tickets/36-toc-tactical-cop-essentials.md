# RT-36 · TOC Tactical COP essentials (affiliation symbology seam, MGRS/ruler, Zulu clock, filters & Big Board)

Deliver Wave 1 of [ADR-0003](../adr/0003-toc-cop-and-exercise-admin-roadmap.md) so TOC leadership (Battle Captain, S2/S3, Commander) has a crisp, low-light Common Operating Picture (COP) with TAK affiliation symbology, MGRS coordinates, a live Zulu clock, a distance/bearing ruler, COP filters, and a wall-display Big Board mode—without adding heavy external symbology dependencies or weakening Field Atlas accessibility and mTLS channel isolation.

**Owner label** `ready-for-agent`
**Blocked by** `RT-28e` ([browser map verification](../evidence/rt-28e-browser-map.md)), [RT-35](35-persistent-active-emergencies.md), and [ADR-0003](../adr/0003-toc-cop-and-exercise-admin-roadmap.md)
**External prerequisite** None for automated verification; live ATAK-CIV `5.5.1.8` QA is owned by the coordinator.

## Acceptance

- [ ] Implement a pluggable, zero-dependency `renderCotSymbol(cotType, options)` SVG renderer in the browser map frontend that maps CoT affiliation prefixes (`a-f-*` Friendly, `a-h-*` Hostile, `a-n-*` Neutral, `a-u-*` Unknown) and primary domain cues (air, ground, sea, unit) to accessible TAK affiliation shapes and low-light colors, while preserving Spot Map shared points and emergency markers behind a clean interface replaceable by a future MIL-STD-2525D/E TypeScript/SVG library.
- [ ] Add COP filters to the Tracks rail alongside existing callsign search: filter by authorized **Channel**, **Affiliation** (`Friendly`, `Hostile`, `Neutral`, `Unknown`, `Other`), and **Freshness** (`All`, `Live`, `Stale/Overdue` with a clear or configurable threshold), and display tabular affiliation and overdue summary counts.
- [ ] Implement a pure-TypeScript WGS84 → MGRS coordinate converter with unit tests; show live cursor **MGRS + Lat/Lon** in the map footer/HUD with click-to-copy MGRS, and display MGRS coordinates in the Inspector for selected tracks, shared points, and active emergencies.
- [ ] Display a live **Zulu DTG clock** (`DDHHMMZ MON YY`, tabular numerals) in the workspace header/HUD.
- [ ] Add a **Distance & Bearing ruler** tool in the map toolbar supporting two or more clicked points or measurement from a selected unit, displaying distance in meters/km/nm and true azimuth in degrees and NATO mils (`6400`), with clean clear and `Esc` exit behavior.
- [ ] Add a **TOC Big Board (Wall-Display) mode** with a one-click toggle and `Esc` exit that collapses the side rail and placement chrome for projector/TV display while keeping the Zulu DTG clock, affiliation/channel/overdue summary counts, MGRS readout, and active emergency alert banner crisp, square-cornered, and legible under low-light Field Atlas tokens.
- [ ] Pass frontend build and MGRS conversion unit tests, automated Playwright Chrome verification across desktop (`1280×800`) and handheld (`390×844`) viewports with 0 console errors (covering affiliation rendering, COP filters, MGRS readout/copy, ruler measurement, and Big Board toggle/exit) using synthetic data only, and complete coordinator live ATAK-CIV `5.5.1.8` QA.
