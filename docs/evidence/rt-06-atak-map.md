# RT-06 ATAK map observation — 2026-12-09

The pinned QA Pixel displayed a synthetic marker delivered through Rusty TAK,
then visibly updated the same marker's coordinate after a fresh location change.
Both display acceptance criteria were observed. A recurring stream disconnect
remains an interoperability gap: this run does **not** qualify stable continuous
ATAK service.

## Pinned combination and configuration

- Rust source: `b606f59800ca8aaad667ebfa5407106c4907c756`, unchanged by this run.
  `cargo build --locked` succeeded; debug executable SHA-256
  `ec9fcf61c4a384fde9ec9fcbb8fe3bac9eef65fdfa89f213773602f8b6225327`.
  Darwin arm64, rustc 1.94.1 (`e408947bf 2026-03-25`), Cargo 1.94.1
  (`29ea6fb6a 2026-03-24`).
- Installed ATAK-CIV `5.5.1.8 (7f381e4d)`, versionCode `1761249075`, checked
  using `adb shell dumpsys package com.atakmap.app.civ`. SHA-256 calculated
  directly on the installed `base.apk`:
  `cbb51757d8adaa5c24186d17153472c7a6df40f3c923aa9b5d8f3c69f748d007`.
- Sender: PyTAK 7.6.1 in the existing QA Python 3.12 environment, using
  `protocol_factory`, hostname verification and CA verification enabled.
- Reused the [private reference runtime](../reference-server.md)'s localhost
  server certificate, CA, `rustytak-sender` certificate and existing distinct
  `rustytak-android` identity imported into ATAK. No credentials were reissued.
  Rusty TAK ran with CA-only admission and its one broadcast channel, without
  `--device-store`; both identities could send and receive. This is not a
  managed-device or channel-isolation qualification.
- Rusty TAK listened only on host `127.0.0.1:26089`. Device port 18089 was
  temporarily reversed to host 26089. ATAK retained `localhost:18089:ssl`,
  description `OpenTAKServer_localhost`, with its existing trust and identity.
  OTS 1.7.0 and all four `rustytak-reference` containers remained running on
  their original ports throughout.

## Commands and procedure

Build and start the isolated server, with `RT06_CA_DIR` pointing at the existing
private reference runtime's `data/ca` directory:

```sh
cargo build --locked
target/debug/rusty-tak --bind 127.0.0.1:26089 \
  --cert "$RT06_CA_DIR/certs/localhost/localhost.pem" \
  --key "$RT06_CA_DIR/certs/localhost/localhost.nopass.key" \
  --client-ca "$RT06_CA_DIR/ca.pem"
```

Record `adb reverse --list`, then route only the QA CoT port and restart the
existing app to establish a fresh connection:

```sh
adb reverse tcp:18089 tcp:26089
adb shell am force-stop com.atakmap.app.civ
adb shell am start -n com.atakmap.app.civ/com.atakmap.app.ATAKActivityCiv
```

ATAK's startup battery-optimization hint was dismissed and the Android request
to always run in the background was denied. No permissions were granted or
changed, and no app was installed or reinstalled.

The historical reproduction sender `rt-06-send.py` (removed in RT-52; preserved
in git history) created the same synthetic fields with fresh timestamps and
wrote its fixture under `/tmp`. Use the pinned PyTAK environment's Python and
exported `RT06_CA_DIR`:

```sh
python docs/evidence/rt-06-send.py 1
python docs/evidence/rt-06-send.py 2 20
```

The evidence-producing run used a temporary equivalent sender: event 1 was
sent once at 23:09:53.553Z while ATAK was disconnected and did not appear.
It was regenerated and sent at 23:10:37.153Z during an established connection,
then appeared in Overlay Manager search `RT06-001`. Event 2 was first sent at
23:11:04.526Z; the next screenshot still showed event 1. The identical event-2
bytes were then resent 20 times, one second apart on new authenticated sender
connections, spanning the recipient's reconnect cycle. The coordinate visibly
changed during that batch. The exact successful attempt within the batch was
not instrumented. The reproduction script folds event-2 generation and retries
into one invocation; it does not overwrite the retained historical fixtures.

