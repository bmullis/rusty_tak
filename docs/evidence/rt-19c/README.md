# RT-19c native mission reconnect history

On December 10, 2026, ATAK-CIV 5.6.0.12 with Data Sync 3.7.4 caught up on both
offline changes after reconnecting to the fixed Rusty TAK binary. The
[previous comparison](../rt-19/mission-reconnect/README.md) recorded HTTP 400
for the same native history query shape and a stale dashboard.

## Reference and compiled HTTPS checks

An authenticated subscriber compared the complete `data` array against a
baseline with no `secago` parameter on the pinned [OTS 1.7.0
fixture](../../../tools/ts/reference/rebuild_ots.ts) (ported from `rebuild_ots.py` in RT-52). The reference returned
HTTP 200 and the identical one-entry history for `25`, `0`, `-1`, `abc`,
`1.5`, an empty value, and `9999999999999999999999999999`. Rusty TAK now
accepts `secago` as a compatibility hint and returns full history for those
queries. When an explicit `after` cursor is also present, the cursor still
selects the durable sequence suffix.

The [compiled HTTPS regression](../../../tests/missions.rs) initially
failed with HTTP 400 for the captured query. With the change, a subscribed
device retrieves the same history as the baseline request and an unrelated
certificate receives HTTP 404. Replaying the captured hint with an explicit
cursor returns the same missed additions and removals as the cursor alone.

## Native rerun

The [same Android 15 arm64 emulator and installed APKs](../rt-19/mission-client/README.md#emulator-sideload-on-december-10-2026)
connected to a fresh loopback Rusty TAK instance using separate owner and
subscriber certificates. The binary was built from `13bd38f` plus this
change with Rust 1.94.1. Its SHA-256 was
`ff31faa7ccd1fc950c368d1df3a381b0e2702b9c21efd237bf70b8dbf15824cc`.

The owner created mission `RT19C` and added `RT19C-BEFORE`. After Data Sync
showed it, ATAK was force-stopped and both reverse routes were removed. The
owner added `RT19C-AFTER` and removed `RT19C-BEFORE` over HTTPS while the
emulator had no reverse routes. Both mutations returned HTTP 200. After
the routes were restored and ATAK relaunched, Data Sync renewed the
subscription automatically with HTTP 201. The native
`changes?squashed=false&secago=24` request returned HTTP 200 and the client
processed four change entries.

- The [feed dashboard](after.png) showed the missed removal of `RT19C-BEFORE`
  and the missed update to `RT19C-AFTER`.
- The [Map Items panel](items.png) listed only `RT19C-AFTER` as Available.
- The [redacted client log](mission-http.log) records the native requests
  and response statuses.

The rerun used an app restart to reconnect. It covered feed history and
item selection. Map rendering and the separate subscriber-list and mission-log
routes remain outside this fix. The physical Pixel was untouched. The test
servers, emulator reverse mappings and external credential bundle copies
were removed.

`cargo test --locked --offline` passed with 60 tests and one optional ignored
test. `cargo fmt --check`, `cargo clippy --locked --offline --all-targets -- -D warnings`
and `git diff --check` passed.
