# Authenticated browser map sharing

The Field atlas workspace can author and inspect closed polygons, ordered routes and generic Location markers. Shares use one channel chosen from the authenticated coordinator's send grants. Evidence below covers synthetic, disposable local exchanges on December 12, 2026.

## Fixtures and pinned interpretation

| Fixture | Wire representation | Pinned ATAK-CIV source |
| --- | --- | --- |
| ATLAS POLYGON | `u-d-f`, four ordered coordinate links with the first link repeated to close the ring | [DrawingShapeImporter](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atakmap/android/drawing/importer/DrawingShapeImporter.java) and [EditablePolyline export](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atakmap/android/editableShapes/EditablePolyline.java#L1608) |
| ATLAS ROUTE | `b-m-r`, three `b-m-p-w` links in waypoint order with stable child UIDs and `link_attr` | [RouteImporter](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atakmap/android/routes/cot/RouteImporter.java) |
| ATLAS LOCATION | `b-m-p-s-p-loc`, one coordinate and a named contact | [PlacePointTool](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atakmap/android/user/PlacePointTool.java#L600) puts this type in the Mission group. [MarkerImporter](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atakmap/android/cot/importer/MarkerImporter.java#L413) selects the sensor icon. |

The generic Location is a distinct native type with its own icon and overlay. The [synthetic coordinates](fixtures.json) feed two exchanges. First, the script sends source-derived XML over mTLS as an `ops`-only sender and compares the exact received bytes. Then the coordinator clicks the map near those same coordinates in Chrome. The wire check compares the browser share's exact stored coordinates, UID, name and expiry to the CoT delivery. The two exchanges have separate UIDs and clock times.

## Observed in Chrome and on CoT

Chrome 158.0.8127.108 ran through Playwright 1.58.0 on macOS 27.0.1 arm64. A disposable CA issued distinct certificates for the coordinator, the receiver, an outsider that can receive only on `logistics`, another `ops` sender, and late and revoked receivers. The coordinator can send on `ops` and `logistics` and can receive on `ops` and `intel`. The form offered the two sendable channels. Both listeners bound to loopback and Chrome blocked off-origin requests. Every named item and coordinate was synthetic.

| Check | Observation |
| --- | --- |
| Author | The coordinator created all three objects by clicking on the map, renamed each, chose `ops` and shared at the exact displayed expiry. The polygon and route supported undo and replacement of the final vertex. A second Location click moved the draft. [Polygon](draft-polygon.png) · [Route](draft-route.png) · [Location](draft-location.png) |
| Authorized inspection | Chrome drew the polygon with a closed cyan outline and fill, the route with two segments and three waypoint dots, and the Location with a diamond. Rows and map markers opened the same details. The installed blue Spot Map marker also replayed with its original expiry and icon. [Authorized browser](browser-authorized.png) |
| Isolation | The outsider had zero object rows, zero object markers and zero shared-object CoT frames. A same-origin creation attempt from the outsider's browser returned 403. HTTPS also refused missing or unregistered certificates, use of a receive-only grant, missing or cross-site origin, a non-JSON content type and invalid geometry. [Outsider browser](browser-outsider.png) · [Statuses](walkthrough.json) |
| CoT submission | A receive-only identity's ordinary frame did not reach an `ops` receiver. A separate identity with legitimate `ops` send access could relay a fresh ordinary frame. Its attempts to replace the server's UID, publish a reserved child UID, disguise the UID with an XML character reference, or send a forced delete targeting the object were suppressed. |
| Reconnect and restart | Active contents replayed with their original expiry. A receiver revoked while disconnected received no objects after reconnect and its HTTPS snapshot was empty. When the map feed was down, the browser dropped remote rows and markers. The coordinator's private draft survived the outage. |
| Withdrawal and expiry | Another sender and a creator without send access got 403. An outsider got 404. A creator with send access withdrew the polygon from the inspector and it disappeared from both browsers. Separately named copies of all three kinds expired while a receiving socket was connected. That socket received a forced delete for each. After restart, a receiver got delete frames for ended UIDs and active frames only for the survivors. |

## Native rendering and reference-server gaps

The pinned native build is [ATAK-CIV 5.5.1.8](https://github.com/TAK-Product-Center/atak-civ/releases/tag/5.5.1.8) at source commit `7d583c8834f7f432da8dfc4a1e7c61d7df65e846`. The installed APK reported `5.5.1.8 (7f381e4d)`, versionCode `1761249075`, and SHA-256 `cbb51757d8adaa5c24186d17153472c7a6df40f3c923aa9b5d8f3c69f748d007`. It launched on a clean Android 15 arm64 emulator (Android image `AE3A.240806.036`, Emulator 37.2.12.0) and stopped at first-run EULA acceptance. The emulator reached this prompt before stream configuration. **Actual native rendering, reconnect behavior and removal stay open for all three kinds.** The raw-CoT results above establish delivery to a TLS socket.

The pinned [ATAK forced-delete importer](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atakmap/android/cotdelete/CotDeleteImporter.java) handles associated shapes. ATAK’s shape and route constructors set an archive flag, and the drawing importer has a persistence path. Native restart and forced-delete handling need a display check for both types. The server rechecks receive authorization on every replay. Any previously delivered copy is under the recipient’s control. [DrawingShape](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atakmap/android/drawing/mapItems/DrawingShape.java#L58) · [Route](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atakmap/android/routes/Route.java#L539) · [DrawingImporter](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atakmap/android/drawing/importer/DrawingImporter.java#L63)

The OTS 1.7.0 comparison also remains open because neither local Docker context had a reachable daemon for the disposable reference stack.

## Reproduction

From the checkout root on macOS with Rust 1.94.1, Python 3.14.7, Node 24.21.0, pnpm 12.5.1, Chrome and OpenSSL 3:

```sh
cargo build --locked
pnpm --dir tools/browser-map install --frozen-lockfile --ignore-scripts
pnpm --dir tools/browser-map build
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/shared_objects.py \
  target/debug/rusty-tak --openssl /opt/homebrew/opt/openssl@3/bin/openssl \
  --evidence /tmp/atlas-sharing
```

The harness creates temporary stores and identities and waits about a minute for the expiry check. Pass `--raw-only` to replay the source-derived fixtures over CoT without Chrome, or `--kind polygon`, `--kind route` or `--kind location` to scope the receive check.

For the manual native observations, add `--native-checkpoints` and use two newly configured, disposable ATAK instances. The harness prints how to attach each emulator over ADB reverse and creates a truststore plus separate PKCS#12 identities for the receiver and outsider. Configure the ATAK stream with the printed address and identity. Navigate to roughly 35.000, −110.000 and record the map and overlay at each pause. Confirm the outsider sees no items, the receiver can inspect the three types and their locations, and expiring or withdrawn fixtures disappear. Use a receiver still holding `ops` receive to check forced-delete replay and a separate disconnected receiver for the revocation case. Record the device builds, timestamps and actual screenshots. The PKCS#12 generation and pause sequence were exercised without native connections.

## Checks

- `cargo fmt --all --check`, `cargo test --locked`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo build --locked`
- Frozen pnpm install and `pnpm --dir tools/browser-map build`
- `shared_objects.py` authenticated Chrome, HTTPS and XML CoT lifecycle, including a preexisting version-1 point store
- `check_isolation.py … --browser-channel chrome` track, authorization and imagery regression
- Full `shared_points.py` walkthrough passed with desktop and handheld placement, sharing, channel filtering, reconnect, restart, withdrawal, a five-minute expiry and late join. The raw point removal arrived 95 ms after its stated expiry.