For each state, select the search result to center the map, dismiss its radial
menu by tapping blank map space, and capture the marker and search-row coordinate.
Screenshots were obtained with `adb exec-out screencap -p`, decoded in memory
and cropped with Pillow. Retained crops are marker `(450,300,1120,800)` and
search row `(1330,315,2200,450)` in the 2424×1080 landscape screenshot.
They omit the device self-location, callsign, status bar and relative bearing /
distance fields. No full-screen image or UI dump is committed.

## Expected and actual display

Both events use synthetic UID `rustytak-rt06-001`, callsign `RT06-001`, type
`a-f-G-U-C`, and a 15-minute stale time. No prior reference event used that UID.

| State | Transmitted UTC time and location | Actual ATAK coordinate | Cropped evidence |
| --- | --- | --- | --- |
| Initial delivered event | 23:10:37.153Z; 35.0000, −110.0000 | `12S WD 91253 73499` | [Marker 1](rt-06-marker-1.png), [coordinate 1](rt-06-coordinates-1.png), [fixture 1](rt-06-event-1.xml) |
| Fresh update, same UID | 23:11:04.526Z; 35.0100, −110.0200 | `12S WD 89417 74590` | [Marker 2](rt-06-marker-2.png), [coordinate 2](rt-06-coordinates-2.png), [fixture 2](rt-06-event-2.xml) |

The expected observation was one matching callsign at the first synthetic point,
then a changed coordinate for that callsign after event 2. Both occurred. The
initial point matches the [reference run](../parity.md#reference-observations-on-2026-12-09)
coordinate, and the fresh second point establishes live delivery through the
isolated Rusty TAK listener rather than display of the previous TEST-001 cache.

**UID evidence source:** the retained sender XML fixtures, not an ATAK UI field
or exported recipient event. ATAK's observed UI exposed callsign and MGRS
coordinate only. Server audit output confirmed authentication and accepted CoT
frames but does not record UID. This run therefore does not independently prove
recipient-side UID preservation; the scripted RT-05 comparison covers that
separate property.

## Stream-lifetime gap

Rusty TAK repeatedly authenticated ATAK and accepted its announcement, then
closed the session about 10–11 seconds later with `Session closed: protocol,
transport or authorization failure`. ATAK reported `SSL Read fatal error` and
reconnected approximately 15 seconds later. For example, device logs show a
connection at local 16:10:04.634 and disconnection at 16:10:15.327 (UTC−07:00).
This affected the first attempted sends and required retrying event 2.

The likely cause is the default ten-second `frame_timeout` in `src/server.rs`
and the deadline started before every `reader.next()` in `src/relay.rs`, which
also bounds idle time before the next frame. This is a code-supported inference,
not a separately instrumented root-cause proof. No server code or timeout was
changed to obtain this result. A follow-up should demonstrate a pinned ATAK
connection surviving ordinary idle periods and receiving a later fresh marker
without this reconnect cycle, while preserving bounds on partial frames.

## Restoration and checks

After capture, `adb reverse tcp:18089 tcp:18089` restored the original mapping.
`adb reverse --list` again showed exactly `tcp:8083 → tcp:8083` and
`tcp:18089 → tcp:18089`; the unrelated 8083 mapping was never changed.
Only the isolated Rusty TAK process was terminated, and a listener check
confirmed port 26089 was no longer listening. ATAK automatically reconnected to
the restored OTS endpoint at local 16:12:14.453; its log reports the original
`localhost:18089:ssl` connection as connected. All four OTS reference containers
remained up. No client connection preferences or identity settings were edited.

Private temporary inspection images, sender scripts/logs and the device UI dump
were removed. Only the cropped evidence and synthetic XML survive in this change.
The sender's optional crypto/aiohttp dependency warnings did not prevent its
verified TLS writes. Sender Python AST parsing and `git diff --check` passed.
No Rust implementation changed, so the Rust-change test/fmt/Clippy requirement
does not apply. The coordinator owns the backlog and final ticket checkbox
updates; the stable-stream follow-up remains open.
