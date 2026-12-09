# RT-10 directional channel evidence

Verified 2026-12-09 on Darwin arm64, based on integrated main `c6caae6` (`Record RT-16 operational checks`). Build identity is the commit containing this file, `src/channel.rs`, the device schema/relay changes and the tests below; the exact SHA is reported to the coordinator. Toolchain: rustc 1.94.1 (`e408947bf`, 2026-03-25), Cargo 1.94.1 (`29ea6fb6a`, 2026-03-24). Scripted clients use locked rustls 0.23.48; generated credentials use rcgen 0.14.12. SQLite is bundled by rusqlite 0.43.0.

## Configuration and observations

`tests/device_access.rs` starts the actual executable on `127.0.0.1:0` with generated server certificate/key, client CA, and `--device-store devices.sqlite`. Certificates, keys and databases live in temporary directories outside Git. Clients verify `localhost` using the generated CA. Channel and device administration invoke executable subprocesses. Restart kills/waits for the server and starts a new process against the same store.

| Acceptance / check | Expected and observed |
| --- | --- |
| `directional_channels_persist_and_live_changes_cover_duplicate_sessions`: full six-session matrix | Alpha sender-only A, receiver-only B, bidirectional C, unrelated beta bidirectional D, duplicate A and duplicate B sessions all send identical `<event uid="shared"/>` frames. Only A→B/C and C→B deliveries occur, including both B sessions. No sending-session echo, sender-only duplicate receive, receiver-only send, or cross-channel delivery occurs. Allowed reads match the original bytes; every denied read reaches its timeout without data. |
| First process restart | The complete matrix repeats with unchanged persisted channel listing and no reprovisioning. |
| Live membership removal | `channel set ... --mode none` removes A's send and B's receive membership while all six sessions remain connected. The full matrix then yields no deliveries, including both duplicate sessions; a fresh A connection also cannot relay to C. |
| Second process restart | The removed memberships remain absent and the full matrix still yields no deliveries. |
| Invalid changes | Granting a disabled device, setting an absent channel, or using an invalid mode fails; channel listing stays unchanged. |
| `channel_migration_is_explicit_and_failed_updates_preserve_policy` | A synthetic version 1 database is rejected by normal open. Real `device init` migrates to version 2, preserves the enabled device, and grants no channel rights. Explicit create/set enables routing. A synthetic SQLite BEFORE UPDATE trigger raises ABORT during a real set command; routing retains the prior bidirectional grant. Repeated init preserves the grant. Disabling the device denies routing; membership removal is still permitted. Dropping the membership table produces an error rather than authorization. |
| RT-08 regression | Existing subprocess device authorization/revocation tests pass with explicit shared-channel grants added to the relay case. Missing store, idle revocation, partial frames, disabled reconnection and audit redaction checks pass. |
| RT-02/03/15/16 regression | Bootstrap relay, same-UID identities, malformed framing, slow-recipient queue limits, connection/frame deadlines, authentication rejection, shutdown, audit correlation, aggregate accounting and readiness tests pass. |

## Reproduction and result

```sh
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
git diff --check
```

All 23 integration tests passed: 6 framing, 6 device/channel access, 10 mutual TLS/relay/resource/monitoring and 1 startup. Formatting, Clippy and diff whitespace checks passed. The [operator guide](../channels.md) provides exact command syntax and migration behavior. No generated credentials or database files are committed.

## Scope and remaining limitations

Every managed candidate relay checks both current device states and a shared directional channel in one SQLite query. Queued messages retain the authenticated sender fingerprint and repeat that policy query immediately before writing. A final policy check already completed before a removal, or bytes already written to the socket, cannot be recalled; subsequent checks see the committed policy. The live-removal test proves post-command denial; it does not deterministically pause a writer with a pre-existing queued message. Existing bounded-queue tests continue to pass.

This is local scripted TLS evidence, not actual Android, Windows or iOS map-display qualification. Per-recipient database checks have not been benchmarked at production scale. CA-only bootstrap mode intentionally keeps its previous behavior when `--device-store` is omitted. The coordinator owns integration and updates RT-10's ticket/backlog checkboxes together, linking this result.
