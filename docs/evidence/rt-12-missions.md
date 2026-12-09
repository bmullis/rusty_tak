# RT-12 mission capture and isolated workflow — 2026-12-09

Historical initial delivery; see [production follow-up](rt-12-production.md) for
completed router integration and compiled-server restart evidence.

Initial status: implementation seam and HTTPS module tests complete; ticket remains open
for production dispatch, process-restart acceptance and full client contract.
Coordinator owns backlog and shared router integration.

## Reference observation

Run `python3 tools/reference/mission_reference.py`. The fixture reuses RT-07's
pinned OTS 1.7.0 image (`sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`),
RabbitMQ and Nginx images, with isolated ports 32443/32489. Source snapshot is
`9133c42f40a5519c77469fa03013b0fb1e54f9bf`. CPython 3.14.7 sends ordinary HTTPS
requests with CA/hostname verification and distinct synthetic client certificates.
Only fixture setup uses SQL: two EUD ownership records and a separate group.
Mission creation and subscriptions use the actual application API, not Flask's
test client or direct database mutation. After initial subscription the recipient
is moved to the other group to test current access revocation.

[Sanitized request/response capture](rt-12-reference-capture.txt) records full JSON
bodies with bearer tokens replaced by `<redacted>`, method, target, identity and
status. It contains only synthetic metadata. The run exited successfully and
removed its private credentials, containers, network and volumes. The fixture
restarts the stack with the same database and captures persisted metadata and
subscription again. No native TAK client was used.

| Request | Observed OTS behavior |
| --- | --- |
| PUT mission with creatorUid, description and group | 201, Mission envelope with metadata and token |
| GET mission list in group | 200, visible mission |
| PUT subscription with uid, twice | 201 each, same role creation time |
| GET list after moving recipient outside group | 200, empty list |
| PUT subscription outside group | **201**, access not denied |
| GET by name or GUID outside group, no bearer token | **200**, metadata exposed |
| GET list without certificate | 401 |
| GET by name without certificate | **200**, metadata exposed |
| GET and PUT subscription after stack restart | 200 and 201, persisted metadata |

These failures are reference divergences to preserve, not behavior to reproduce
in Rust. Source inspection found discarded SQLAlchemy filter results and a
tuple/Response mismatch around permission checks; observations above stand
independently of those suspected causes. The fixture does not test a never-joined
third reference identity or a no-certificate subscription.

## Rust module and policy

`src/mission.rs` supplies `Missions::init`, `open`, `bind_uid` and `handle` using
RT-09's `https::Request`, `Response` and `Request::authorized_device`. It uses the
existing device database, with additive mission tables. The operator explicitly
initializes the tables and binds certificate identity to a unique UID. A caller's
creatorUid/uid never selects another identity. Initialization is not automatic
on opening a server. Credentials and untrusted forwarded headers are not used.

Creation requires send **and** receive access to the requested channel; discover,
read and subscribe require current receive access. Device state, channel checks
and mutations use one immediate SQLite transaction, so access revocation cannot
race between the check and a subscription write. Membership has a composite
primary key `(mission, identity)`. Discovery filters inaccessible missions;
name/GUID reads and subscriptions return 404 when inaccessible. Missing/disabled
identity returns 403, store failures 503. A repeated create returns 409; this
module deliberately does not implement mission updates. Unsupported creation
options, including passwords, are rejected. Permission failures have empty bodies.

`tests/missions.rs` serves the handler through the actual RT-09 rustls HTTPS
listener, using three distinct CA-issued clients. It tests create, discovery,
join/rejoin, metadata by GUID, exclusion of an unrelated device, UID spoofing,
channel revocation, device disable and a SQL assertion of exactly one membership.
Each request reopens both stores. This proves persistence across fresh handles,
**not a restarted production process**. The test-only TLS listener terminates
when the test process exits.

## Remaining integration and contract gaps

1. Initialize mission tables through an explicit local operator command and
   expose UID binding (or adapt existing enrollment scope UID records). Add an
   optional configured `Missions` instance to the production HTTPS dispatcher;
   route `/Marti/api/missions` and its descendants to `handle`, preserving
   enrollment, package and profile routes. No duplicate listener was added.
2. Run create/join/read and denial through the compiled application, stop/restart
   that application against its persisted store, and read again. The existing
   module test does not close this criterion.
3. Complete native-client response compatibility: the current safe subset has
   Mission/MissionSubscription envelopes, UUIDs, RFC3339 timestamps and core
   metadata, but omits OTS bearer tokens, username, ownerRole and optional metadata
   fields. It advertises read-only subscriber permission. OTS emits different
   timestamp formats on subscription and mission responses. Tokens, mission
   changes, writes, passwords, unsubscribe and role administration are unsupported.
   No ATAK/iTAK/WinTAK parity is claimed; do not close RT-12 from this seam alone.

Validation: `cargo test --locked`, `cargo fmt --check`,
`cargo clippy --locked --all-targets -- -D warnings`, and `git diff --check` on
Rust 1.94.1, Darwin arm64. See worker report for final command results.
