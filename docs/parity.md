# Server parity

A parity claim covers a capability, reference server version, client build and deployment configuration. The initial inventory below records upstream documentation reviewed on 2026-12-09. Version-specific observations follow the inventory; they do not qualify every workflow in a capability.

| Capability | Upstream evidence | First client-visible check |
| --- | --- | --- |
| CoT streaming | OpenTAKServer (OTS) lists TCP and TLS. CivTAK describes TLS for taky and TCP for FreeTAKServer. | Two authorized clients on a local TLS listener exchange a synthetic event and preserve its UID and location. |
| Client identity | OTS lists certificate enrollment and authentication. | A client enrolls and reconnects. A client presenting an untrusted certificate is denied. |
| Groups and channels | OTS lists groups and channels. | An authorized group member receives an event while a client outside that group receives none. |
| Data packages | OTS and both community listings describe package sharing. | A second authorized client retrieves a published test file with the original digest. |
| Mission sync | OTS lists Data Sync and the Mission API. | A subscribed client reconnects and receives a missed update. |
| Device profiles | OTS lists device profiles. | A matching client receives the assigned profile. |
| Client plugin catalog | OpenTAKServer 1.7.0 and pinned ATAK-CIV 5.5.1.8 SDK build. | Native compatibility labels, denied incompatible action, verified downloaded bytes and revoked-access denial observed on Rusty TAK. [Comparison evidence](evidence/rt-28d/native/README.md) |
| Team overview and last reports | Pinned ATAK-CIV 5.5.1.8 on Rusty TAK; WinTAK not available. | Browser and ATAK both keep a stopped teammate visible after its CoT stale time and distinguish it from current teammates. The browser enforces channel access on last reports. Visual convention and cleanup timing remain open. [RT-28i evidence](evidence/rt-28i/README.md) |
| Shared points with expiry | Pinned ATAK-CIV 5.5.1.8 on Rusty TAK; WinTAK not available. | A browser-created single-channel point reaches authorized ATAK and browser viewers and is replayed on join and reconnect only to current receivers. It is restored after a server restart with its original expiry, and is removed at expiry or on creator withdrawal. ATAK honors the forced delete and does not keep the non-archived marker across its own restart. [RT-28j evidence](evidence/rt-28j/README.md) |
| Shared polygons, routes and Locations | ATAK-CIV 5.5.1.8, Chrome 158 and Rusty TAK over local XML CoT. | Both rendered authorized shares. ATAK skipped new shares after revocation and could retain old polygon and route copies in its local archive. Live expiry and withdrawal removed the corresponding objects. A delayed delete retry cleared cached items on an authorized reconnect. The review follow-up exercised bounded replay, the longer withdrawal horizon and local UID authority on two Rust XML peers. ATAK and external references were not rerun for that follow-up. [Browser and native evidence](evidence/browser-map-sharing/README.md) · [Review verification](evidence/browser-map-sharing/README.md#review-follow-up) |
| Federation | Official TAK Server 5.7-RELEASE-14 local reference. | Bidirectional synthetic delivery, group denial and reconnect verified on a Rusty TAK-initiated v2 link under static group policy. Incoming v2 and multi-hop remain unverified. [Live wire results](evidence/rt-27a/README.md) |

[OpenTAKServer 1.7.0 overview](https://docs.opentakserver.io/) · [CivTAK community deployment listings](https://www.civtak.org/community-tak-server/) · [TAK Product Center server repository](https://github.com/TAK-Product-Center/Server)

For the first comparison, record the reference release or commit, client name and build, configuration, fixture, expected observation and actual result. Run comparisons against local instances. Track ATAK, WinTAK and iTAK results individually. Expand the inventory as additional workflows are selected.

## First milestone baseline

| Role | Pinned release | Selection |
| --- | --- | --- |
| Local reference server | [OpenTAKServer 1.7.0](https://pypi.org/project/OpenTAKServer/1.7.0/) | Matches the version of the overview used for the initial feature inventory. |
| Synthetic sender | [PyTAK 7.6.1](https://pypi.org/project/pytak/7.6.1/) | A scripted client can send the same CoT event to each server. |
| Android recipient | [ATAK-CIV 5.5.1.8](https://github.com/TAK-Product-Center/atak-civ/releases/tag/5.5.1.8) | Upstream tag points to commit `7d583c8834f7f432da8dfc4a1e7c61d7df65e846`. Record the installed APK build and digest at test time. |

Use separate test client certificates on the local TLS listener. Give the sender and recipient access to the same channel. Send a synthetic point with UID `rustytak-test-001`, callsign `TEST-001`, latitude `35.0000`, longitude `-110.0000`, and a fresh timestamp and expiry. Expect ATAK to display the marker at those coordinates and preserve the UID in its event data. Repeat against Rusty TAK with the same fixture. See the reference observations below. The Rusty TAK ATAK display run and scripted comparison are recorded separately below.

### Reference observations on 2026-12-09

- Installed the APK bundled inside the pinned ATAK SDK on a Pixel 9. Android reports version `5.5.1.8 (7f381e4d)`, versionCode `1761249075`. APK SHA-256 is `cbb51757d8adaa5c24186d17153472c7a6df40f3c923aa9b5d8f3c69f748d007`.
- Configured the QA app with precise and background location and all-files access. Imported the Android identity through Tools → Import → Local SD. ADB reverse connects device port 18089 to host port 18089 over USB. ATAK logged a valid client certificate for localhost.
- At 22:31:40 UTC, the PyTAK sender wrote a fresh event to the reference listener. OpenTAKServer recorded callsign `TEST-001`, UID `rustytak-test-001`, latitude 35.0 and longitude −110.0. This send preceded ATAK's connection.
- After the Pixel connected, PyTAK sent the marker again at 22:37:02 UTC. OTS recorded UID `rustytak-test-001` at (35.0, −110.0). On the Pixel, ATAK's Overlay Manager found `TEST-001` at MGRS `12S WD 91253 73499`. Selecting the result centered the map on the labeled marker. The screenshot is cropped to the marker and search result. [ATAK map evidence](evidence/test-001-atak.png)
- This run verifies marker delivery and display for the pinned reference combination. The UID was verified in the server record. The recipient UI exposed the callsign and coordinate. The subsequent Rusty TAK display comparison is recorded below.

### Scripted comparison on 2026-12-09 (RT-05)

[Evidence, repeatable command and raw frames](evidence/rt-05-scripted-exchange.md)
compare OTS 1.7.0 and Rusty TAK baseline
`48b077cd6b84421480492a54ba70bfb84a421890` using PyTAK 7.6.1 and a Python 3.14.7
recipient, fresh distinct certificates and equivalent two-client broadcast access.
Both delivered TEST-001 at (35.0000, −110.0000) in sequence order after EUD
announcements, then delivered a fresh event after recipient reconnect, with no
offline-event replay observed in the bounded window. OTS did not deliver before
the EUD announcements and rewrote XML attribute ordering; Rusty TAK delivered
before announcements and preserved event frames. These remain explicit parity
differences. This verifies only the scripted TLS exchange, not ATAK map display
on Rusty TAK or group isolation.

### Rusty TAK Android display on 2026-12-09 (RT-06)

[RT-06 evidence and cropped screenshots](evidence/rt-06-atak-map.md) record the
same pinned installed ATAK build and distinct QA identity through the USB tunnel
to Rusty TAK `b606f59800ca8aaad667ebfa5407106c4907c756`. ATAK displayed synthetic
RT06-001 at (35.0000, −110.0000), then updated its displayed coordinate after
a fresh event moved it to (35.0100, −110.0200). UID evidence in this run comes
from transmitted fixtures, not the recipient UI. Original client settings and
USB mapping were restored and ATAK reconnected to OTS.

The display check passed, but Rusty TAK repeatedly closed the Android stream
after about ten seconds and ATAK reconnected. Retrying across that cycle was
needed for the update; stable continuous Android service remains an open gap.
The report records the first unsuccessful sends and the likely idle/frame
deadline interaction without claiming a confirmed root cause or a fix.

### Scripted mission reconnect on 2026-12-09 (RT-13)

[RT-13 evidence](evidence/rt-13-mission-sync.md) compares pinned OTS 1.7.0 with
the compiled Rust server using generated identities, two synthetic marker frames
and a digest-addressed package. After disconnected add/remove/re-add operations
and process restart, the Rust subscriber reconstructs the reference's final UID
membership, marker details and package digest. Rust also retrieves the original
remaining event XML and enforces unsubscribe/channel/device revocation.

The exercised workflow is HTTPS polling, not native-client or live CoT push
qualification. OTS ignored the requested history start time, omitted the package
re-add transition, exposed history after unsubscribe, and returned an empty
`/cot` document for this attachment flow. Rust intentionally repairs those cases
and adds an exclusive durable `after` cursor. Upload-route, resource-UID and
token differences remain explicit in the report.

### Rusty TAK idle Android service on 2026-12-09 (RT-06a)

[RT-06a evidence](evidence/rt-06a-idle-atak.md) confirms the idle/frame deadline
interaction with a failing authenticated-client regression, then verifies the
fix while retaining absolute incomplete-frame deadlines. A second observed
cause was ATAK's client-side receive timeout; Rusty TAK now echoes XML
`t-x-c-t` heartbeats only to the originating session, matching the live OTS 1.7.0
reference. The same pinned ATAK session displayed a fresh coordinate update
103 seconds after opening and stayed connected until deliberate teardown at
125 seconds. This closes the RT-06 stable-stream gap for the exercised XML,
CA-only broadcast configuration; protobuf and managed channels remain separate.

## Native Android content qualification (RT-19)

[First RT-19 observations](evidence/rt-19/README.md) and the
[follow-up on f35a370](evidence/rt-19/followup/README.md) exercise pinned
ATAK-CIV 5.5.1.8 against OTS 1.7.0 and Rust. Native Rust package discovery and
retrieval now have cropped visual evidence, a complete downloaded archive
matching the fixture digest, and native success logs. OTS and Rust profiles
were imported through the native client, with app preference readbacks;
these are instrumented native exchanges, without UI preference screenshots.
Rust TAK v1 has retained negotiation logs, two native point readbacks and a
cropped synthetic marker display. Enrollment reaches both servers with valid
app-scoped trust: OTS signing succeeds, but Rust rejects the native CSR's final
newline (400; trimmed diagnostic replay 200). The
[native enrollment follow-up](evidence/rt-19b-native/README.md) verifies
enrollment and operator-initiated re-enrollment with newly issued credentials.

The [native mission reconnect comparison](evidence/rt-19/mission-reconnect/README.md)
used ATAK-CIV 5.6.0.12 and Data Sync 3.7.4 on a separate emulator. Both
servers renewed the subscription automatically and the feed listed only the
replacement marker after reconnect. OTS refreshed the feed history. Rust
originally returned HTTP 400 for the native `secago` history query. The
[RT-19c rerun](evidence/rt-19c/README.md) returned HTTP 200 on Rusty TAK. The
client displayed both missed changes and listed only the replacement marker.
The ATAK-CIV 5.5.1.8 mission workflow remains unqualified.

The [original marker comparison](evidence/rt-19/mission-marker/README.md) used
ATAK 5.6.0.12 and Data Sync 3.7.4. OTS 1.7.0 rendered both markers after explicit
downloads. The operator did not see either marker before its download. Rust
`115df4d` recovered mission membership and history but returned 404 for the
native per-item download before and after reconnect.

In the [RT-19d rerun](evidence/rt-19d/README.md), both OTS and fixed Rust served
the native item downloads. ATAK rendered BEFORE and AFTER on both servers and
retained the downloaded BEFORE marker on the map after it left the mission list.
Rust denied unauthenticated requests and downloads after item removal or channel
revocation in probes where OTS served the item. Other RT-19 workflows remain open.

## TAK version-1 encoding comparison (RT-28a)

The [live synthetic comparison](evidence/rt-28a-live/README.md) exercised the
adapted official TAK Server 5.7-RELEASE-14 build and Rusty integrated snapshot
`1d12eb6`. XML fallback, fresh-session negotiation and XML/protobuf exchange
preserved the fixture UID, nonzero point and unfamiliar detail on both.
The reference accepted a version-1 request after 65 seconds while Rusty kept
XML; after an unsupported request, bounded retries received no reference
response but succeeded on Rusty. Malformed-input handling also differs.
These are recorded compatibility gaps, not full parity. Build adaptations,
zero-valued protobuf compatibility and native-client qualification remain
explicit limitations in the linked evidence.

### Native enrollment follow-up

The pinned ATAK SDK build enrolled and re-enrolled through its native API on the QA Pixel. Both distinct leaves authenticated CoT sessions on Rusty TAK. The app log reported hostname verification off. Manual renewal and expiry-triggered behavior were not exercised. [Native enrollment evidence](evidence/rt-19b-native/README.md)
