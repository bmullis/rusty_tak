# RT-17 durable state restore — 2026-12-09

Baseline `f6d7d056b0ff897b91c424054cddc18a4c039046`, plus the RT-17 change
containing this record. Environment: Darwin arm64, rustc/Cargo 1.94.1,
Python 3.14.7. The [operator procedure](../state-recovery.md) defines quiescence,
activation, rollback and separate key handling. The coordinator owns the backlog.

## Reproduction

```sh
python3 tools/test_state_backup.py
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
git diff --check
```

`tests/missions.rs` runs the compiled server on ephemeral loopback CoT/HTTPS
ports with generated temporary CA/server/client credentials. Its rustls client
validates the CA and localhost hostname and presents real client certificates.
The fixture populates identities, directional memberships, enrollment scope,
mission bindings/subscriptions/tokens, package and CoT contents, replay history
and a profile. Package/mission mutations use production HTTPS/CoT listeners;
operator commands/modules set initial policy and profile assignment. Archives
are committed synthetic fixtures.

After capturing client-visible state and disabling an authorized owner, the
test kills/waits for the server and closes its auxiliary database connection.
It invokes the real backup command on all three stores. A test-only copy wrapper
pauses a separate restore process after its first database copy; the test kills
and waits for that process, asserting no completion marker and byte-for-byte
preservation of all original stores. It restores successfully into a new
directory, compares every table/schema/BLOB using SQLite logical dumps,
provisions keys separately, and boots compiled servers against both datasets.

| Check | Expected and observed |
| --- | --- |
| Whole dataset | Three logical dumps identical, including enrollment scope, device policy, memberships, subscriptions/tokens, history and archive BLOBs |
| Previous dataset after interruption | Still boots; mission snapshot unchanged and disabled owner returns 403 |
| Restored mission | Exact metadata/content snapshot and complete change response equal pre-backup responses |
| Subscription | Same token and creation time; repeated join returns 201 |
| Reconnect | Original cursor replays six expected content changes; final cursor returns no extra changes; retained CoT snapshot is exact |
| Package | Reader receives 200 and exact archive SHA-256 before/after recovery |
| Profile | Reader receives 200 and exact alpha archive bytes before/after recovery |
| Disabled owner | Mission, package and profile return 403 before/after recovery |
| Later policy mutations | Unsubscribe, membership removal and disable regressions still deny access |

The Python check also preserves committed WAL contents with connections open
but no writers, kills a restore subprocess, rejects overwriting a complete
destination and rejects a corrupted profile store digest. Rejected/interrupted
restores lack `COMPLETE`; a successful restored dataset remains intact.

Alpha profile SHA-256:
`3f4bc60e3366f65cf8236573488a848dfdb0a61e9b72b000b5707a39bec3111c`.
Package SHA-256 is computed from `tests/fixtures/rt11.zip` and compared with
downloaded bytes on both sides of recovery.

## Result and limits

All commands above passed (51 integration tests and three library unit tests,
plus the Python recovery check). This completes the local populated restore and
interrupted-restore checks. No credentials or temporary datasets are committed.
Python 3.11+ is now required by the mission integration test and operator tool.
Server/storage formats and HTTP behavior are unchanged.

This is offline recovery, not an online multi-store snapshot, automatic failover
or key escrow implementation. Operator quiescence is required; the flag cannot
fence unknown writers. Retention and post-snapshot policy/cursor reconciliation
remain operator responsibilities. Directory leases, if present, are copied with
all device tables; live LDAP recovery is untested. No native ATAK/WinTAK/iTAK or
external deployment qualification is claimed.
