# RT-08 persistent device authorization evidence

Verified on 2026-12-09 in the isolated `rt-08-device-access` workspace. Build identity: the local commit containing this evidence, `src/device.rs` and `tests/device_access.rs`; exact commit SHA is reported to the coordinator for integration. Toolchain: rustc 1.94.1 (`e408947bf`, 2026-03-25), Cargo 1.94.1 (`29ea6fb6a`, 2026-03-24), Darwin arm64. Scripted clients use rustls 0.23.48; temporary synthetic credentials use rcgen 0.14.12. SQLite is bundled by rusqlite 0.43.0. Versions are pinned in Cargo.lock.

Configuration: executable bound to `127.0.0.1:0`, generated server certificate/key and client CA PEM files, `--device-store devices.sqlite`. Credentials and database live in an OS temporary directory outside Git and are removed by the test fixture. Clients verify `localhost` against the generated CA. All administrative changes invoke the built executable as subprocesses; restart means killing/waiting for that server process and starting a new one against the same store.

## Acceptance observations

| Check | Expected and actual result |
| --- | --- |
| `device init`, two `device create --cert` commands, `device list` | Two distinct SHA-256 certificate identities are listed enabled. Both authenticated clients submit the exact same `<event uid="shared"/>`; both events reach the handler. |
| Process restart against the same database | Both previously configured clients still submit accepted events without re-creation. |
| `device disable --id` while its connection has sent an incomplete `<event` frame | That socket closes within the client's three-second read deadline without completing the event; the second client continues to submit accepted events. |
| Reconnect with disabled or unlisted CA-valid certificate | Socket closes; no event reaches the handler. Restart preserves the disabled decision while the second device remains accepted. |
| Repeated init/create/disable | State remains consistent; a repeated create never re-enables the disabled certificate. |
| Missing certificate, unknown disable target | Commands return failure and list output is unchanged. |
| Synthetic SQLite BEFORE UPDATE trigger raises ABORT during disable | Real operator command returns failure and list output is unchanged; removing the trigger permits the subsequent successful disable. |
| Store removed while authorized client is idle | Watcher closes the active socket. Opening a missing store fails and does not recreate it. |
| Bootstrap regression suite | Existing RT-01 clients remain accepted without a store; untrusted, missing and expired certificates are still rejected. |

Reproduce:

```sh
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
```

Result: all 12 integration tests pass (6 framing, 2 device access, 3 mutual TLS, 1 startup); formatting and Clippy pass. No generated credentials or databases are committed. The [operator guide](../device-access.md) records exact commands, migration and rollback behavior, persistence versioning, asynchronous revocation timing and remaining performance/platform limits. Coordinator owns ticket/backlog checkbox updates and links this evidence when integrating.

## Integration with the relay

On the integrated branch, the binary holds the device watcher for the relay session and checks authorization before processing inbound frames or writing queued outbound frames. The subprocess test confirms same-UID delivery between distinct enabled certificates before disabling one client during a partial frame. The disabled connection closes and reconnect is denied. All 13 locked tests, formatting and Clippy passed after integration.
