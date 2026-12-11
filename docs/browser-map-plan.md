# Browser map milestones

The primary user is a coordinator at a laptop in a higher-echelon tactical operations center. They monitor the whole team, look up an individual by callsign, and share a named point with one channel. The first walkthrough starts from the team overview, before the coordinator knows which callsign needs attention.

## Milestone 1 · Offline team overview

**Acceptance walkthrough**

1. The server operator prepares one shared basemap covering the exercise area. From a fresh browser on a laptop with local network access and no internet, open the map and identify a named road or landmark near the synthetic teammate Birch.
2. Show three authorized teammates reporting positions. Stop Birch’s reports while the other two continue. From the overview, identify Birch without searching for it. Select Birch once and read when it last reported. The other two teammates’ positions continue to update.
3. For a known teammate, search by callsign, select the result and inspect its reported position and report time.

**Native-client comparison.** Replay the same synthetic reports in WinTAK and ATAK. Record the client builds, settings, report and CoT stale timestamps, and what each map and contact list shows before and after expiry. Use a client convention only where both observations support it. If they differ, record the difference and leave the browser cue open for a product decision. The walkthrough establishes what the coordinator must be able to tell. Timing, styling and cleanup still need evidence. [Parity tracker](parity.md)

**Current gaps.** The existing browser map is loopback-only. Its in-memory projection drops a position at the earlier of the CoT stale time and 120 seconds after receipt. A missing track alone cannot tell the viewer that a report aged out, since losing channel access can also remove a track. The walkthrough requires authenticated local-network access, local basemap coverage and continued enforcement of channel visibility when showing last reports. [Map guide](../tools/browser-map/README.md) · [Existing isolation evidence](evidence/rt-28e-browser-map.md)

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
