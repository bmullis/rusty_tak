# Native mission reconnect on December 10, 2026

Tested [ATAK-CIV 5.6.0.12 and Data Sync 3.7.4](../mission-client/README.md#emulator-sideload-on-december-10-2026)
on the Android 15 arm64 QA emulator against the pinned OTS 1.7.0 fixture
and the Rusty TAK binary built with `cargo build --locked --offline` at
`13bd38f`. Host and SwiftShader rendering alone crashed in
`GLSurfaceView` with `No config chosen`. ATAK initialized with the
[publisher's documented generic EGL flag](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/README.md#using-an-emulator)
(`/sdcard/atak/opengl.broken`) and the emulator's `swangle` renderer.
The plugin showed **Loaded** in TAK Package Management.

Each disposable loopback instance used its own CA and distinct owner and
subscriber certificates. The emulator used ADB reverse for CoT and HTTPS.
The owner published `RT19-BEFORE` and attached it to the feed. In ATAK,
**Overlay Manager → Feeds → Download & sync** subscribed to the feed.
After the dashboard showed the initial item, ATAK was force-stopped and
both emulator reverse routes removed. The owner sent and attached
`RT19-AFTER` and removed `RT19-BEFORE` while those routes were absent.
Both changes returned HTTP 200 on each server. After routes were
restored and ATAK relaunched, Data Sync renewed its subscription
automatically. No second tap on **Download & sync** was needed.

| Observation | OpenTAKServer 1.7.0 | Rusty TAK `13bd38f` |
| --- | --- | --- |
| Subscription and feed snapshot after reconnect | HTTP 201 and 200 | HTTP 201 and 200 |
| Map Items list after reconnect | `RT19-AFTER` only, marked Available | `RT19-AFTER` only, marked Available |
| Native reconnect history request | `changes?squashed=false&secago=27` → HTTP 200 | `changes?squashed=false&secago=25` → HTTP 400 |
| Feed dashboard after reconnect | Shows removal of `RT19-BEFORE` and update to `RT19-AFTER` | Shows the original add and create only |

The [redacted client log](mission-http.log) records transport-visible
results. The dashboard screenshots show [OTS history](ots-after.png)
and [Rusty TAK history](rust-after.png) after reconnect. The emulator's
Map Items panel was inspected directly. Marker download and rendering on
the map, live reconnect without restarting ATAK, and the Pixel's older
ATAK build were outside this run.

A verified-TLS replay of the exact `squashed=false&secago=25` query returned
HTTP 200 on OTS and 400 on Rusty TAK. On Rusty TAK, removing only `secago`
returned HTTP 200 and four change records. The
[history handler](../../../../src/mission/sync.rs) rejects query parameters
outside `after`, `start` and `squashed`. The native discovery also observed
version, contacts and groups route failures, and invitation, subscriber
listing and mission log failures on Rust. Those requests were ancillary to
the demonstrated subscription and snapshot behavior.

The physical Pixel was untouched. The emulator retains the installed,
configured apps and the generic EGL setting. The disposable services,
reverse mappings and copied credential bundles were removed.
