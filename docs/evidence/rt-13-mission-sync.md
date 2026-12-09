# RT-13 mission reference synchronization — 2026-12-09

Implemented and verified the polling HTTPS workflow for synthetic CoT marker
snapshots and associated package hashes. A disconnected subscriber reconstructs
the same final reference membership, marker details and package digest as OTS
after reconnect and a compiled Rust server restart, and retrieves the original
remaining event XML. This is not native-client or live CoT push parity.
The coordinator owns the shared backlog and final ticket closure decision.

## Reference identity and method

- Base Rust commit: `06f421f2f202ee0bd87d9d2da69d95f0cf4d9980`.
- Reference: OpenTAKServer 1.7.0 image
  `sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`;
  source snapshot `9133c42f40a5519c77469fa03013b0fb1e54f9bf`.
- The existing rebuild harness pins RabbitMQ and Nginx by digest. New isolated
  Compose project, private temporary directory, ports 33443/33489, distinct
  generated sender/recipient certificates, CA and localhost verification.
- Scripted client: CPython 3.14.7 `http.client`/`ssl`. No native TAK client.
- Two synthetic EUD ownership records are fixture SQL setup. Mission, content,
  history, subscription and package operations use actual HTTPS requests.
- Both reference identities belong to `__ANON__`. Rust uses an equivalent
  `alpha` channel: owner has send/receive; reader receive only. A third registered
  Rust identity has no channel membership. A fourth TLS client has no certificate.
- Inputs: UID references `rt13-keep` and `rt13-remove`, and
  [148-byte package](../../tests/fixtures/rt11.zip), SHA-256
  `5cc8834c17b5a19123e24794a1697f48dbab4f14a23e42d96b66fa7a14931f2e`.
  Both markers have type `a-f-G-U-C`, their UID as callsign, and coordinate
  (35, -110). Their complete transmitted XML appears in the capture. The actual
  reference parser processes both frames before the HTTPS attachment requests.

Run:

```sh
python3 tools/reference/mission_sync_reference.py
```

[Complete sanitized capture](rt-13-reference-capture.txt) contains requests,
responses, status codes and binary download digests. Tokens are redacted; private
keys never enter evidence. The subscriber closes its TLS connection after every
request and makes no requests during the owner's add/remove/re-add sequence.
The harness tears down and recreates the entire stack before the persisted-state
and unsubscribe checks, then removes its project containers and volumes.

## Observed reference behavior and divergences

1. Upload through `/Marti/sync/missionupload` succeeds but does not register a
   mission resource. Attaching that hash initially returned 404;
   [first divergence](rt-13-reference-first-divergence.txt) preserves it. OTS also
   needs raw `/Marti/sync/upload?name=rt13.zip&creatorUid=...`. Rust deliberately
   reuses its existing RT-11 archive and route; it does not introduce duplicate
   mission storage or implement this second upload route.
2. The RT-07 fixture provisioner replaces OTS's signing private key with its
   localhost key but leaves the old public key. Bearer verification failed and
   DELETE returned 401; [failed capture](rt-13-reference-token-divergence.txt).
   The new fixture derives the matching public key with `openssl pkey -pubout`.
   This changes only generated test credentials, not the pinned application.
3. Content PUT uses `hashes` and `uids` arrays; DELETE uses `hash` or `uid` query
   parameters. Both return a Mission envelope. Package retries produce one
   current attachment and one ADD_CONTENT record.
4. `/changes?start=TIMESTAMP&squashed=true` returns the complete history, including
   CREATE_MISSION. It does not provide a trustworthy exclusive resume cursor.
   Rust preserves the default full-history contract and adds `cursor`/`after`
   as an explicitly local extension for durable exclusive replay.
5. Reference package remove/re-add leaves a final package in the snapshot but
   adds no new ADD_CONTENT record after REMOVE_CONTENT. Rust records all actual
   transitions so replay reconstructs that final snapshot. It also deduplicates
   repeated UID writes and repeated removals, beyond the reference checks.
6. Reference unsubscribe returns 200 but history with the old token still
   returns 200. Rust intentionally revokes protected history, snapshot content,
   and mission-bound package reads. Old tokens fail after restart and after a
   new subscription is issued. Basic channel-visible mission discovery remains.
