# RT-28a · Source-derived TAK v1 encoding implementation

The later [live official-reference comparison](rt-28a-live/README.md) records
successful synthetic exchanges and explicit negotiation lifecycle differences.
The unobserved-reference statements below describe this original snapshot.

This records the original implementation. The [main integration follow-up](rt-28a-merge.md)
adds directional channel checks, frame-start timing and session-local heartbeat
behavior while retaining the open reference and client qualification criteria.

Observed 2026-12-09. **Local synthetic checks only; official live-reference
acceptance and actual-client qualification remain open.** The coordinator
authorized proceeding from pinned source because RT-26 owns the unfinished
official reference deployment. No official server behavior is presented as a
live observation here. QA OTS containers, host configuration and Pixel were not
modified or used.

## Identity of the contract and implementation

Reference source: TAK Product Center Server `5.7-RELEASE-14`, commit
`5187abd46d827d37cfc5708805eced197a837e49`, inspected in the existing public
checkout `/tmp/rt26-official-57`. The [source manifest](rt-28a/sources.json)
records commit-bound URLs and SHA-256 digests. Relevant sources are
`StreamingProtoBufOrCoTProtocol.java`, `StreamingProtoBufProtocol.java`,
`StreamingProtoBufHelper.java` and the version-1 protobuf schemas.

Rusty baseline: `72c7462d91cb9fb5d37e2b927b25cb11c165a06d`.
The [snapshot manifest](rt-28a/snapshot.json) identifies the tested source and
fixtures; the enclosing Git commit identifies the complete change.
Toolchain: rustc `1.94.1 (e408947bf 2026-03-25)`, cargo
`1.94.1 (29ea6fb6a 2026-03-24)`, macOS arm64. Synthetic Rust clients use the
locked rustls/rcgen dependencies. The independent fixture encoder uses Python
standard-library XML, timestamps, little-endian doubles and protobuf wire tags.

## Source-derived contract and selected behavior

The source advertises `t-x-takp-v` with `TakProtocolSupport version="1"`,
recognizes `t-x-takp-q` / `detail/TakControl/TakRequest`, and sends an XML
`t-x-takp-r` with `TakResponse status="true|false"`. Supported requests switch
after the XML response; unsupported requests keep XML and reopen the request
window. The source uses a 60-second negotiation listener window. Without a
request, XML remains the encoding. Streaming binary frames are `bf`, unsigned
varint payload length, then `TakMessage`; this is the streaming format, not
the datagram header. Timestamps use epoch milliseconds. Unfamiliar detail goes
in `Detail.xmlDetail` without the enclosing detail tags. Opaque detail elements
take precedence over their typed counterparts.

Rusty selects opt-in `--encoding tak-v1` (API: `Limits.tak_v1 = true`). The
default `--encoding xml` preserves the old XML-only stream, without injected
announcements. Both modes retain authenticated certificate routing identity,
managed-device admission/revocation, bounded queues and write deadlines.
Negotiation responses and recipient encoding changes share the TLS lock, so
queued messages cannot cross the response boundary in the wrong encoding.
Control requests are consumed locally. Missing/unsupported version requests
receive false; this is a selected deterministic failure policy, not a reference
observation. Requests after the 60-second window are ordinary XML events.

Rusty bounds binary payloads by `frame_bytes` before allocating, rejects
zero/overflow/unterminated lengths, and bounds decoded XML separately. The
wire envelope adds at most six bytes. XML-to-binary conversion retains all
detail children in opaque XML, including inherited namespace declarations;
incoming typed detail fields are expanded and merged. UID, point, required
event attributes and supported optional attributes are represented by the
pinned schema. Arbitrary extra event/point attributes have no protobuf field.
Unrepresentable XML (for example missing point/time fields) is delivered to
XML peers but dropped for binary recipients, counted by the existing dropped
delivery metric; those recipients remain usable. This does not implement the
reference's large-message file-transfer fallback.

