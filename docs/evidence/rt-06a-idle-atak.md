# RT-06a — idle sessions and ATAK heartbeat, 2026-12-09

## Diagnosis and scripted checks

The frame deadline included time before any event bytes arrived. The new
`idle_authenticated_recipient_survives_frame_timeout_and_receives_fresh_event`
test reproduced the failure through the real mTLS listener: with a 300 ms
frame timeout, the authenticated recipient closed after about 311 ms of
silence, and its subsequent read failed with `UnexpectedEof`. Command:

```sh
cargo test --locked --test mtls idle_authenticated_recipient -- --nocapture
```

The parser now signals the first markup byte of each frame, including buffered
read-ahead. That starts a fixed completion deadline. Idle time and discarded XML
whitespace do not start it; subsequent partial reads do not renew it. XML
declarations, comments and processing instructions belong to the following
frame and are bounded with it. Socket polling still releases the TLS mutex so
the bounded writer can deliver to an idle recipient.

Regression coverage uses separate generated certificates and ephemeral loopback
ports. It verifies 700 ms silence and another 700 ms after whitespace against
a 300 ms frame budget, then delivery on that same connection; buffered `<`, XML
declaration and comment prefixes expiring after idle and releasing the only
connection slot; and the existing trickle, queue-overflow and graceful-shutdown
tests. One peer's timeout removes only its own session.

## Second failure: client heartbeat

The first Pixel trial with only the deadline fix opened session
`bf69-1a25d17ef2a-0` at 23:16:19.379Z. An initial marker was sent once at
23:16:42.552Z and appeared at `12S WD 91253 73499`. The session closed at
23:17:07.606Z, 48.227 seconds after opening. Device logs reported pings after
15, 19 and 24 seconds without inbound data, then **client-initiated** reconnect
after 25 seconds. Device and host clocks differed by roughly 1.4 seconds;
durations above use only the host audit clock. This trial did not satisfy the
fresh-update-after-idle criterion. Original USB mapping was restored before
the heartbeat implementation was added.

