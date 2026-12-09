# RT-28a · Integration with channel policy and frame-start timing

Local merge on 2026-12-09 of RT-28a
`25908815a40d6e0f85b5325110f37a8ed3f526b0` with local `main` as resolved when
the merge began: `f890b15bbe3a3cb2986fa7818e6506ad6e0fbc67`, committed as
`31b96ff`. Main advanced during validation, so a second merge includes
`dc5a984f830fd775da7f5b6b37ad5fcbb520efbd` and its package HTTPS integration.
The enclosing final merge commit identifies the reconciled source. Main itself was
not edited and nothing was pushed. This supersedes the original RT-28a idle
deadline limitation; the original source-derived fixtures and evidence remain
historical records.

## Reconciled behavior

- Managed XML and protobuf data use the same certificate-derived sender
  identity and require a common channel with sender `send` and recipient
  `receive` permission. Admission and inbound device authorization remain in
  place. The writer rechecks recipient device status and directional policy
  before encoding/writing each queued delivery. CA-only operation retains the
  existing explicitly unmanaged broadcast behavior.
- XML starts its absolute completion deadline at the first markup byte;
  protobuf starts at its magic byte, including buffered frames and partial
  length prefixes. Completing a control-only binary message clears its
  deadline before waiting for another message. Idle time consumes no frame
  budget, and partial frames retain an absolute deadline.
- Authenticated `t-x-c-t` heartbeat events echo only to their originating
  session in that session's encoding, using the bounded writer and device
  authorization. They do not require channel membership and never become
  cross-session data traffic. Negotiation controls remain session-local.
- The CLI retains HTTPS enrollment/profile/package flags and commands together with
  `--encoding xml|tak-v1`; the audit configuration digest includes both.
  Dependency reconciliation retains main's locked packages and adds the codec
  dependencies and time parsing/formatting features.

## Verification

All 49 top-level tests passed with `cargo test --locked` (including the package
suite's separate restart-reader subprocess check). `cargo fmt --check` passed
without output. `cargo clippy --locked --all-targets -- -D warnings` passed.
Toolchain remains rustc/cargo 1.94.1 on macOS arm64.
[Full test output](rt-28a/merge-cargo-test.txt) ·
[Clippy output](rt-28a/merge-clippy.txt).
Log trailing blank lines were normalized for the Git whitespace check.

Two new mTLS integration tests exercise the merge specifically:

- `tak_v1_merge_directional_policy_and_session_heartbeats`: XML sender to
  binary recipient succeeds; reverse traffic is denied. Live permission
  reversal allows binary-to-XML and denies XML-to-binary. Removing all
  memberships denies both data directions while each peer still receives
  its own correctly encoded heartbeat and the other peer receives nothing.
- `tak_v1_merge_idle_and_control_only_frames_do_not_consume_completion_budget`:
  XML and binary sessions remain open across 600 ms idle with a 250 ms frame
  budget, including after a binary control-only frame. Subsequent mixed relay
  succeeds. An incomplete binary length prefix then times out without closing
  the idle XML pair, which successfully exchanges another event.

Both use fresh synthetic certificates, ticket-specific temporary directories
and OS-assigned loopback ports. The HTTPS profile integration fixture now runs
with `--encoding tak-v1`, covering actual CLI startup and authenticated profile
retrieval alongside the encoding option; enrollment tests retain the default
XML configuration. Existing directional-channel, revocation, idle, buffered
partial-frame, heartbeat, malformed framing and queue-limit checks also pass.

Official live-reference encoding comparison, the 60-second negotiation-window
expiry observation, and actual-client/map qualification remain open. No QA
device or QA host stack was used or modified, and no reference parity claim
was added. The coordinator retains ownership of the shared backlog.
