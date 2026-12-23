# Local durable state recovery

This is an **offline, whole-dataset** backup for the current local server.
Use the same `rusty-tak` build (`rusty-tak state backup` / `rusty-tak state restore`) for recovery.
[RT-17 evidence](evidence/rt-17-state-restore.md) records the original executable checks, now backed by native Rust integration tests (`tests/state_backup.rs` and `tests/missions.rs`).

## Inventory and consistency boundary

| Server option | Snapshot file | Included state |
| --- | --- | --- |
| `--device-store` | `devices` | Device enable/disable policy, directional memberships, enrollment scopes and certificate associations, directory leases if configured, mission identities, metadata, subscriptions, tokens, contents, event snapshots and change history |
| `--package-store` | `packages` | Package metadata and complete archive BLOBs |
| `--profile-store` | `profiles` | Certificate-keyed assignments, names and complete archive BLOBs |
| `--point-store` (optional) | `points` | Channel-scoped browser-map shared points and shared shapes/routes/locations |
| `--plugin-store` (optional) | `plugins` | ATAK plugin catalog metadata and plugin package BLOBs |
| `--history-store` (optional) | `history` | Persisted retention policy (`history_meta`) and channel-tagged CoT track history (`track_history`) |
| `--video-store` (optional) | `videos` | Channel-scoped video feed catalog metadata (`video_meta` and `video_feeds`) |
| `--emergency-store` (optional) | `emergencies` | Persisted max-age policy (`emergency_meta`) and active channel-scoped emergency alerts (`active_emergencies`) |
| `--geofence-store` (optional) | `geofences` | Channel-scoped geofence polygon rules (`geofence_meta`, `geofence_rules`) and bounded breach/acknowledgement history (`geofence_breaches`) |

There is no separate package/profile blob directory in this build. Every table
in each SQLite file is copied, including optional feature tables. Socket state,
queues and ordinary relayed events are ephemeral; only mission event snapshots,
opt-in `--history-store` track records, opt-in `--emergency-store` active
alerts, and opt-in `--geofence-store` rules and breaches are durable. Retain audit output separately through the operator's log
system.

Stop the server and wait for process exit. Prevent **all** operator commands,
directory refresh jobs and other processes from writing any store until backup
completes; suspend automatic service restart. SQLite's backup API includes
committed WAL contents and supplies individual-database consistency. Stopping
every writer supplies **cross-database** consistency. The tool cannot discover
or fence every writer: `--writers-stopped` is an operator assertion, not a lock.
Never copy only the main SQLite files from a running instance or delete its
WAL/journal files. After abrupt shutdown retain all sidecars and let SQLite
recover them before retrying a failed backup.

## Backup

Record the build commit, complete launch options, store paths, configuration
version, trust-bundle identity and backup time in a protected operator inventory.
Create the parent backup directory on trusted local storage, then run:

```sh
rusty-tak state backup --writers-stopped \
  --devices /srv/rusty-tak/current/devices \
  --packages /srv/rusty-tak/current/packages \
  --profiles /srv/rusty-tak/current/profiles \
  --points /srv/rusty-tak/current/points \
  --plugins /srv/rusty-tak/current/plugins \
  --history /srv/rusty-tak/current/history \
  --videos /srv/rusty-tak/current/videos \
  --emergencies /srv/rusty-tak/current/emergencies \
  --geofences /srv/rusty-tak/current/geofences \
  --out /srv/rusty-tak/backups/snapshot-001
```

Omit `--points`, `--plugins`, `--history`, `--videos`, `--emergencies`, or `--geofences` when the corresponding optional
store is not configured. The destination must not exist. Each database receives
an integrity check before and after SQLite Backup API transfer, plus a SHA-256
digest and byte count in `manifest.json` (`version: 1`). Databases and manifest
are flushed (`sync_all`) before the `COMPLETE` marker is created exclusively and
flushed, and a sanitized `audit_v1` record (`event=state_backup actor=local_cli`)
is emitted without host filesystem paths. The destination directory is created
exclusively with mode `0700` and files with mode `0600`. Restart the original
instance after backup. This recipe requires the three core stores (`devices`,
`packages`, `profiles`) and optionally includes `points` (`--points`), `plugins`
(`--plugins`), `history` (`--history`), `videos` (`--videos`), `emergencies`
(`--emergencies`), and `geofences` (`--geofences`); if packages or profiles are
unused, initialize an empty corresponding store before adopting this recipe and
record that configuration explicitly.

