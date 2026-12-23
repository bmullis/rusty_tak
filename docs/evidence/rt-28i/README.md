# RT-28i offline team overview, 2026-12-11

The [milestone 1 walkthrough](../../browser-map-plan.md#milestone-1--offline-team-overview) ran in Chrome against Rusty TAK, and the same synthetic reports were replayed to pinned ATAK-CIV. WinTAK was not available. RT-28i stays open for the WinTAK comparison.

## Build and environment

| Item | Value |
| --- | --- |
| Base commit | `9a08f000c36053d23aa5e7422b3b98e4c623e0b9` plus this change |
| Host | macOS 27.0.1, arm64; Rust 1.94.1, Node 24.21.0, pnpm 12.5.1, Python 3.14.7, OpenSSL 3 |
| Browser | Google Chrome 158.0.8127.108 through Playwright 1.58.0, new context per run |
| Android client | Pixel 9, ATAK-CIV `5.5.1.8 (7f381e4d)`, versionCode `1761249075`, the APK recorded in the [parity baseline](../../parity.md#reference-observations-on-2026-12-09) |
| WinTAK | Not run. No Windows runtime is installed on the coordinator host ([RT-20 prerequisite](../../tickets/20-verify-wintak-workflows.md#afk-qualification-prerequisite)). |
| Basemap | 300 JPEG tiles, zoom 11–16, bounds −110.02, 34.975, −109.95, 35.03, prepared from the public-domain USGS National Map topographic service with `prepare_basemap.py` (3.2 MB) |

## Synthetic exchange

ASH, BIRCH and CEDAR publish `a-f-G-U-C` reports every two seconds with a 20-second CoT stale time. Each report carries `contact` (callsign, endpoint `*:-1:stcp`), `__group` (Cyan, Team Member) and `takv` details. ASH and CEDAR circle north of I-40. BIRCH reaches (34.989500, −109.985000), just south of I-40 at Coyote Rd, then stops reporting. The fixture was `report()` in `team_overview.py` (ported to [`tools/ts/e2e/team_overview.ts`](../../../tools/ts/e2e/team_overview.ts)). One `team` channel carries all three reports. The coordinator (or ATAK identity) holds `receive` on it, and an outsider holds `receive` only on another channel.

## Browser walkthrough

Command, with `HOST` set to the Mac's Wi-Fi address:

```sh
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/team_overview.py \
  target/debug/rusty-tak --basemap BASEMAP --host HOST --evidence OUT
```

The map listener was bound to the local-network address. The CoT listener stayed on loopback. The server certificate named that address. The page, assets, API and tiles were loaded from `https://LAN-IP:PORT` with the coordinator's client certificate. The browser and server ran on the same Mac, so this exercises the LAN interface and certificate path, not a second laptop. Chrome received the client certificate through Playwright, not an OS keychain import. Results: [`walkthrough.json`](walkthrough.json).

| Step | Observed |
| --- | --- |
| Offline basemap | 124 tile responses, all 200 and same-origin. 0 requests left the map origin; the harness aborts any that do. 0 console errors. Tile requests without a certificate returned 401; an unregistered certificate returned 403. |
| Named road near BIRCH | BIRCH appears just south of the I-40 shield and the COYOTE RD label, on West Twin Wash. [Overview](1-overview.png) · [Zoomed](3-birch-basemap.png) |
| BIRCH stops | Last report 15:38:17.761Z. The browser showed BIRCH as not current at 15:38:38.8, after its 15:38:37.761Z stale time. The panel read “1 without a current report”, with BIRCH first and “No current report · last 08:38:17”. The marker became a dashed hollow outline with its label. |
| Others continue | Over 4.5 s with BIRCH lapsed, ASH and CEDAR both moved and stayed current. BIRCH's position stayed unchanged. |
| Select once | With the search box empty, one click on the BIRCH row showed Status “No current report”, Last report “08:38:17 local (27 s ago)”, Reported (UTC) 2026-12-11T15:38:17.761Z, CoT stale 15:38:37.761Z and 34.989500, −109.985000. [Screenshot](2-birch-selected.png) |
| Search | Typing `cedar` left one row. Selecting it showed Status Current with its report time, stale time and coordinates, matching the API. [Screenshot](4-cedar-search.png) |
| Authorization on the last report | The outsider's API view was empty. Revoking the coordinator's receive grant cleared all markers. Restoring it brought BIRCH's last report back. Revoking BIRCH's send grant removed BIRCH while ASH and CEDAR remained. |

The HTTPS harness in CI (`check_isolation.py`, ported to [`tools/ts/e2e/check_isolation.ts`](../../../tools/ts/e2e/check_isolation.ts)) separately verifies the following. A lapsed report is visible only on its own channel. It disappears with the viewer's grant. It is not transferred when the publisher moves channels. Basemap tile paths are authenticated and bounded.

## ATAK comparison

The historical `native_replay.py` script (removed in RT-52; preserved in git history) started Rusty TAK on host `127.0.0.1:26089` with the private QA CA from the [reference setup](../../reference-server.md). The QA sender certificate published all three UIDs and the ATAK identity held `receive` on `team`. `adb reverse tcp:18089 tcp:26089` replaced the original `18089 → 18089` mapping. ATAK was force-stopped and restarted, keeping its `localhost:18089:ssl` connection, trust and identity. BIRCH stopped at 15:35:46.163Z, and its last report was 15:35:44.046Z with stale time 15:36:04.046Z. The run lasted until 15:45:45 with 734 sends, 0 failures, 1,459 deliveries and 0 drops. Times are host UTC. ATAK's device clock differed by roughly 1–2 s, as in [RT-06a](../rt-06a-idle-atak.md).

| Host UTC | ATAK observation | Evidence |
| --- | --- | --- |
| 15:36:00 | Contacts list: ASH, BIRCH, CEDAR, each with a cyan icon and green presence dot. | [Crop](atak/1-contacts-before-stale-153600.png) |
| 15:36:15 | BIRCH still listed, with a grey icon and grey-olive presence dot. ASH and CEDAR unchanged. | [Crop](atak/2-contacts-after-stale-153615.png) |
| 15:36:25 | Selecting BIRCH showed callsign, `12S WD 92633 72349`, CE/LE 10 m and 0 MPH, with no report time in that readout. | [Crop](atak/3-birch-readout-153625.png) |
| 15:37:15 | Contact profile: role “Cyan Team Member”, version “RT-28i fixture 1”, “Last Report 1m 29s ago”. This is a relative age, not an absolute time. | [Crop](atak/4-birch-last-report-153715.png) |
| 15:37:57 | Map: ASH and CEDAR are cyan circles; BIRCH is a grey circle with its label, at its last position by I-40. | [Crop](atak/5-map-and-contacts-153757.png) |
| 15:41:08 | BIRCH still shown, greyed, on the map and in Contacts. | [Crop](atak/6-still-listed-154108.png) |
| 15:41:18.7 (device) | `ContactStore: Removed contact with UID "rt28i-birch"`, about 5 min 15 s after the stale time | logcat |
| 15:42:09 | BIRCH gone from the map and Contacts. ASH and CEDAR continue. | [Crop](atak/7-removed-154209.png) |

The browser API, polled through the ATAK identity during the same run, marked BIRCH not current at 15:36:05.3. It kept BIRCH as a last report until the run ended at 15:45:45.

Crops omit the device's self-location, callsign and status bar. Map imagery in the ATAK crops is ATAK's own layer, not the Rusty TAK basemap. During the run, tapping the radial menu's data-package entry opened a package chooser. It was dismissed with Back and nothing was sent, but ATAK changed BIRCH's default connector from chat to data package for that synthetic contact. The contact was later removed by ATAK.

### First divergence: offset timestamps

The first replay used `+00:00` UTC offsets, as the existing demo fixture does. ATAK rejected every report: `Missing or invalid CoT event and/or point attributes (time string lacks Zulu marking at end)` ([log line](atak/offset-time-rejection.txt)). Rusty TAK and the browser map accepted the same events. The fixture now writes `Z` times with millisecond precision, and the browser walkthrough above was rerun with it.

### Restoration

`adb reverse` was restored to `tcp:18089 → tcp:18089`; the unrelated `tcp:29789` mapping was untouched. ATAK was restarted, and the previous foreground app was brought back. The OTS reference containers that served host port 18089 were not running when the run ended; this run did not stop or start them. ATAK will reconnect to OTS when that reference stack is started again.

## Comparison and open decisions

| Question | Browser | ATAK 5.5.1.8 | WinTAK |
| --- | --- | --- | --- |
| Stopped teammate still visible after stale | Yes, as a last report | Yes, greyed | Not observed |
| Distinguishable from current teammates | Separate count, sorted first, “No current report”, dashed hollow marker | Grey icon and presence dot on map and in Contacts | Not observed |
| Report time on selection | Absolute local and UTC time, relative age, CoT stale time | Relative age in the contact profile only | Not observed |
| When a report stops being current | Earlier of CoT stale time and 120 s after receipt | Greyed between the 15:36:00 and 15:36:15 captures, consistent with the 15:36:04 stale time; not measured more precisely | Not observed |
| Cleanup | Listed for up to 1 h after receipt (provisional) | Removed about 5 min after stale | Not observed |
| Channel authorization on last reports | Enforced on every request | Not applicable (client cache) | Not applicable |

Two clients are needed to adopt a convention, so the browser's last-report styling, retention window and cutoff rule remain provisional. ATAK greys stale contacts and removes them about five minutes later in this configuration. That could be a client preference default; the setting was not inspected.

## Checks run

```sh
cargo fmt --all --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
(cd tools/browser-map && pnpm install --frozen-lockfile --ignore-scripts && pnpm build)
python3 tools/browser-map/check_isolation.py target/debug/rusty-tak
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/check_isolation.py \
  target/debug/rusty-tak --browser-channel chrome
uv run --no-project --python 3.12 --with 'mcp==1.26.0' python tools/browser-map/check_cli.py
git diff --check
```

All passed on the host above. The walkthrough first passed while every tile returned 404, because MapLibre received a percent-encoded `{z}/{x}/{y}` template. The harness now requires tile responses of 200 and an empty console, and the client builds the template without `new URL()`.
