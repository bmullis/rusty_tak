# RT-28j shared points, 2026-12-11

The [milestone 2 walkthrough](../../browser-map-plan.md#milestone-2--shared-points) ran with a coordinator creating points in Chrome. Receivers were other Chrome viewers, raw CoT TLS sessions and pinned ATAK-CIV on a Pixel 9. WinTAK was not available. RT-28j stays open for the WinTAK comparison.

## Build and environment

| Item | Value |
| --- | --- |
| Base commit | `b89bf5438ff16bc32d2c5954149c5a98848174bf` plus this change |
| Host | macOS 27.0.1, arm64; Rust 1.94.1, Node 24.21.0, pnpm 12.5.1, Python 3.14.7, OpenSSL 3 |
| Browser | Google Chrome 158.0.8127.108 through Playwright 1.58.0, one context per identity |
| Android client | Pixel 9, ATAK-CIV `5.5.1.8 (7f381e4d)`, versionCode `1761249075`, the APK recorded in the [parity baseline](../../parity.md#reference-observations-on-2026-12-09) |
| WinTAK | Not run. No Windows runtime is installed on the coordinator host ([RT-20 prerequisite](../../tickets/20-verify-wintak-workflows.md#afk-qualification-prerequisite)). |
| Basemap | The RT-28i exercise basemap: 300 USGS topographic JPEG tiles, zoom 11–16, around I-40 and Coyote Rd |

## Fixture

[`shared_points.py`](../../../tools/browser-map/shared_points.py) starts Rusty TAK with a device store, a point store (`--point-store`) and the map listener. It enrolls these identities:

| Identity | Grants |
| --- | --- |
| coordinator | `ops` send and receive, `logistics` send, `intel` receive |
| viewer, late, revoked | `ops` receive |
| other sender | `ops` send and receive |
| outsider | `logistics` receive |
| unregistered | certificate not in the device store |
| ATAK (native run only) | `ops` receive |

The coordinator shares three points on `ops` from the browser form:

| Point | Position | Lifetime | Used for |
| --- | --- | --- | --- |
| EXPIRE | 34.995000, −109.990000 | 5 min | Expiry |
| RALLY | 34.989500, −109.985000 | 24 h | Join, reconnect, restart, revocation |
| WITHDRAW | 35.001000, −109.975000 | 1 h | Early withdrawal |

Raw CoT TLS sessions with the viewer, late, revoked and outsider certificates record what native clients receive. They capture event type, UID, callsign, position, stale time and forced deletes.

## Browser walkthrough

```sh
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/shared_points.py \
  target/debug/rusty-tak --openssl /opt/homebrew/opt/openssl@3/bin/openssl \
  --basemap BASEMAP --evidence OUT
```

Results: [`walkthrough.json`](walkthrough.json). Audit lines: [`server.log`](server.log). Times are host UTC.

| Case | Observed |
| --- | --- |
| Share | The channel list offered “Choose one channel”, `logistics` and `ops`. `intel`, where the coordinator only receives, was not listed. Before submitting, the form showed “Expires 10:47:53 local · 2026-12-11T17:47:53Z” for EXPIRE's 5-minute preset, and that exact expiry was stored. [Form](1-share-form.png) · [Coordinator](2-coordinator-shared.png) |
| Same point for authorized viewers | The viewer's map and list showed all three names and coordinates. Its raw CoT session received each `b-m-p-s-m` event within 32 ms of creation. Each had the stored latitude and longitude, and a stale time equal to the stored expiry. [Viewer](3-viewer.png) |
| No receive access | The outsider (receive on `logistics` only) received 0 CoT events and saw “No active shared points”. [Outsider](4-outsider.png) |
| Denied creates | Receive-only channel 403. Two channels and no channel 400 (“Choose exactly one channel.”). Viewer without send 403. Expiry under one minute 400. Cross-origin `Origin` 403. Form content type 403. Unregistered certificate 403. Nothing was created. |
| Reconnect | The viewer disconnected and reconnected, and its session replayed all three points. The `revoked` identity lost receive while disconnected. After reconnecting it received 0 events, and its browser list was empty. |
| Withdraw denials | Another `ops` sender: 403 “Only the point's creator can withdraw it.” Outsider: 404. The coordinator after losing `ops` send: 403 “You no longer have send access to the point's channel.” The list showed “Send access to ops is needed to withdraw” instead of the button. [Screenshot](5-creator-without-send.png) |
| Withdraw | With send restored, the creator withdrew WITHDRAW at 17:43:17. The viewer's session received the forced delete, and the browser row disappeared. A second withdrawal returned 409. [Viewer](6-viewer-after-withdraw.png) |
| Restart | After Rusty TAK restarted, the reconnected viewer received EXPIRE with stale 17:47:53.000Z and RALLY with 2026-12-12T17:42:57.000Z, their original expiries. It also received a forced delete for WITHDRAW, and the browser listed EXPIRE and RALLY only. |
| Expire | The viewer's session received EXPIRE's forced delete 0.092 s after its stated expiry, and the browser row was gone 0.507 s after. [Viewer](7-viewer-after-expiry.png) |
| Late join | A new identity connected 311.1 s after RALLY was published. It received RALLY and forced deletes for EXPIRE and WITHDRAW, and nothing else. |
| Restart after the end | After a second restart, the viewer received RALLY only, plus the two forced deletes. `point list` showed EXPIRE `expired`, RALLY `active` and WITHDRAW `withdrawn`. [Viewer](8-viewer-after-second-restart.png) is pixel-identical to screenshot 7 because the viewer's state had not changed. |

The run recorded no console errors. Its 503 responses and failed tracks polls are described under [map load failures](#map-load-failures). Three earlier full runs of the same sequence also passed every assertion. They are not kept, because the harness changed afterward (see below). They measured forced-delete arrival 0.05 s, 0.038 s and 0.262 s after expiry.

## ATAK run

The same harness was run with `--native-ca-dir`, `--native-client rustytak-android`, `--cot-port 26089`, `--adb` and `--pause`. Rusty TAK used the private QA CA from the [reference setup](../../reference-server.md). `adb reverse tcp:18089 tcp:26089` replaced the original `18089 → 18089` mapping. ATAK kept its `localhost:18089:ssl` connection, trust and identity. At each checkpoint the harness paused. ATAK was moved to the exercise area with Go To, and the screen was captured. The server log for that run matches the browser run's sequence. Audit times below are from that run's server log.

| Host UTC | Event | ATAK observation | Evidence |
| --- | --- | --- | --- |
| 17:01:49.987–17:01:51.936 | The coordinator shared EXPIRE (expires 17:06:48Z), RALLY (2026-12-12T17:01:50Z) and WITHDRAW (18:01:51Z) on `ops` | All three appeared as red spot markers labeled with the point name. EXPIRE's details showed `12S WD 92171 72954`, the remark “Shared on ops until 2026-12-11T17:06:48.000Z” and “Last Report Fri Dec 11 10:01:49 MST 2026”. | [Crop](atak-1-shared.png) |
| 17:03:07.968 | The coordinator withdrew WITHDRAW. Earlier creates and withdrawals by unauthorized identities and by the creator without send access were refused. | By 17:04:11, WITHDRAW was gone and EXPIRE and RALLY remained. | [Crop](atak-2-withdrawn.png) |
| about 17:04:30 | Rusty TAK restarted | ATAK reconnected at 17:04:37 (logcat `updateStream set connected: true`). EXPIRE and RALLY were shown, and WITHDRAW did not return. | [Crop](atak-3-after-restart.png) |
| 17:06:48.113 | EXPIRE reached its expiry; the server sent the forced delete | The viewer's raw session received the delete 0.133 s after the stated expiry. By 17:06:55 ATAK showed RALLY only. | [Crop](atak-4-expired.png) |
| 17:07:08 | ATAK was force-stopped and restarted, 5 min 17 s after RALLY was published | ATAK showed RALLY only, at `12S WD 92633 72349`. That is the same position as RT-28i's BIRCH fixture. | [Crop](atak-5-late-reconnect.png) |
| about 17:09:10 | Rusty TAK restarted again | RALLY only | [Crop](atak-6-after-second-restart.png) |
| 17:09:19–17:09:22 | ATAK was stopped, its `ops` receive grant was revoked, and ATAK was restarted | After reconnecting, the exercise area showed no point at 17:10:22. ATAK did not retain the non-archived marker across its own restart, and Rusty TAK did not replay it. | [Crop](atak-7-revoked.png) |
| 17:10:32 | Receive was restored, and ATAK was restarted | RALLY reappeared (17:11:33). | [Crop](atak-8-restored.png) |

Crops omit the device's self-location, callsign and status bar. Map imagery is ATAK's own layer, not the Rusty TAK basemap. In this configuration, ATAK did not show the point's stale time or a countdown. The expiry was visible only in the remark Rusty TAK writes.

### Restoration

`adb reverse` was restored to `tcp:18089 → tcp:18089`, and the unrelated `tcp:29789` mapping was untouched. ATAK was restarted, and the One Raven development app that held the foreground before the run was brought back. ATAK will reconnect to OTS when that reference stack runs again on port 18089.

## Comparison

| Case | Browser (Chrome 158) | ATAK 5.5.1.8 | WinTAK |
| --- | --- | --- | --- |
| Expiry visible before sharing; exactly one sendable channel | Yes. The form offers only channels with send access and shows local and UTC expiry. | Not applicable (creation is browser-only) | Not applicable |
| Same name and coordinates for authorized viewers | Yes | Yes | Not observed |
| Viewer without receive access sees nothing | Yes (browser and CoT) | Yes, after revocation while disconnected | Not observed |
| Late join after 5 min | Yes | Yes | Not observed |
| Reconnect while active | Yes | Yes | Not observed |
| Revoked while disconnected cannot retrieve | Yes | Yes | Not observed |
| Restart restores the original expiry | Yes, same stale time | Yes (point remains; stale time not visible) | Not observed |
| Expiry removes it, and it stays gone after join or restart | Yes | Yes | Not observed |
| Only the creator with send access can withdraw, and it stays withdrawn | Yes | Withdrawal observed; denials are server-side | Not observed |

## Map load failures

Three failure modes that predate this change appeared under basemap load. None changed a shared-point result, but each briefly affects what a coordinator sees.

- **503 on map requests.** During the ATAK run, five tile requests returned 503 while the harness changed a channel grant. Map authorization reads fail closed after 100 ms of SQLite lock wait (see [hosted device-store fixtures](../../ci.md#hosted-device-store-fixtures)). With tile requests arriving continuously, a grant commit can hold the lock longer than that. One later browser run logged a 503 on a request that was not a tile; its URL and time were not captured. Another run had a single tile return 503 at its expiry step, with no grant change in progress. That cause was not identified.
- **Dropped connections.** The HTTPS listener serves at most 16 connections at a time and closes the rest. Every tile is a new TLS connection with `Connection: close`, so three contexts loading tiles can exceed the limit.
- **Slow polls.** Tracks polls that queue behind tile requests can exceed the page's 2 s fetch timeout and are aborted. The recorded run had 19 aborted polls and 4 `ERR_NETWORK_CHANGED` failures from host network changes. It also had seven tile 503s within 5 s of one host network change, during the idle wait before expiry and with no grant change in progress. That cause was not identified.

After any failed poll, the page drops its snapshot, including the basemap source, and shows an empty “Reconnecting” map until the next successful poll about a second later. Two screenshots in earlier runs caught that state.

The walkthrough now records 503 responses and failed tracks polls in `walkthrough.json`. Screenshots wait until the page is connected and no tile is in flight. Any other console error still fails the run. Playwright's sync API delivers queued events at its next call, so the times in those lists are delivery times and may lag the requests. A backlog item tracks making both counts zero.

## Harness corrections during the runs

- The first form-driven share asserted a lifetime within 2 s of the preset. The form computes the expiry from its last 1 s poll and submits exactly the time it shows, so a 5 min preset stored 297.9 s. The check now requires the stored expiry to equal the shown expiry, with a lifetime between 5 s short of the preset and 1 s over it.
- The ATAK run failed its final assertion only on the five tile 503s, after every case and checkpoint had passed. 503 responses and failed polls are now recorded instead, and screenshots wait for a connected page with no tiles in flight. The ATAK results above come from that run's log and the device captures.
- The first browser runs recorded `actor=local_cli` for browser-created points in the audit log. Shared-point creates and withdrawals are now audited with `actor=peer`, and expiry with `actor=server`. The ATAK run predates this change.

## Gaps

- WinTAK was not run (no Windows runtime). This is the remaining RT-28j criterion.
- The browser and server ran on the same Mac. RT-28i covers local-network access and the client-certificate path.
- Expiry on ATAK was observed between captures, from 17:06:48 to 17:06:55. Arrival of the forced delete was timed on the raw CoT session, not inside ATAK.
- ATAK's view after a server restart reflects its cache plus the replay on reconnect. ATAK's own restart (the late-join and revocation cases) showed that it keeps no copy, so those cases depend only on what Rusty TAK replays.

## Checks run

```sh
cargo fmt --all --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
(cd tools/browser-map && pnpm install --frozen-lockfile --ignore-scripts && pnpm build)
PATH=/opt/homebrew/opt/openssl@3/bin:$PATH python3 tools/browser-map/check_isolation.py target/debug/rusty-tak
PATH=/opt/homebrew/opt/openssl@3/bin:$PATH uv run --no-project --with 'playwright==1.58.0' \
  python tools/browser-map/check_isolation.py target/debug/rusty-tak --browser-channel chrome
uv run --no-project --python 3.12 --with 'mcp==1.26.0' python tools/browser-map/check_cli.py
git diff --check
```

All passed on the host above. `cargo test --locked` includes [`tests/shared_points.rs`](../../../tests/shared_points.rs), which runs the same lifecycle through the listener and the point store without a browser.
