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

## Observed in ATAK-CIV

[ATAK-CIV 5.5.1.8](https://github.com/TAK-Product-Center/atak-civ/releases/tag/5.5.1.8) reported version `5.5.1.8 (7f381e4d)` and versionCode `1761249075`. The APK SHA-256 was `cbb51757d8adaa5c24186d17153472c7a6df40f3c923aa9b5d8f3c69f748d007`. Tests used a disposable, account-free Android 15 arm64 emulator (image `AE3A.240806.036`, Emulator 37.2.12.0). After approval, the EULA was accepted in the emulator. ATAK connected to the disposable Rusty TAK listener over ADB reverse with a freshly issued client certificate and a local CA truststore. The emulator's position was set to a synthetic location within the exercise area.

| Check | Native observation |
| --- | --- |
| Raw source exchange | ATAK displayed the closed, filled cyan polygon, three labeled blue waypoints connected by two segments, and a camera-style icon labeled ATLAS LOCATION. [Native map](native/raw-map.png) |
| Browser shares | ATAK drew all three browser-authored items. Its Overlay Manager showed the polygon and route by name and listed the Location at `12S WD 90889 73054`. The route's map labels were WP 1, WP 2 and WP 3. [Native map](native/map.png) · [Overlay Manager](native/overlay.png) · [Matching browser and CoT run](native/original-walkthrough.json) |
| Live withdrawal and expiry | ATAK removed the browser's ATLAS POLYGON on withdrawal. An ordinary CoT positive control used the same name in this run and briefly obscured the withdrawal visually. The native removal log identifies the browser event and distinguishes the control's UID. The harness now gives the control a distinct name and removes it. All three separately named EXPIRING items disappeared from Overlay Manager when the shared stale time was reached, and stayed absent after the server restarted. [Before expiry](native/expiry-before.png) · [After expiry](native/expiry-after.png) · [Device log](native/device.txt) |
| Receive access and active replay | After `ops` receive was revoked while ATAK was stopped, three newly published REPLAY objects stayed absent after reconnect. A Location sent on the still-authorized `logistics` channel appeared as a connection control. Restoring `ops` receive and restarting ATAK brought all three REPLAY objects into Overlay Manager. This used the same native certificate across the grant changes. [No access](native/no-access.png) · [Logistics control](native/logistics.png) · [After access restored](native/replay.png) · [Replay fixtures](native/replay-fixtures.json) |
| Previously delivered content | Revoking receive again after the REPLAY items had been displayed left the previously delivered polygon and route in ATAK's local archive. The Location disappeared after the app restarted. The server did not replay the protected objects. [Local archive after revocation](native/cached.png) |
| Missed withdrawal before the fix | While ATAK was stopped and still lacked receive access, the coordinator withdrew the three REPLAY objects. After the receive grant was restored, the first join deletes arrived at 09:39:18.645 local. ATAK finished publishing its saved state at 09:39:18.732 and displayed the cached polygon and route. [Objects retained before retry](native/before-retry.png) · [Device log](native/device.txt) |
| Missed withdrawal after the fix | A restarted Rusty TAK with the same test store retried the object deletes once, five seconds after server-side session establishment. ATAK again received the initial deletes before its archive finished loading, then processed the retries at 09:42:39.479–.488 local. Overlay Manager showed zero REPLAY results. The results stayed empty after another app restart with `ops` receive revoked again. The script confirmed that every retry has a fresh timestamp and a receive grant revoked after the first pass suppresses the retry. [After retry](native/after-retry.png) · [After app restart](native/after-restart.png) · [Device log](native/device.txt) · [Scripted results](walkthrough.json) |

Native caches can retain content already delivered to a previously authorized device. Rusty TAK checks current receive access on both deletion passes and cannot retract a recipient's copy during revocation. The retry was observed on the pinned emulator. Other TAK builds and startup timings remain unverified. The OTS 1.7.0 comparison remains open because neither local Docker context had a reachable daemon.

## Review follow-up

The follow-up to `a1b6d8a` used Rust 1.94.1, Chrome 158.0.8127.108, Playwright 1.58.0 and disposable SQLite stores and loopback mTLS listeners.

| Finding | Check and result |
| --- | --- |
| Bounded reconnect deletes | Both SQLite queries return at most 16 rows per page, bounding the batch held in memory. A deterministic fixture traversed 35 early withdrawals across page boundaries. The writer test kept a one-slot live queue continuously ready and observed active-object catch-up, the initial delete, and the delayed delete each making progress after a burst of four live deliveries. A separate test verified that the writer stops replay on a disconnected session. The browser/CoT walkthrough received the delayed deletes with fresh timestamps and verified that revocation after the initial pass suppressed the retry. |
| CoT UID authority | An ordinary client frame with a reference to a managed object arrived byte for byte. Two Rust XML servers with separate point stores and pinned peer certificates forwarded a managed route and its forced delete unchanged. The runner verified the pinned sender's current grant on the configured channel, denied a receiver on the peer's other channel, and rejected local object, waypoint and delete identities from the pinned peer. |
| Geometry colors | MapLibre paint and CSS marker and row colors use the same semantic palette in `tokens.css`. The Chrome walkthrough rendered the three shapes with the existing colors. |
| Withdrawal horizon | A clocked fixture verified that an early withdrawal still replayed on both object passes after 24 hours and through the original seven-day expiry. It also verified the separate 24-hour post-expiry window and the historical Spot Map cutoff. |
| Draft recovery | Chrome kept the polygon vertices, name, lifetime and selected channel through a reconnect with no send grants. Share stayed disabled after a different send grant returned and enabled after the selected grant returned. The Spot Map placement walkthrough also verified that its revoked selection stays visible and disabled. |

The scheduler follow-up passed `cargo test --locked --lib relay::tests` and `cargo test --locked --test shared_points --test mtls`. The listener checks exercised current grants, pinned federation and slow-recipient disconnects over disposable loopback mTLS.

[Review browser and CoT results](review-walkthrough.json). The existing native screenshots show the earlier ATAK session. The longer eligibility window was exercised with a fixed server-side clock fixture. This follow-up did not rerun ATAK, OTS or official TAK federation v2.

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

For the manual native observations, add `--native-checkpoints` and use two newly configured, disposable ATAK instances. The harness prints how to attach each emulator over ADB reverse and creates a truststore plus separate PKCS#12 identities for the receiver and outsider. Configure the ATAK stream with the printed address and identity. Navigate to roughly 35.000, −110.000 and record the map and overlay at each pause. Confirm the outsider sees no items, the receiver can inspect the three types and their locations, and expiring or withdrawn fixtures disappear. Use a receiver still holding `ops` receive to check forced-delete replay and a separate disconnected receiver for the revocation case. Record the device builds, timestamps and actual screenshots. For the observed run, the PKCS#12 files were referenced from an ATAK preference file and imported through Tools → Import → Local SD. Restarting ATAK loaded the credentials and established the stream. The screenshots are crops of the emulator map and Overlay Manager. The device log times are local MST.

## Checks

- `cargo fmt --all --check`, `cargo test --locked`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo build --locked`
- Frozen pnpm install and `pnpm --dir tools/browser-map build`
- `shared_objects.py` authenticated Chrome, HTTPS and XML CoT lifecycle, including a preexisting version-1 point store, authorization at delayed removal, and actor classification in the audit log
- `check_isolation.py … --browser-channel chrome` track, authorization and imagery regression
- Full `shared_points.py` walkthrough passed with desktop and handheld placement, sharing, channel filtering, reconnect, restart, withdrawal, a five-minute expiry and late join. The raw point removal arrived 95 ms after its stated expiry.
