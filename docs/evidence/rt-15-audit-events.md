# RT-15 local audit evidence

## Snapshot and execution

Implemented on integrated base `ef359b3af14bd5dbee4c7a508c3ed6913343ea42`; the RT-15 commit containing this file identifies the tested source. Local macOS run on 2026-12-09 using rustc 1.94.1 (e408947bf 2026-03-25) and cargo 1.94.1 (29ea6fb6a 2026-03-24).

Commands:

```sh
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
```

All passed: 14 integration tests, including `audit_correlates_commands_sessions_and_rejections_without_payloads` in `tests/device_access.rs`. That test launches the compiled `rusty-tak` binary and runs its actual operator commands, rather than calling audit functions directly. No real TAK client build was used; this is local scripted evidence only.

The test generates an ephemeral CA, server key and certificate, enabled client and expired client in a temporary directory, and uses:

```text
rusty-tak device init --store devices.sqlite
rusty-tak device create --store devices.sqlite --cert first.pem
rusty-tak --bind 127.0.0.1:0 --cert server.pem --key key.pem --client-ca ca.pem --device-store devices.sqlite
rusty-tak device disable --store devices.sqlite --id <generated SHA-256 fingerprint>
```

Expected and observed:

| Check | Observation |
| --- | --- |
| Startup and operator changes | `configuration/applied`, `device_store/initialized`, `device_create/enabled`, and `device_disable/disabled` records appear on stderr. |
| Successful connection | `authentication/success`, `authorization/allowed`, and `session/opened` identify the verified certificate SHA-256 fingerprint; `session/closed` uses the same fingerprint and session reference. |
| Expired credential | `authentication/rejected` uses a distinct connection reference and `identity=unknown`; an unverified credential is never represented as an authenticated identity. |
| Disable and reconnect | The operator record identifies the same device, the live partial/idle session closes, the watcher emits `access/revoked_or_store_unavailable`, and reconnect emits `authorization/rejected`. |
| Sensitive data | A valid CoT event carries a synthetic token and precise synthetic coordinates. Captured output excludes the token, coordinate strings, event XML, PEM markers and private key. Only event byte counts appear on stdout. |
| Time | Every audit record has a positive Unix epoch millisecond timestamp. |

The existing device-access tests also verify persistence across restarts, failed writes, unknown identities and store failure. Synthetic keys and full logs remain temporary and are deleted by the test fixture; none are committed.

## Record contract and operator ownership

Audit records are single lines on stderr: `audit_v1 timestamp_ms=… event=… outcome=… actor=… identity=… session=…`. The writer locks stderr per line; values are fixed classifications or generated references. Session references combine process ID, creation timestamp and a process counter. Certificate references are SHA-256 of verified leaf DER, independent of CoT UID. Unknown or missing TLS credentials have no trusted identity. TLS failures intentionally share a coarse rejection outcome.

Configuration changes require restart. The startup configuration reference hashes the server certificate chain, client trust bundle, requested bind address, device-store path and authorization mode; it excludes private keys. It identifies a configuration snapshot, not a device. Device create and disable audit records are emitted after the database write succeeds. Repeated create records `unchanged` and never re-enables a disabled device.

The deployment operator owns collection of stderr from **both** listener and administrative commands, file permissions, rotation, retention duration, deletion, backup and access review. For example, redirect each process's stderr with `2>> audit.log` to the same protected local file or use an OS logging collector. There is no default retained file and no universal retention duration chosen by this implementation. Fingerprints and activity timestamps remain operational metadata and require access controls.

## Limits

- Local administration has no authenticated human account surface. `actor=local_cli` identifies the administration mechanism, not a named person; the operator must use OS execution/account auditing for human attribution. Session records use `actor=peer`, and revocation watchers use `actor=server`.
- Output is best effort, not a transactional audit ledger: a crash after a database commit, collector failure, forced termination or power loss can lose records. The process does not fail closed when stderr is unavailable. Records are neither signed nor tamper-evident, and the device database and collector are not committed atomically.
- Abrupt process termination cannot emit session-close records. Clock corrections can change timestamp ordering; connection references provide correlation within a run.
- There is no configuration hot reload, network administrative API, named operator authentication, remote collector, or government retention/compliance claim.
- Shared listener/relay changes are confined to admission/lifecycle observation and safe diagnostics; routing behavior is unchanged. Coordinator owns the backlog checkbox and integration with concurrent RT-03 work.
