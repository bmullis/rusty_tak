# RT-19 native mission-marker map comparison

Run December 11, 2026, in the dedicated `test/rt-19-mission-marker` worktree.
**OTS rendered both synthetic markers after explicit native downloads; its
removed mission member persisted on the map. Rust refreshed mission membership
and history, but native marker download returned 404 before and after reconnect.**
Rust map rendering and map removal therefore remain unverified. RT-19 stays open.
No server implementation changes were made.

## Pins and isolation

- Rust revision: `115df4d6a22b72ff9d9cd901c5672c8f964afca8`, clean before this run.
  `cargo build --locked --offline` succeeded. Tested debug binary SHA-256:
  `f70d89dab35dbad129d5aac4fe314c686471f67a468469f5aed923a2a78def6b`.
- Reference: installed package version **OpenTAKServer 1.7.0**, verified by the
  [disposable fixture](../../../../tools/ts/reference/rebuild_ots.ts) (ported
  from `rebuild_ots.py` in RT-52). OTS image:
  `ghcr.io/brian7704/opentakserver@sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`.
  RabbitMQ and Nginx used the digest pins in that fixture and
  [HTTPS fixture](../../../../tools/ts/reference/https_reference.ts).
- Existing Android 15 arm64 AVD `rusty_tak_mission_qa`, explicitly targeted as
  `emulator-5560` throughout. The physical Pixel was not operated on. The AVD
  started stopped, booted with `-gpu swangle -no-snapshot -no-window`, and retained
  its existing `/sdcard/atak/opengl.broken` flag. Production APKs were unchanged;
  Android refused `adb root`. Data Sync loaded in the native app.