7. After actual marker frames and UID attachment, the reference snapshot exposes
   the correct callsign, type and coordinate but `/cot` returns `<events />`.
   Rust retains the attached author's original XML and returns the remaining
   marker from `/cot`. This is an intentional repair, not a claim that the
   reference returned the same bytes. The test compares Rust's bytes with the
   exact transmitted fixture and its marker details with the reference snapshot.

Final OTS state: exactly `rt13-keep`, exactly one `rt13.zip` resource with the
digest above, and no `rt13-remove`. The package GET digest matches before and
after the content membership transitions. The same reference state and history
survive stack restart.

## Implementation and compiled-process acceptance

`mission init` adds versioned synchronization tables in one immediate transaction
and imports existing metadata change records once. Existing mission metadata,
GUIDs, identities, subscriptions and tokens are retained. Opening a server does
not silently migrate. Writes and current subscription/device/channel checks share
one SQLite transaction; package lookup uses the existing attached package store.
Reference membership and append-only history commit together. No untrusted UID
selects an author or subscription identity.

`cargo test --locked --test missions` runs the actual `rusty-tak` executable with
fresh generated identities on ephemeral CoT and HTTPS ports. It verifies:

- RT-12 create/join/discovery JSON and identity denial checks remain intact.
- Simulated RT-12 schema upgrade twice preserves byte-identical stored metadata,
  GUID, subscription creation time and token, with one imported creation change.
- The reader disconnects; owner uploads a package, adds and retries its hash,
  sends two real marker frames through verified TLS, adds and retries their
  UIDs, removes one UID twice, removes the
  package and re-adds it. A partly invalid multi-UID request rolls back entirely.
- After killing and waiting for the process, a fresh process opens the same
  databases. The reader resumes using the prior cursor and token, receiving six
  ordered transitions; repeating from the returned cursor yields no changes.
- Applying those transitions reconstructs the final UID and hash sets from the
  committed reference capture. Snapshot resource name, size, MIME type,
  keywords, expiration and hash, plus UID detail fields, match the reference.
  The actual downloaded archive's SHA-256 also matches. `/cot` returns exactly
  the original remaining event subtree after restart, preserving all detail XML.
- A third identity submits the same marker UIDs with spoofed callsigns. Separate
  authenticated-author snapshot keys prevent replacing the owner's stored events.
- Receive-only writes, unrelated identities, spoofed author UIDs, malformed
  updates and future cursors fail. Failed writes create no partial state.
- Unsubscribe deletes membership and token; another killed/restarted production
  process still rejects old-token history, tokenless history, package GET/HEAD
  and search, denies `/cot`, and redacts protected snapshot data. Fresh join issues a different
  token without reviving the retired token.
- Channel removal denies history, metadata and package reads; device disable
  denies them as well. Original enrollment and package tests run in the suite.

Toolchain: Darwin arm64, Rust/Cargo 1.94.1. Validation commands:

```sh
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
git diff --check
```

The full locked suite passed 49 tests. The expanded compiled-server mission test,
format check and strict all-target Clippy passed. Validation summary is in
[rt-13-validation.txt](rt-13-validation.txt). Initial development checks caught an
unconstrained JSON deserialization type and a Clippy boolean simplification; both
were corrected before the successful checks.

## Limits and integration handoff

This qualifies scripted TLS marker submission plus HTTPS polling of mission
changes, marker snapshots and package references, not native ATAK/WinTAK/iTAK
map behavior, mission-destination stream routing, or live `t-x-m-c` notifications.
The latter routing/notification operations are not implemented here. Marker
snapshots cover `a-` and `b-` events; control traffic is not persisted. A stream
update requires another authorized UID PUT to update mission state; stream
arrival alone does not mutate a mission. Original XML and unknown detail tags
are retained for attached markers. Bare UID references are still supported.

Package resources use their digest as stable UID and existing operator identity
metadata; OTS uses generated content UUIDs and usernames. Subscription tokens
remain opaque rather than JWT. History is retained without pagination or
compaction. New backups must include both device and package databases. A cursor
from a newer state than a restored database is rejected, requiring reconciliation.

Mission-bound package protection is intentionally stronger than RT-11's ordinary
channel sharing. A package once referenced by any mission requires current
membership in at least one referencing mission, even after removal. It remains
available through another valid mission subscription. An unsubscribed channel
peer may explicitly rejoin; preventing that requires channel/device revocation.

Main and the shared backlog were left untouched. Coordinator should link this
report from RT-13 and decide closure for the qualified polling workflow; native
push synchronization requires additional evidence and implementation.
