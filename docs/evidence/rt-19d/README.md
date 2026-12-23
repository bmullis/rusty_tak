# RT-19d native marker XML download

On December 11, 2026, ATAK-CIV 5.6.0.12 / Data Sync 3.7.4 rendered BEFORE
and AFTER through native mission item downloads against both OTS 1.7.0 and
fixed Rusty TAK. Both recovered mission membership and history after an app
restart. Both retained the removed BEFORE marker on the local map. RT-19
remains open for the other workflows and client builds.

## Failure and authorization decision

Evidence-only PR #2 recorded native `GET /Marti/api/cot/xml/<uid>` returning
an empty 404 on `115df4d`, although mission `/cot` could return its XML.
This independent branch starts at verified `origin/main`
`115df4d6a22b72ff9d9cd901c5672c8f964afca8`; it does not depend on PR #2.
The compiled HTTPS regression in [tests/missions.rs](../../../tests/missions.rs)
reproduced `left: 404, right: 200` before implementation.

The dispatcher lacked the per-item route. Mission ingestion already records
events by authenticated author and snapshots the original XML on attachment.
The new route returns that attached event, without an `<events>` wrapper,
as `application/xml`. It does not search arbitrary author-staged events.
The authenticated certificate must be enabled, currently subscribed to an
active item's mission, and have current receive permission on its channel.
Those checks and snapshot lookup share one database transaction. A supplied
Bearer token must also match that identity and a granting mission. If a UID has
different XML in multiple eligible missions, a request without a token returns
409 Conflict. Identical eligible snapshots can be served without a token.
The route decodes a single raw path segment once, preserving literal plus
and accepting a percent-encoded slash. No schema or stream changes are required.

Removal revokes future downloads through that mission; another active,
authorized mission can still grant access. Unsubscription and channel/device
revocation also take effect on subsequent requests. Previously downloaded local
map items are not deleted by this endpoint.

The [live OTS probes](ots-access.json) deliberately pin a safer divergence:
OTS served the removed item, an item after the subscriber's channel memberships
were removed, and even a request without a client certificate. Rust's
[equivalent probes](rust-access.json) return 404, 404, and 401 respectively.
Unknown UIDs return 404 on both; authorized active items return 200.
The OTS probe removed the disposable recipient's `groups_users` rows only after
its map observations. Rust's probe removed the disposable recipient's channel
membership only after its map observations. Neither changes reference containers.
Host HTTPS probes verified the CA and `localhost` hostname; Rust's successful
AFTER response was byte-for-byte equal to [the published event](rust-after.xml).

## Pins and isolation

- Server implementation exercised on the emulator: `3af159f`. Rust 1.94.1,
  debug binary SHA-256
  `6e620927c6922199f83cdee90c80b08314fc08f0734779d7ba23320a9196598c`.
- Compiled HTTPS regression after review: `2d52306`, Rust 1.94.1, debug binary
  SHA-256 `158a1658996f7e2becbce9d6a78bb3e2a2e66461fc6132391276716d358956ff`.
  The revised binary was exercised in the integration tests after AVD restoration.
  The native screenshots and app HTTP logs come from the earlier binary.
- OTS installed version 1.7.0, image
  `ghcr.io/brian7704/opentakserver@sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`.
  RabbitMQ and Nginx use [fixture pins](../../../tools/ts/reference/rebuild_ots.ts)
  and [HTTPS fixture pins](../../../tools/ts/reference/https_reference.ts).