Installed-package version readbacks and SHA-256 of APKs pulled from the emulator
matched the [previous pins](../mission-client/README.md#emulator-sideload-on-december-10-2026):

| Installed artifact | Version code | SHA-256 |
| --- | --- | --- |
| ATAK-CIV `5.6.0.12 (9c9a5897)[playstore]` | 1769863102 | `4d5e6a8010d24e4c42c4ef6bb3028479bd7e0c0d107c768be0c85798228f2114` |
| Data Sync `3.7.4 (58746181) - [5.6.0]`, base | 1769093904 | `4339a7a52e32b1b6632fb5b6c7cae944af61b6f735e7a97c895b1d8d0738ab9b` |
| Data Sync xxhdpi split | 1769093904 | `ef68c16fda796f49c1af0e5c2fe5c859097169eab67e44351f6aa119b4f4eef8` |

A fresh disposable CA and distinct owner/subscriber certificates were used on
both isolated servers. OTS used its default public `__ANON__` group; Rust bound
both identities to `__ANON__` with `both` channel permission. Use
[`mission bind`](../../../missions.md) to bind the owner's certificate identity to
`rt19-marker-owner` before creating the mission. This UID must match the fixture's
`creatorUid`. Bind the subscriber's certificate to its own native ATAK UID.
This is not an outside-channel denial test. The fixture
verified mutual TLS and missing-client-certificate rejection on OTS. Host replay
verified CA and hostname; native app TLS policy was not separately qualified.

Host listeners were loopback-only: OTS CoT/HTTPS 35489/35443, Rust 36489/36443.
The same native connection `localhost:35489:ssl` and device API port 8443 were
remapped sequentially to each server through ADB reverse. Its UI description
remained `RT19 MARKER OTS` during the Rust leg; the distinct mission names and
recorded host port mappings identify the actual server. Other old connection
entries had no stream reverse routes. Cached feeds sharing `localhost` remained
visible and made unsuccessful unrelated requests; the OTS mission's 404s after
the switch in [native-http.log](native-http.log) are expected Rust responses,
not OTS reconnect failures. Target UIDs and mission names were unique to this run.

## Native exchange and observed map results

The owner published an archived CoT point with a one-day expiry to the **server**, then
attached its UID to the mission. ATAK was disconnected during every target
publication: initially no test routes existed; for each missed-change interval
ATAK was force-stopped and all test reverse routes removed, with an empty route
list verified. The owner disconnected before ATAK connected and never resent a
target event or sent it directly to ATAK. The retained HTTP log does not capture
the CoT stream, so it cannot rule out server replay on reconnect.

OTS used `rt19-marker-ots-before` / `MKR-BEFORE` at (35.0000, -110.0000) and
`rt19-marker-ots-after` / `MKR-AFTER` at (35.0100, -110.0000).
Rust used `rt19-marker-rust-before` / `MKR-R-BEFORE` at (35.1000, -110.0000) and
`rt19-marker-rust-after` / `MKR-R-AFTER` at (35.1100, -110.0000), avoiding overlap
with the OTS markers retained locally. Other event fields and operations were
equivalent; [before](rust-before.xml) and [after](rust-after.xml) retain the exact
Rust synthetic frames. [Owner operations](owner-requests.log) record HTTP statuses.

In Overlay Manager → Feeds, **Download & sync** subscribed to each mission.
The operator observed that Map Items initially showed the marker as **Available**
and that it was absent from the map before the tap. Selecting the row opened
**Download '…' now?**; pressing **OK** performed
the native item request. On OTS, selecting the downloaded row then centered the
map on the labeled marker. Screenshots were taken after map animation completed.

While disconnected, the owner added AFTER and removed BEFORE. After reverse
routes were restored and ATAK relaunched, both servers renewed the subscription
automatically (201), returned the snapshot (200), and refreshed history (200;
`secago=72` OTS, `secago=90` Rust). No second **Download & sync** was necessary.

| Observation | OTS 1.7.0 | Rust revision above |
| --- | --- | --- |
| BEFORE native item download | 200; rendered after explicit download and row selection | 404; remains Available |
| AFTER listed after reconnect | Only AFTER is a mission member | Only AFTER is a mission member |
| AFTER automatic map import | Operator did not observe it before explicit download | Operator did not observe it; item still Available |
| AFTER native item download | 200; rendered after explicit download and row selection | 404; remains Available |
| Removed BEFORE on map | Persists after reconnect and AFTER download | Unverified: BEFORE never rendered |

Actual OTS map evidence: [BEFORE](ots-before-centered.png),
[AFTER](ots-after-centered.png), and
[both points still on the map while the mission lists only AFTER](ots-after-both.png).
The [OTS dashboard](ots-after-history.png) separately shows the removal and update.
These archived marker results do not establish behavior for all CoT types or
expiry policies. Removing mission membership did not delete this local map item.

Rust evidence is deliberately labeled as failed download/list evidence:
[BEFORE remains Available](rust-before-failed.png),
[AFTER remains Available](rust-after-failed.png), and
[recovered dashboard history](rust-after-history.png). These images are not
claimed as successful Rust map rendering. Native item menu inspection exposed
Download, View Details and Delete; no alternate successful native import was
established. No downloaded XML was injected into ATAK to bypass the failure.

## First map-path divergence and minimal fixture

The native per-item request is:

```http
GET /Marti/api/cot/xml/rt19-marker-rust-before
```

Rust returns **404 with an empty body**, and does the same for AFTER after
reconnect. OTS returns 200 for its corresponding UIDs. The
[sanitized native responses](native-http.log) and
[subscriber mTLS replay](download-replay.json) preserve both outcomes. Replay
also shows that OTS still serves BEFORE after its mission removal. Rust's
mission `/cot` endpoint returned BEFORE's full event before removal, whereas
OTS's mission `/cot` returned a ten-byte empty events document. Thus having the
event available through the mission endpoint does not satisfy this native
per-item route. The source has a mission `/cot` handler but no `api/cot/xml`
route. No feature fix was attempted.

Minimal reproduction: bind the owner and subscriber UIDs as described above,
create the mission with `creatorUid=rt19-marker-owner`, then publish
[rust-before.xml](rust-before.xml) over the owner's authenticated server stream
while the native recipient is offline, attach its UID via
`PUT /Marti/api/missions/RT19-MARKER-RUST/contents?creatorUid=rt19-marker-owner`
with `{"uids":["rt19-marker-rust-before"]}`, subscribe, then select the native
Map Items row and approve Download. Use fresh timestamps and identities when
repeating. The Rust subscriber-list and mission-log 400s are ancillary gaps;
the pre-subscription Rust overview also said Empty before the subscribed
snapshot displayed the attached item. This report does not qualify those routes.

## Restoration and checks

Before boot, a restricted, copy-on-write backup preserved the stopped AVD directory.
After capture, the Orca emulator helper was stopped, both remaining test reverse
routes removed, the empty emulator route list verified, and the emulator shut
down. The full AVD directory was restored: **all 23 regular files matched backup
SHA-256 and file modes**, including userdata and emulator configuration
([restoration result](restoration.json)). Final
ADB inventory contained no emulator. This restores native preferences, cached
markers, credentials, imported files and the initially stopped state. No physical
device commands or USB reverse-route mutations were issued.

Only the dedicated OTS Compose project and Rust process were stopped; OTS reported
its stack and project volumes removed. All four test host ports had no listeners.
The four pre-existing reference containers remained running. Private APK copies,
credentials, raw logs, full screenshots, AVD backups and test state were removed
from the restricted temporary directory after sanitized evidence was reviewed.
No restoration exceptions remain.

Setup retries: Orca's default app launch failed, so the resolved native activity
was launched explicitly. Landscape interaction used Orca's documented `exec`
ADB-shell passthrough with explicit serial and inspected coordinates. ATAK's local
8443 listener initially blocked reverse binding; a preference-port import did not
change native requests. Stopping ATAK and allowing the listener to release enabled
8443 reverse before relaunch. Two Rust startup attempts failed before a required
enrollment grant and usable CA key were provisioned; the final binary ran normally.
These setup attempts are not server parity failures.

Evidence links, `git diff --check`, text-artifact review and visual review of all
seven cropped screenshots passed. Screenshot metadata was stripped; crops exclude
self-location, unrelated content and connection credentials. No tests beyond the
build and live checks were needed for this evidence-only change. Continuous live
reconnect without app restart, native Rust map deletion, older ATAK 5.5.1.8 and
remaining RT-19 content workflows remain open.