The pinned OTS source, commit
`9133c42f40a5519c77469fa03013b0fb1e54f9bf`, handles `type="t-x-c-t"`
in [`client_controller.py`, `handle_cot` and `pong`](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/eud_handler/client_controller.py#L333).
It constructs a `t-x-c-t-r` event but actually sends `event.encode()`: an echo
of the incoming ping, only on the originating socket, before channel routing.
A live probe against the existing OTS 1.7.0 QA listener confirmed this exact
behavior over verified TLS 1.3. See [reference exchange](rt-06a-reference-heartbeat.json)
and [Rusty TAK exchange](rt-06a-rust-heartbeat.json). Reproduce with the private
CA directory described in [reference setup](../reference-server.md):

```sh
RT06_CA_DIR="$REF/data/ca" python3 docs/evidence/rt-06a-heartbeat.py 18089
RT06_CA_DIR="$REF/data/ca" python3 docs/evidence/rt-06a-heartbeat.py 26089
```

Rusty TAK now echoes complete root-level `t-x-c-t` events only to the sending
session, retaining original XML bytes. It does not fabricate a different pong
type or broadcast control traffic. The reply uses the same bounded queue,
write deadline and writer authorization checks as other traffic; queue failure
closes that session. Authentication, frame size and partial-frame deadlines
apply before heartbeat handling. No encoding negotiation was added.

`authenticated_heartbeat_reply_is_session_local_and_preserves_relay` failed
before this change with `missing session heartbeat reply` / `WouldBlock`.
It now verifies the reply after idle and split input, no heartbeat delivery to
another authenticated session, and unchanged ordinary relay even when a nested
detail element carries the heartbeat type.

## Build and validation

Darwin arm64, rustc 1.94.1 (`e408947bf 2026-03-25`), Cargo 1.94.1
(`29ea6fb6a 2026-03-24`). All 25 integration tests passed, including 13 mTLS
tests; unit/doc-test targets contained no tests. The following passed:

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo fmt --all -- --check
cargo build --locked
git diff --check
```

Clippy initially caught a deprecated quick-xml decoding call in the heartbeat
implementation; it was replaced with the supported normalized attribute API
and all checks rerun. QA debug executable SHA-256:
`fb9e22ae7968d021214b99e2ee7435c88cbd19b6925925e060ba81f6da928291`.

## Pixel configuration and final run

The coordinator reserved the Pixel for this worker. The installed ATAK-CIV
version was again `5.5.1.8 (7f381e4d)`, versionCode `1761249075`, and installed
APK SHA-256 was
`cbb51757d8adaa5c24186d17153472c7a6df40f3c923aa9b5d8f3c69f748d007`.
The existing distinct Android and sender credentials, CA-only admission and
single broadcast channel matched RT-06. The server used its default ten-second
frame deadline on isolated host `127.0.0.1:26089`; the original QA OTS listener
remained at 18089. This does not qualify managed channels or protobuf.

The [RT-06 server/startup procedure](rt-06-atak-map.md#commands-and-procedure)
was repeated with this worktree's binary. Only device port 18089 was reversed
to host 26089. ATAK retained `localhost:18089:ssl`, its original description,
trust and identity. On each restart the battery hint was dismissed and the
request to always run in background was denied. No permissions were altered.

The historical PyTAK 7.6.1 sender `rt-06-send.py` (removed in RT-52; preserved
in git history) sent each update exactly once,
using the private QA Python 3.12 environment. There were no marker retries or
periodic marker sends during the observation. The synthetic UID remains
`rustytak-rt06-001`, callsign `RT06-001`. UID evidence comes from transmitted
fixtures; the recipient UI exposes callsign and coordinates.

| Observation | Host UTC time | Evidence |
| --- | --- | --- |
| Android session `e80b-1a25d1b7c85-1` opened | 23:20:12.181 | [Sanitized audit and monitor log](rt-06a-session.log) |
| Initial marker at (35.0000, −110.0000) | 23:20:41.094 | [Fixture](rt-06a-event-1.xml), [marker](rt-06a-marker-1.png), [coordinate `12S WD 91253 73499`](rt-06a-coordinates-1.png) |
| Fresh update at (35.0100, −110.0200) | 23:21:55.441 | [Fixture](rt-06a-event-2.xml), [marker](rt-06a-marker-2.png), [coordinate `12S WD 89417 74590`](rt-06a-coordinates-2.png) |
| Same Android session closed during deliberate listener shutdown | 23:22:17.109 | [Sanitized audit and monitor log](rt-06a-session.log) |

The update was sent **103.260 seconds after session opening**, with **74.347
seconds between marker sends**, and its changed coordinate appeared on that
same connection. The same Android session remained open for
124.928 seconds, until explicit teardown. The other three connections in the
log are the scripted heartbeat probe and two single-shot sender sessions.
There was no Android reconnect during the test. Monitor counts reconciled to
four accepted/four closed connections and nine delivered/nine attempted
deliveries, zero dropped. [Device logs](rt-06a-device-connection.log) showed heartbeat attempts every roughly
15 seconds, including local 16:20:57.636, 16:21:12.739, 16:21:27.836 and
16:21:42.925; unlike the first trial, they did not escalate to a 25-second
reconnect. This verifies idle application service with ordinary heartbeat
traffic, not a claim that ATAK transmits no bytes while idle.

Evidence screenshots were obtained with `adb exec-out screencap -p` and cropped
in memory with Pillow. Only marker `(450,300,1120,800)` and search-row
`(1330,315,2200,450)` crops from the 2424×1080 display are retained. They omit
device self-location, callsign, status bar and relative-distance fields. No
full-screen image or UI dump is committed.

## Restoration and integration

`adb reverse tcp:18089 tcp:18089` restored the original mapping before stopping
the isolated listener. `adb reverse --list` then showed exactly
`tcp:8083 → tcp:8083` and `tcp:18089 → tcp:18089`. Port 26089 was confirmed
absent from the listener inventory. All four `rustytak-reference` containers
remained up. ATAK logged reconnection to the restored OTS endpoint at local
16:22:33.867. Client connection preferences and identities were never edited;
no Android permission was granted or changed. Temporary inspection crops and
UI dumps were removed. Only cropped synthetic evidence survives in the repo.

Integration overlap with RT-28a is `src/lib.rs` (frame-start callback) and
`src/relay.rs` (deadline and session-local heartbeat dispatch). Preserve both
when integrating XML/protobuf negotiation. Heartbeat type detection reads the
root XML attribute, not event UID or substring matches in detail data. Routing
identity still derives from the authenticated session.

## Integrated verification

The combined relay sends the session-local reply through the bounded writer and rechecks device authorization before writing. Data events retain their directional channel checks. A regression verifies heartbeat delivery after channel membership removal. All 30 locked tests, formatting and Clippy passed with the profile HTTPS route mounted. The device observation above used the worker build.
