# RT-12 production integration — 2026-12-09

This follow-up supersedes the integration gaps in the
[initial module evidence](rt-12-missions.md). Base commit is `f890b15` on main;
the original capture/module commit was skipped when rebasing, not duplicated.
The pinned OTS capture remains unchanged and its observed access-control failures
remain intentional Rust divergences.

## Changes

The production dispatcher now mounts `/Marti/api/missions` and descendants when
`--missions enabled` is supplied, alongside enrollment and profiles. Startup opens
the configured device database and requires explicit mission initialization.
`mission init` adds token/username tables idempotently; `mission bind` records
operator-verified certificate-to-UID and display-username mappings. Shared transport
changes are limited to 201 and 409 reason phrases. RT-11 was informed of the
isolated prefix dispatch and flag; coordinator composes its package changes.

Core creation and subscription JSON now includes tokens, usernames, owner metadata,
owner/subscriber roles, collection/default metadata, group IDs, UUIDs and the
captured date formats. Discovery projects groups to strings, as OTS does, and
supports the tool filter. Tokens persist independently of process memory and can
be replayed only with their owning TLS identity for the same mission. The module
checks current channel policy even when a previously issued token is supplied.

## Validation

`cargo test --locked --test missions` launches the actual `rusty-tak` executable
on ephemeral loopback CoT/HTTPS ports with an ephemeral CA and three distinct
client certificates. The fixture provisions enrollment and mission setup through
operator commands. Requests use rustls with chain and localhost verification.

- An authorized creator creates RT12 in alpha; a receive-only second device
  discovers, joins twice, and reads its GUID metadata.
- The process is killed and waited for, then a new process starts against the
  same database. The second client re-subscribes using its persisted token and
  reads metadata. The token and subscription timestamp remain unchanged.
- A SQL assertion confirms exactly one subscription for that identity.
- An unrelated registered certificate sees an empty list and receives 404 for
  name/GUID reads and joining. A no-certificate request receives 401.
- Spoofing creatorUid or subscription uid fails with 403. The otherwise authorized
  creator cannot replay the recipient's token (401).
- Removing channel membership denies subsequent reads and token re-subscription
  with 404; disabling the creator denies discovery with 403.
- Recursive field-name and JSON-type comparisons against committed OTS create,
  discover and join captures pass. These checks intentionally do not compare
  generated identity values, token encoding or deployment-specific QR contents.

Validation environment: Darwin arm64, Rust 1.94.1. Run `cargo test --locked`,
`cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and
`git diff --check`. The full suite also exercises production enrollment and
profiles, guarding preservation of those routes. Final results are recorded in
the worker completion report. The final full suite passed all 31 tests, formatting,
strict Clippy and diff checks. The first full run failed the existing
`executable_relays_original_frames_in_order_and_reconnects_without_replay` test at
`tests/mtls.rs:346` with `Disconnected`; that test passed in isolation and in the
subsequent full run without a CoT code change. This remains a non-reproduced suite
failure, not a diagnosed fix. Fixtures use private temporary directories and
kill/wait both production processes; no reference or QA runtime is changed.

## Precise remaining scope

The scripted compiled-server create/join/restart/deny/idempotency acceptance is now
covered. No router or setup dependency remains for this core workflow. Coordinator
owns the ticket/backlog closure decision.

Native ATAK, iTAK and WinTAK were not exercised. Tokens are secure opaque handles,
not OTS RS256 JWTs; clients that decode or verify OTS JWT claims require further
compatibility work. QR connection metadata is empty because no externally
advertised hostname/port configuration exists. Existing initial-seam mission
metadata is retained as-is; new creations have the expanded response fields.
Certificate renewal does not transfer UID bindings or subscriptions automatically.
Changes/reconnect synchronization belongs to RT-13; passwords, invitations,
updates, delete, unsubscribe and role administration remain unsupported. Neither
the role metadata nor a token grants these unimplemented operations.

## Integrated verification

The mission route shares the HTTPS listener with enrollment, profiles and data packages. The integrated tree passed all 49 locked tests, formatting and Clippy. The compiled-process restart, denied identity and idempotent subscription checks passed.