Snapshots include enrollment verifiers and mission bearer tokens; package and
profile contents may also contain credentials. Protect/encrypt backups and keep
an independently protected manifest copy where authenticity matters. Digests
detect corruption, not an attacker changing both files and manifest. The tool
expects a trusted backup directory.

## Restore and activate

```sh
rusty-tak state restore --writers-stopped \
  --from /srv/rusty-tak/backups/snapshot-001 \
  --out /srv/rusty-tak/restored-001
```

Restore requires `--writers-stopped`, validates the exact `rusty-tak-state-v1`
completion marker and `manifest.json` schema (rejecting unknown stores, symlinks,
or path traversal), and verifies every copied SHA-256 digest, byte count, and
SQLite integrity before publishing completion and emitting a sanitized `audit_v1`
record (`event=state_restore actor=local_cli`). It never overwrites an existing
destination or writes the previous dataset. Require exit status zero and the
exact `rusty-tak-state-v1` completion marker. The server does not enforce this
marker; activation is an operator step.

Provision the separately held keys/configuration below. Stop the current server
and all writers, preserve its dataset and launch configuration, then point
**all configured** store options (`--device-store`, `--package-store`,
`--profile-store`, and `--point-store` / `--plugin-store` / `--history-store` /
`--video-store` / `--emergency-store` / `--geofence-store` if backed up) at the
restored directory in one launch. Never mix generations.
Validate on isolated loopback ports before allowing clients back:

1. Download a known package and compare its recorded SHA-256.
2. Compare mission metadata, subscription token/time, reconnect cursor/history
   and content with the snapshot.
3. Retrieve assigned profiles and compare exact bytes/digests; verify an
   unassigned identity cannot select another device's profile.
4. Verify a disabled certificate is denied. Reconcile disables, enrollment scope
   revocations and membership changes made **after** the snapshot before opening
   access: recovery rolls policy back too.
5. For fresh-directory admission, verify authority connectivity and lease
   refresh. Expired cached leases must remain expired, not be extended by restore.
6. When `--history-store` is restored, verify `/map/api/admin/history` or
   `rusty-tak history export` returns the expected retention window and
   channel-isolated records, and that expired rows remain excluded.
7. When `--video-store` is restored, verify `/map/api/admin/videos` or
   `rusty-tak video list` returns the expected feed catalog and channel bindings,
   and that `/Marti/vcm` enforces current directional `receive` grants.
8. When `--emergency-store` is restored, verify `/map/api/emergencies` returns
   only non-expired active emergencies for the caller's current `receive`
   channels, expired emergencies remain excluded, and a reconnecting authorized
   mTLS client receives replay of active alerts.
9. When `--geofence-store` is restored, verify `/map/api/geofences` and
   `/map/api/geofences/breaches` return the expected channel-scoped rules and
   breach history strictly filtered to the caller's current `receive` grants,
   and that live track crossings trigger evaluation cleanly.

The automated test qualifies local cached admission. Live LDAP and native TAK
client recovery remain separate work. Restoring older history can invalidate a
client's newer cursor; reset/reconcile client synchronization state as necessary.

## Interrupted restore and rollback

If restore fails or is killed, keep the old launch configuration and dataset.
Never boot the partial directory, add its marker manually or merge its files
into a working dataset. Quarantine/remove only the failed destination and retry
into another new directory. The source backup remains unchanged.

If validation fails after switching, stop the new server and all writers, then
launch the previous build/configuration against the retained previous directory.
Changes accepted by the restored instance are not automatically merged back;
keep clients fenced during validation. Retain the old dataset through acceptance
and the operator's retention period. The rehearsal kills a real restore process
after its first copied store, then boots the previous dataset. This proves
process-interruption recovery, not storage hardware power-loss resilience.

## Keys and configuration are handled separately

The tool copies only the configured SQLite databases. Keep server leaf/chain and private key,
client trust bundle, enrollment CA certificate/signing key, directory bind
credentials/configuration, federation credentials/configuration and launch
settings in a separate protected backup process. Restore ownership and
restrictive permissions before launch. Never put private keys or enrollment
secrets in Git, logs or the state manifest.

Preserve the CA identity and trust needed by existing clients. A new CA or
reissued client leaf is not transparent recovery: device policy, mission bindings
and profiles use existing leaf fingerprints. If keys are unavailable, expired
or compromised, perform explicit rotation/re-enrollment and reassignment instead
of enabling unknown certificates. The rehearsal separately reuses generated
temporary credentials; it does not test production key escrow.
