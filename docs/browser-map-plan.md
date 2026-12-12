# Browser map milestones

The primary user is a coordinator at a laptop in a higher-echelon tactical operations center. They monitor the whole team, look up an individual by callsign, and share a named point with one channel. The first walkthrough starts from the team overview, before the coordinator knows which callsign needs attention.

## Milestone 1 · Offline team overview

**Acceptance walkthrough**

1. The server operator prepares one shared basemap covering the exercise area. From a fresh browser on a laptop with local network access and no internet, open the map and identify a named road or landmark near the synthetic teammate Birch.
2. Show three authorized teammates reporting positions. Stop Birch’s reports while the other two continue. From the overview, identify Birch without searching for it. Select Birch once and read when it last reported. The other two teammates’ positions continue to update.
3. For a known teammate, search by callsign, select the result and inspect its reported position and report time.

**Native-client comparison.** Replay the same synthetic reports in WinTAK and ATAK. Record the client builds, settings, report and CoT stale timestamps, and what each map and contact list shows before and after expiry. Use a client convention only where both observations support it. If they differ, record the difference and leave the browser cue open for a product decision. The walkthrough establishes what the coordinator must be able to tell. Timing, styling and cleanup still need evidence. [Parity tracker](parity.md)

**Status after RT-28i.** The map listener can bind a local-network address behind the same per-request client-certificate check. The server serves an operator-prepared offline basemap. A report that has passed its CoT stale time stays listed as a last report, under the same channel check as current reports. The Chrome walkthrough and the pinned ATAK-CIV 5.5.1.8 comparison passed with the same synthetic reports. ATAK greys a stale teammate and removes it about five minutes later. Still open: the WinTAK comparison, a second physical laptop with an OS-imported client certificate, and the last-report styling, current/stale cutoff and retention, which stay provisional until both native clients are observed. [Evidence](evidence/rt-28i/README.md) · [Map guide](../tools/browser-map/README.md)

## Milestone 2 · Shared points

**Acceptance walkthrough.** Use the browser, WinTAK and ATAK as receiving clients. Record the build and observed result for each. Run the expiry and withdrawal cases with separate named points.

| Case | What a viewer or creator can observe |
| --- | --- |
| Share | The coordinator sees the expiry before sharing and selects exactly one channel where they have send access. Authorized viewers see the same point name and coordinates on all three clients. A viewer without receive access to that channel sees no point. |
| Join or reconnect | A viewer joining five minutes after publication, or reconnecting while the point is active, sees it if they currently have receive access. A viewer whose access was revoked during disconnection cannot retrieve it. Use a point with an expiry beyond the test interval. |
| Restart | After Rusty TAK restarts, authorized viewers recover the active point with its original expiry. |
| Expire | At the stated expiry the point ceases to appear as active. Joining, reconnecting or restarting the server afterward does not restore it. |
| Withdraw early | The creator can withdraw the point while they retain send access to its channel. Another sender on that channel cannot withdraw it. A creator who loses send access cannot withdraw it either. After successful withdrawal the point ceases to appear as active across all three clients and stays withdrawn through reconnect and restart. |

**Status after RT-28j.** With `--point-store`, a coordinator can share a named point from the browser. The form shows the expiry and requires exactly one channel where the coordinator has send access. The server stores each point with its original expiry and any withdrawal time. It delivers the point to native clients as a `b-m-p-s-m` spot marker whose CoT stale time is the expiry. Each live delivery and each replay on join or reconnect rechecks the recipient's current receive grant. Expiry and withdrawal send a TAK forced delete, which is repeated for 24 hours to sessions that join. The Chrome walkthrough and the pinned ATAK-CIV 5.5.1.8 run passed every case in the table. ATAK showed the name, coordinates and expiry remark, removed the point at expiry and on withdrawal, and did not show it after its receive grant was revoked while it was disconnected. Still open: the WinTAK comparison. [Evidence](evidence/rt-28j/README.md) · [Map guide](../tools/browser-map/README.md#shared-points) · [Channel permissions](channels.md)

## Milestone 3 · Shared polygons, routes and locations

Create a polygon, a multi-waypoint route and a generic Location from the map toolbar. Keep the draft geometry and its name, channel and expiry in the rail. An authorized viewer can select an object from the map or the shared objects list and inspect its geometry and delivery channel. The server uses the shared-point rules for origin, visibility, expiry and creator withdrawal. Check native map rendering and delete handling separately from the CoT relay. [Verification and open native checks](evidence/browser-map-sharing/README.md)

## Map interaction design

Field atlas established a map-first workflow with a compact index. The browser workspace uses a fixed shell, an independent map canvas, and a rail that can show the operator’s current list or a draft. With a narrow window the rail moves below the map. The toolbar stays with the canvas and the draft’s expiry and actions stay visible while its fields scroll. [Workspace evidence](evidence/browser-map-workspace/README.md)

The [workspace architecture decision](adr/0001-browser-map-workspace.md) defines where future features belong. The [browser design system](browser-map-design-system.md) defines the shared palette, typography and low-light treatment.

### Interaction and visual rules

- **Share a point** opens the supported Spot Map colors. After choosing a color, a map click or tap places a draft with a default name. With the map focused, Enter places it at the center. Drag the draft or use the arrow keys when the draft is focused to adjust its location. Rename is optional. The channel and exact expiry are visible before the coordinator selects **Share to** that channel.
- Give controls a consistent size, keyboard focus indication and accessible name. The map commands use one control family, and map items use one row family. Use color together with text, shape or selection state so the interface communicates under different lighting and color perception.
- Show calendar dates, seconds and time zones in the user’s locale. Put the UTC reference in detail views. Keep the exact timestamp available through the underlying time element and the existing CoT and HTTPS interfaces.
- Let layout determine the map canvas size and let MapLibre project the markers. A selected resource or a draft keeps its geographic location when the window changes. Use a distinct list or panel for information that needs its own navigation. Open a menu for related secondary choices instead of adding a permanent toolbar button for each option.
- Keep the server authoritative for what’s visible and actionable. When the feed drops, hide the remote items and keep the operator’s private draft. Check that point and track selections still resolve on the next successful snapshot.