The existing frame deadline still includes waiting for the first byte and
resets after a whole event, including a negotiation request. Binary control-only
messages do not extend it. The default ten-second idle deadline can precede
the 60-second negotiation window: RT-06a owns that separate lifecycle issue.
The negotiation-window expiry was inspected in code, not exercised by a
60-second live test. No broader compatibility claim is made.

## Observed local checks

All new TLS scenarios bind `127.0.0.1:0`; the OS chooses a free port. Fresh,
distinct synthetic leaf certificates are signed by a test-only CA, and clients
verify the CA and `localhost` SAN. Private temporary directories use prefixes
`rt28a-encoding-`, `rt28a-failures-`, `rt28a-timeout-`, `rt28a-managed-` and are
removed by the fixture. No private keys are retained in the repository.

The dedicated captured run used ports 61071 (mixed encoding), 61070 (failure
isolation), 61072 (timeout) and 61073 (managed admission). The first three use
CA-only broadcast access: every authenticated sender/recipient shares the one
channel. The managed test enables one certificate and leaves a second
unregistered, then disables the enabled certificate after negotiation.
[TLS log](rt-28a/tls-tests.txt) includes actual addresses and synthetic identity
fingerprints. Subsequent full-suite ports differ by design.

| Check | Expected and actual |
| --- | --- |
| No request / unsupported 99 | XML delivery remains byte-exact; false response precedes successful retry with version 1. Passed. |
| Mixed recipients | XML sender reaches XML and binary recipients; binary sender reaches both XML peers with UID, point and unfamiliar nested detail intact. Passed. |
| Transition/read boundaries | Request plus binary frame in one write, seven-byte TLS writes and concatenated binary frames deliver in order; unit tests use all chunk sizes and every truncated prefix. Passed. |
| Invalid framing | Bad magic, zero size, varint overflow, malformed protobuf and 4097-byte declaration against 4096 limit close only the offender; healthy pair exchanges after each failure. Passed. |
| Disconnect | Disconnect in a partial request or immediately after a request leaves healthy clients exchanging. Passed. |
| Incomplete binary body | 800 ms frame deadline closes stalled peer while the healthy pair sends both directions every 100 ms. Passed. |
| Conversion | Independent golden bytes match; typed details merge with opaque precedence; namespaces survive; invalid fragment injection and decoded-size expansion are rejected. Passed. |
| Policy | Registered identity negotiates; disabling it closes the session; unregistered identity gets no announcement. Passed. |
| Legacy regressions | Existing XML, mTLS, queue, deadline, device, profile and startup tests pass. |

## Fixtures and commands

[XML](../../tests/fixtures/rt28a-event.xml) and
[binary](../../tests/fixtures/rt28a-event.pb) fixtures describe only synthetic
UID `rt28a-synthetic`, point (35, -110), `RT28A` callsign and unfamiliar detail.
[Golden frame hex](rt-28a/frame.hex) is human-reviewable. Minimal failing byte
arrays are retained directly in [codec tests](../../tests/encoding.rs) and
[TLS tests](../../tests/mtls.rs). These include `bf`, `bf80`, `bf00`,
`bf8120` (4097-byte declaration), `bf01ff`, and `bfffffffff10`; exact
assertions are the authoritative fixtures. TLS logs retain actual UTF-8 XML
announcements, requests and responses, including generated UIDs and timestamps.

```sh
python3 tools/reference/rt28a/golden.py --output /tmp/rt28a-golden.pb
cmp /tmp/rt28a-golden.pb tests/fixtures/rt28a-event.pb
cargo test --locked --test mtls tak_v1 -- --nocapture
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
git diff --check
```

The [full test log](rt-28a/cargo-test.txt), [format check](rt-28a/fmt.txt) and
[Clippy log](rt-28a/clippy.txt) record the final checks: 34 tests passed,
formatting passed without output, and Clippy passed with warnings denied.
No actual ATAK, WinTAK
or iTAK build was exercised; no map compatibility is claimed. Official
XML-only/success/unsupported/no-request exchanges and reference failure/limit
observations must still be captured after RT-26 establishes readiness.