- Existing `rusty_tak_mission_qa` AVD, Android 15 `arm64-v8a`, explicitly targeted
  as `emulator-5560`. Started stopped with `-gpu swangle -no-snapshot -no-window`
  and the existing `/sdcard/atak/opengl.broken` flag. Production APKs were not
  replaced or modified. [Pulled APK hashes and installed versions](apk-pins.json)
  match the [previous pins](../rt-19/mission-client/README.md#emulator-sideload-on-december-10-2026).
- A fresh disposable CA and distinct owner/subscriber certificates were used
  on both servers. Both identities had the `__ANON__` channel; Rust additionally
  bound the native subscriber UID through its operator CLI. The native UID is
  redacted from published evidence. No physical Pixel operations occurred.
- Loopback-only OTS CoT/HTTPS ports 35489/35443 and Rust 36489/36443. The native
  connection remained named `RT19D NATIVE`, using `localhost:35489:ssl` and API
  port 8443; ADB reverse selected the actual server. Old native feed caches
  sharing localhost produced unrelated 404s after switching servers.

All target publication happened while ATAK was force-stopped and the emulator's
reverse-route inventory was empty. Owners sent archived points over their
authenticated **server** stream, disconnected, and attached the UIDs over HTTPS.
No target XML was injected directly into ATAK or resent over its live stream.
The native baseline uses an authorized common channel; outside-channel denial
is covered by the compiled HTTPS regression and the final live revocation probe.

## Native observations

OTS used `RT19D-OTS`, `rt19d-ots-before` / `D-OTS-BEFORE` at (35.0000, -110.0000)
and `rt19d-ots-after` / `D-OTS-AFTER` at (35.0100, -110.0000).
Rust used `RT19D-RUST` with distinct corresponding UIDs/callsigns at
(35.1000, -110.0000) and (35.1100, -110.0000), avoiding cached OTS map points.
Exact [OTS BEFORE](ots-before.xml), [OTS AFTER](ots-after.xml),
[Rust BEFORE](rust-before.xml), and [Rust AFTER](rust-after.xml) fixtures retain
the synthetic published XML, including archive and remarks details.

Overlay Manager → Feeds → **Download & sync** subscribed to each mission.
Map Items showed BEFORE as **Available**. Selecting its row and approving
**Download** requested `/Marti/api/cot/xml/<uid>`; selecting the downloaded
row centered the rendered marker. This was repeated for AFTER after reconnect.

| Observation | OTS 1.7.0 | Fixed Rust |
| --- | --- | --- |
| Native BEFORE download | 200; [rendered map](ots-before.png) | 200; [rendered map](rust-before.png) |
| Reconnect subscription / snapshot | Automatic 201 / 200 | Automatic 201 / 200 |
| Reconnect history | 200, `secago=95`; [dashboard](ots-history.png) | 200, `secago=54`; [dashboard](rust-history.png) |
| Mission membership after reconnect | AFTER only | AFTER only |
| Automatic AFTER map import | Not observed; remained Available | Not observed; remained Available |
| Explicit native AFTER download | 200; [rendered map](ots-after.png) | 200; [rendered map](rust-after.png) |
| Removed BEFORE locally | [Persists beside AFTER](ots-both.png) | [Persists beside AFTER](rust-both.png) |

The [native HTTP capture](native-http.log) records the actual app responses,
including Rust's separate subscriber-list and mission-log 400s. No second
**Download & sync** tap was needed after reconnect. The screenshots distinguish
the single mission member from two locally rendered map items.

The [owner/probe record](http-probes.json) preserves setup and runtime failures.
OTS mission creation first needed the owner's EUD binding. OTS removal initially
returned 401 without a mission token; the app was briefly relaunched after the
offline add, then disconnected again before the successful token-authenticated
removal. Thus OTS's two mutations occurred during separate offline intervals;
the final reconnect recovered both. Rust completed both mutations with 200 in
one offline interval. Neither interval broadcast target events to ATAK.

Other setup retries: Android's WebView update caused the initial app exit.
The first disposable trust-store import left HTTPS without a usable CA anchor;
reimporting the same ZIP filename did not re-extract updated certificates.
Removing the old localhost connection and importing a fresh filename containing
the reference fixture's trust store resolved HTTPS discovery. The two older
non-localhost stream entries were disabled. Force-stop/relaunch once prompted
**Load Plugins**, which was accepted. These setup retries are not route failures.

## Restoration, validation, and remaining scope

Before boot, a restricted copy-on-write backup preserved the entire stopped AVD
and its `.ini`. After capture the Orca helper stopped, the two test reverse routes
were removed, the empty route inventory was verified, and the emulator shut down.
The AVD was restored from backup: **all 23 regular files match SHA-256 and modes**,
and its `.ini` is unchanged. The final ADB inventory contains no QA emulator.
This restores all app settings, credentials, cached map items, APK/WebView state,
and the initially stopped state. See [restoration.json](restoration.json).

Only the disposable Rust process and dedicated OTS Compose project were stopped;
the project volumes were removed. All four test ports are closed and the four
pre-existing reference containers remain running. Restricted backups, test state,
credential bundles, pulled APKs, raw device logs and full screenshots were
deleted after sanitized artifacts were inspected. No restoration exception remains.

`cargo test --locked --offline` passed: 60 tests, one optional ignored test.
`cargo fmt --check`, `cargo clippy --locked --offline --all-targets -- -D warnings`
and `git diff --check` passed. The client-facing mission regression covers original
XML preservation despite another author's same UID, staged-but-unattached and
unknown UIDs, no certificate, outside-channel identity, invalid/wrong-identity
tokens, removed membership, unsubscribe, revoked channel, and disabled device.
The review regressions verify literal and encoded plus, encoded slash and space,
single decoding, malformed escapes, identical and conflicting visible XML, token
selection for both missions, and resolution after one snapshot is removed.
All eight cropped screenshots were visually reviewed; PNG metadata was stripped,
and crops exclude self-location and unrelated content. Local links and text
artifacts were checked for credentials, native device identifiers and private URLs.

The standards/spec review was performed in this worker, as dispatched without
helper agents: authenticated identity, snapshot ownership, current access checks,
original details, narrow routing scope and regression coverage were checked.
Remaining scope: continuous reconnect without app restart, older ATAK 5.5.1.8,
other CoT types/expiry policies, native mission deletion, subscriber-list/log
routes and the remaining RT-19 content workflows. This result qualifies only
the pinned client pair and archived point-marker download path.
