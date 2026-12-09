# RT-16 local readiness and resource counts

Validated 2026-12-09 on Darwin arm64 with rustc 1.94.1
(`e408947bf 2026-03-25`) and cargo 1.94.1 (`29ea6fb6a 2026-03-24`).
Base: `0c8ef943cbe45e4299291ea95a76504a11b00ec6`; implementation and
fixtures are in the commit containing this report. No external TAK client or
personal device data was used.

## Operator interface

The normal server command emits `monitor_v1` lines to local stderr at listener
startup, every second, before shutting down sockets, and after joining workers.
No monitoring port is opened. Select lines beginning `monitor_v1 ` in the local
collector; RT-15 `audit_v1` records remain separate and retain their existing
hashed identity/session references. The monitoring schema contains only the
following boolean and numeric aggregates, never addresses, certificate hashes,
device identifiers, event UIDs, payloads or coordinates.

| Field | Meaning |
| --- | --- |
| `ready` | Listener initialized and accepting; false before serving and during shutdown. A full listener remains ready but rejects excess connections. |
| `connection_limit` | Configured maximum concurrent connection workers. |
| `connections` | Live connection workers, including handshakes and session cleanup. |
| `sessions` | Authenticated and authorized sessions, including cleanup until their writer joins. |
| `accepted`, `closed` | Cumulative connections admitted to workers and completed workers. |
| `capacity_rejected` | TCP connections closed before worker creation because slots were full. |
| `authentication_rejected` | Failed TLS handshakes, including timeout or shutdown during handshake. |
| `authorization_rejected` | Admission denied by managed device policy. Later revocation is a session closure, not another admission rejection. |
| `deliveries` | Recipient delivery attempts; sender echo excluded. |
| `delivered` | Complete successful TLS write and flush, not a client application acknowledgement. |
| `dropped` | Failed enqueue/write or queued delivery discarded on disconnect, revocation or shutdown. |
| `pending` | Queued or in-flight deliveries without an outcome yet. |

Snapshots are internally consistent: `accepted = closed + connections` and
`deliveries = delivered + dropped + pending`. After disconnect and cleanup,
connections, sessions and pending return to zero. Totals persist until restart.
A process-local `Monitor::snapshot()` handle is also available through
`server::serve_with_monitor`; use a fresh handle for each listener run.

For a blocked sender, compare connection occupancy with the configured limit,
admission rejection counters, and pending/dropped deliveries. Saturating one
recipient disconnects that recipient while healthy peers continue exchanging
events. This interface reports aggregate pressure, not which device caused it.

Ctrl-C and, on Unix, SIGTERM/SIGHUP now request the existing orderly listener
shutdown through `ctrlc` 3.5.4. Readiness becomes false before closing sockets;
the final snapshot follows worker joins. Forced termination cannot emit a final
snapshot. The stderr collector must continue draining output; this is local
diagnostics, not a durable or remotely exposed monitoring service.

## Acceptance evidence

Fixtures: generated temporary rcgen CA/server/client credentials, loopback TCP
with rustls clients, and synthetic CoT frames in [tests/mtls.rs](../../tests/mtls.rs).

| Check | Configuration and expected result | Observed result |
| --- | --- | --- |
| Startup, active sessions, capacity and TLS rejection | One slot; 300 ms handshake deadline. Connect one authorized peer, reject excess TCP, disconnect, reject missing certificate, expire stalled handshake. | Ready at startup; one live connection/session; one capacity rejection; two authentication rejections; accepted=closed=3, connections=sessions=0 before shutdown; ready=false afterward. |
| Managed admission denial | Empty initialized device store; CA-valid unregistered client. | Authorization rejected=1, authentication rejected=0, no event callback or admitted session; clean shutdown. |
| Slow recipient | Three slots; 256 KiB frame bound; queue=2; 60-second frame/write deadlines. Send 100 approximately 250 KiB events with a healthy receiver reading each and one receiver not reading. | Slow peer removed before 15 seconds, healthy relay continues, replacement can connect. Dropped count positive; after shutdown accepted=closed and deliveries=delivered+dropped, pending=0. Observed final totals in the full run: accepted=closed=4; deliveries=113, delivered=107, dropped=6. Exact totals depend on OS buffering and shutdown timing. |
| CLI startup, periodic report and SIGTERM | Default limits, ephemeral loopback listener, synthetic UID/coordinates, local process SIGTERM. | Ready=true at startup and periodic report; successful process exit; final ready=false with accepted=closed=1 and connections=sessions=0. Test validates every monitoring field against the boolean/numeric allowlist and excludes the synthetic UID, coordinates and certificate fingerprint. RT-15 session-closed audit record still present. |
| Existing lifecycle and access checks | Existing RT-03, RT-08 and RT-15 tests in locked suite. | Handshake/frame deadlines, ordered relay, disconnect/reconnect, authorization revocation and audit assertions pass. |

Commands and actual results:

```text
cargo test --locked
  PASS: 21 integration tests (6 framing, 4 device-access, 10 mTLS/lifecycle, 1 startup)
cargo fmt --check
  PASS
cargo clippy --locked --all-targets -- -D warnings
  PASS
```

This is local synthetic listener evidence, not Android/iOS/Windows client
qualification. Signal behavior was exercised on macOS; the Unix-only process
signal test is skipped on Windows. Backlog closure and integration are owned by
the coordinator.
