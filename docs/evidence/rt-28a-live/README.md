# RT-28a · Live official-reference encoding observations

Observed 2026-12-09 using synthetic Python TLS clients. **XML and version-1
protobuf exchanges succeeded on both servers; negotiation lifecycle and
malformed-input differences remain. No native-client or map qualification is
claimed.** This replaces the previously unobserved live-reference gap, not the
explicit compatibility limitations below.

## Snapshots and isolated configuration

Reference: TAK Server `5.7-RELEASE-14`, source commit
`5187abd46d827d37cfc5708805eced197a837e49`, using the cached adapted WAR and
schema manager from the [RT-26 continuation](../rt-26/official-5.7-continuation/README.md).
Both artifact hashes exactly match that study. Its `DISABLE_ESLINT_PLUGIN=true`
build adaptation, regenerated UI assets, unlocked frontend dependencies and
unrepaired generated-protobuf patch warning remain applicable. This is not a
byte-identical packaged release. All protobuf fixture point values are nonzero
(lat 35, lon -110, hae 12, ce 3, le 4): **zero-valued/proto2 compatibility is
still unqualified**. XML negotiation announcements/responses naturally contain
zero point values; they do not test zero-valued protobuf serialization.

Rusty snapshot: integrated `main` at
`1d12eb61baa669ca40ff85f7c7a76282611706e9`, debug executable built with
`cargo build --locked`, rustc/cargo 1.94.1, macOS arm64. No Rust code was changed
in this continuation. [Metadata](metadata.json) pins both artifact digests,
the executable digest, public certificate fingerprints and container states.

The retained RT-26 **synthetic** node-A configuration and encrypted PKI were
copied into the private mode-0700 directory listed in metadata. A fresh
PostGIS database applied all 94 schema updates: [schema log](schema.txt).
Reference config and messaging used Java 17, 512/1024 MiB heaps, two visible
processors and Ignite pool size four. Federation was disabled. No API process
was required for these TLS-stream observations. [CoreConfig](CoreConfig.xml),
[Ignite config](TAKIgniteConfig.xml), and [identity groups](UserAuthenticationFile.xml)
are saved with passwords redacted. Startup's geoid-data warning is retained
in the messaging log and did not prevent the observed nonzero-point exchanges.

Reference services/probes shared a `--network none` database namespace:
loopback TLS **28089**, PostgreSQL **15432**, with **no published host ports**.
The configured HTTPS ports 28443/28444/28446 were unused. Rusty used OS-assigned
host loopback **54140** (the earlier Rusty run used 53458). QA Pixel, QA port
18089 and the QA stack were untouched.

Clients verify the server CA and hostname `rt26-a` and present distinct
`rt26-sender`/`rt26-receiver` certificates. The official file-auth users share
group `RT26`; Rusty explicitly registers those same leaf identities and grants
both send and receive in channel `RT28A`. Thus both endpoints permit the
selected sender/recipient exchange, without disabling certificate validation
or Rusty's directional authorization. Keys and passwords remain outside Git.
Reference probes used CPython 3.11.18 from retained image `rt-26-fts:2.2.1`
with entrypoint overridden to Python only; no FTS service ran. Rusty probes
used host CPython 3.14.7.

## Expected and observed

The [reference trace](reference.json) and [Rusty trace](rusty.json) retain exact
sent XML/hex, received frame hex, decoded UID/point/detail and control frames.
Their `passed` values mean the scripted delivery checks succeeded, **not**
that the servers have identical behavior. Each failure case was followed by
successful delivery to a separate healthy recipient.

| Case | Official adapted 5.7 | Rusty |
| --- | --- | --- |
| XML-only, no negotiation request | UID, point and unfamiliar detail received in XML | Same semantic content; original XML retained |
| Unsupported version 99 | XML `TakResponse status=false`, subsequent XML delivery succeeds | Same |
| Version 1 on fresh session | XML `status=true`, then protobuf delivery | Same |
| XML→protobuf / protobuf→XML | UID, nonzero point and unfamiliar nested detail preserved | Same |
| Seven-byte binary writes and concatenated frames | Both received in order | Same |
| No request for 65 seconds | Remains XML, subsequent event delivered | Same |
| Version-1 request after 65 seconds | **Accepted**, followed by successful protobuf delivery | No response in 3 seconds; subsequent XML delivery succeeds |
| Version-1 retry after version-99 rejection | No response in 3 seconds, with zero or one second delay | Accepted with both delays |
| Bad magic `00` | No closure/data observed in 3 seconds | Closed |
| Malformed protobuf `bf01ff` | Closed | Closed |
| Truncated length `bf80` | No closure/data observed in 3 seconds | Same bounded observation; shorter than Rusty's 10-second frame budget |
| Declared 1,048,577-byte payload `bf818040`, no body | No closure/data observed in 3 seconds | Closed before body; exceeds configured 1 MiB limit |
| Disconnect during partial XML request | Healthy recipient still receives next event | Same |

