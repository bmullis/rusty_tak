# RT-03 bounded session evidence

Observed 2026-12-09 in `/Users/brian/orca/workspaces/rusty_tak/rt-03-session-limits`, Darwin arm64, rustc 1.94.1 (`e408947bf 2026-03-25`), Cargo 1.94.1 (`29ea6fb6a 2026-03-24`). Integrated baseline: `48b077cd6b84421480492a54ba70bfb84a421890`; implementation snapshot is the commit introducing this file. Cargo.lock is unchanged: rustls 0.23.48, quick-xml 0.41.0, rcgen 0.14.12.

## Configuration and observations

New checks in `tests/mtls.rs` call the production `server::serve` loop through real loopback TCP/TLS connections using OS-assigned ports. Existing executable checks also exercise that loop with default limits. The fixture generates a temporary private CA, localhost server certificate and synthetic client identities; clients validate the server hostname/certificate. All authenticated sessions have the same local-channel permissions. No credential material is committed. QA port 18089 and the Pixel were untouched; the inherited RT-02 executable regression uses its dedicated port 22089.

| Test | Small limits and expected/actual observation |
| --- | --- |
| `bounded_sessions_release_handshake_and_frame_slots_without_interrupting_relay` | Three connections, 150 ms handshake deadline, 128-byte frame cap, two-entry queue. With two authenticated peers and one stalled TLS socket, an excess socket closes. The healthy pair exchanges an exact event while the handshake is stalled. The stalled socket closes and a new authenticated peer occupies its released slot. That peer sends `<event>` plus 128 `x` bytes and is disconnected; the healthy pair still exchanges exact bytes. A replacement connects and relays, proving slot reuse after the oversized frame. |
| `incomplete_frame_trickle_cannot_extend_deadline` | Three connections, 128-byte frames, 300 ms frame deadline, two-entry queue. The offending client sends `<event>` then one byte every 50 ms while the healthy pair exchanges complete events in both directions. After eight iterations the offending TLS stream is closed despite ongoing partial input; a replacement authenticates using its slot. |
| `slow_recipient_queue_disconnects_and_shutdown_releases_address` | Three connections, 256 KiB frames, two-entry queue, 60-second frame/write deadlines. One recipient stops reading. The healthy recipient receives all 100 exact events containing 250 KiB of synthetic detail. The stalled recipient closes before receiving all events, within a 15-second assertion bound, ruling out the 60-second deadlines as the cause; a replacement authenticates into its freed slot. A further event reaches the healthy peer. |
| Shutdown/restart in the same slow-recipient test | Stop the listener while authenticated sessions remain active; returning from `serve` joins the session workers and their writers. Assert shutdown takes under two seconds, rebind the same address, authenticate two fresh clients and relay an exact event. Stop again with both active sessions and an incomplete handshake. |

The new fixture payloads are embedded synthetic XML, with no device data. Tests establish server membership with an observed accepted-event callback before publishing. Connection closure assertions reject timeout/WouldBlock results. Slot reuse demonstrates completed session cleanup rather than only removal from channel membership.

## Commands and results

```sh
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
git diff --check
```

Final checks exited 0: 14 integration tests passed (six parser, seven TLS/listener/executable, one version); no Clippy warnings. The TLS test group completed in 2.15 seconds. Initial checks exposed inherited nonblocking accepted sockets on macOS; the production accept loop now restores blocking mode and all affected regressions pass. One initial Clippy unused-unit warning in the test assertion helper was corrected before the final checks.

## Scope and integration

Defaults and API configuration are documented in the [README](../../README.md#authenticated-listener). Admission happens before spawning TLS work. Reaping finished handles releases connection slots; shutdown closes socket clones without waiting to acquire a TLS mutex, interrupting blocked reads/writes. No authentication policy, credential loading, CLI option parsing or dependencies changed; startup changes only delegate the existing accept loop to `server::serve` for later RT-08 integration.

Both RT-03 acceptance criteria are confirmed for local scripted TLS clients and the listener API. Graceful shutdown is exercised through the API stop flag, not an executable signal handler; CLI signal wiring and CLI limit overrides are not implemented. The write timeout bounds individual socket writes, whereas handshake and next-frame deadlines are absolute. Idle authenticated clients must send a complete event within the frame deadline. Tests prove bounded slots and cleanup by connection closure, slot reuse, worker joins and same-address restart, not by an RSS profiler. There is no new ATAK display, reference-server parity, platform qualification or production-load claim. The coordinator owns the shared backlog checkbox and evidence link during integration.

## RT-08 integration follow-up

Merged local main `371cbb44c170af1cc71f07486eeeb17382e8f71f` into original RT-03 tip `21c626c20dda32f5593da1f94ff44f5321883969` in the same child workspace. The original common base is `48b077cd6b84421480492a54ba70bfb84a421890`. This section belongs to the resulting merge commit. Main's RT-08 device module and dependencies, operator CLI, RT-07 work and backlog contents were inherited unchanged; no local backlog edits were made.

Resolved README, startup and relay conflicts by retaining bounded `server::serve` admission and passing its optional `device::Store` to each channel session. Device authorization remains before membership, before every inbound event publication, and before each outbound event write. The authorization guard retains the RT-08 watcher for the session lifetime and stops/joins it on cleanup; bounded listener shutdown closes the independent control socket, joins the session worker and therefore waits for both writer and watcher cleanup. README now documents the extra watcher thread when policy is enabled.

`cargo test --locked` passed all 17 integration tests: six framing, seven TLS/session limits, three device access and one startup. This includes both existing RT-08 CLI tests proving durable create/disable/list behavior, denial of absent/disabled identities, revocation during a partial frame, store failure closing idle access, and enabled-device survival. The new `bounded_listener_joins_policy_sessions_on_shutdown` uses two connection slots, a one-event queue, a 128-byte cap, a temporary device store and synthetic certificates; it authenticates an enabled client, leaves its frame incomplete alongside a stalled handshake, requests shutdown, joins within two seconds, observes closure and rebinds the same address. The device suite completed in 0.78 seconds and the TLS suite in 2.09 seconds.

`cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `git diff --check` all passed. Toolchain and platform remain as recorded above. Recommend integrating the resolved branch as a merge or fast-forward from the recorded main tip, preserving both parents and this combined verification; do not cherry-pick only the merge resolution onto main. RT-03's previously stated CLI-signal and platform/parity limitations remain unchanged.

## Integrated verification

Merged the bounded listener with the device authorization and audit hooks on main. All 18 locked tests passed, including audit redaction, revocation, policy-session shutdown and slow-recipient isolation. Formatting and Clippy passed. CLI signal-driven shutdown and CLI limit overrides remain outside this result.