Official output rewrites the event send time and appends a flow tag; binary
output may use typed detail fields. Semantic preservation is established for
the fixture, not arbitrary byte equality with the reference.

The late request was accepted after 65.006 seconds on the final reference run;
Rusty's corresponding wait was 65.003 seconds. This contradicts the prior
**source-derived expectation** of effective listener removal after 60 seconds.
The exact cause is not established. Rusty's selected 60-second request window
and retry support remain unchanged and are now explicit live compatibility
differences. Its fail-closed malformed/oversized framing policy is likewise
retained; a finite reference observation is not an unlimited-size or lifetime
guarantee. [Reference retry trace](retry.json) and
[Rusty retry trace](rusty-retry.json) preserve the follow-up requests/responses.

## Retained unsuccessful probes

[First reference attempt](reference-first-attempt.json) completed XML,
unsupported and fallback checks, then timed out waiting for a same-session
version-1 retry. The later dedicated retry experiment includes exact request
frames and reproduces no response over its bounded window; it does not prove
the original timeout's cause.

[First expiry attempt](reference-expiry-first-attempt.json) captured a true
late response, then timed out because the probe incorrectly continued decoding
that session as XML. This is a **probe expectation error**, not failed reference
delivery. The corrected probe follows the actual response mode and received
the next event in protobuf. [Earlier Rusty trace](rusty-first-run.json) retains
the matching original Rusty observations; final traces use the corrected probe
and add the oversized declaration.

## Reproduction, checks and cleanup

From the repository root, with the retained synthetic RT-26 cache available:

```sh
python3 tools/reference/rt28a/runtime.py
# Prints PRIVATE_RUNTIME; it also records that path in /tmp/rt28a-live-path.
# Wait for messaging readiness; the saved reference log records startup.
docker run --rm --network container:rt28a-live-db \
  --env-file PRIVATE_RUNTIME/runtime.env \
  --mount type=bind,src=PRIVATE_RUNTIME,dst=/runtime \
  --mount type=bind,src=ABSOLUTE_REPO/tools/reference/rt28a,dst=/probes,readonly \
  --entrypoint python rt-26-fts:2.2.1 /probes/live.py \
  --root /runtime/node/certs/files --label official-adapted-5.7-RELEASE-14 \
  --output /runtime/reference.json
# Same container arguments, replacing /probes/live.py and its options:
# /probes/retry.py --root /runtime/node/certs/files --output /runtime/retry.json
cargo build --locked
python3 tools/reference/rt28a/rusty_live.py PRIVATE_RUNTIME
python3 tools/reference/rt28a/collect.py PRIVATE_RUNTIME
docker rm -f -v rt28a-live-config rt28a-live-messaging rt28a-live-db
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
```

The dedicated Rusty retry probe ran during its 65-second idle window, using
the address in `rusty-address.txt`, copied encrypted PKI and `PASS` from the
private environment, and wrote `rusty-retry.json`. All scripts are committed
under [tools/ts/reference/rt28a](../../../tools/ts/reference/rt28a/) (ported from `tools/reference/rt28a/` in RT-52). The two long
probes ran asynchronously so the agent remained available during each window.

All **52 top-level locked Cargo tests passed**, formatting passed without
output, and Clippy passed with warnings denied: [test log](cargo-test.txt),
[Clippy log](clippy.txt). Python syntax, trace assertions, artifact pins,
JSON/XML parsing, local links and secret-material scans passed. Logs normalize
line endings, trailing whitespace and trailing blank lines for Git checks.

The three task-created service containers and their anonymous volumes were
removed: [cleanup](cleanup.txt). Probe containers used `--rm`; the Rusty
runner terminated and joined its listener. Cached artifacts and the private
temporary runtime remain available. Actual ATAK/WinTAK/iTAK observations,
zero-valued protobuf compatibility and negotiation-lifecycle parity remain
open. No claim about native-client display follows from these scripts.
