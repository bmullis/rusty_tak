# RT-05 scripted exchange — 2026-12-09

The comparison is complete for the local scripted combination below. Both servers
delivered TEST-001 in order after client announcements and delivered a fresh event
after the recipient reconnected. Two real differences remain: OTS requires an EUD
announcement before subscribing the recipient, and OTS serializes XML again while
Rusty TAK preserves the event frame. This is not a claim of full protocol parity.

## Reproduce

From the repository root, with Python 3.11+, Cargo and a running Docker engine with
Compose available:

```sh
sh tools/reference/compare_exchange.sh --output /tmp/rt-05-exchange.json
```

The command creates a temporary Python environment, installs `pytak==7.6.1`, builds
Rusty TAK with the lockfile, provisions a fresh isolated OTS project and runs both
exchanges. It removes its Python environment, containers, project volumes and
temporary credentials/logs. The requested JSON output survives. Ports 25089 (OTS)
and 25090 (Rusty TAK) must be free; `--ots-port` and `--rust-port` override them.
An immediate rerun can encounter sockets still in teardown; wait for the port to
be reusable or choose different ports. One development rerun failed that preflight
before starting any service, then the same command succeeded after teardown.
The harness rejects QA port 18089 and does not operate any Android device.

## Build and configuration

- Integrated Rust source baseline: `48b077cd6b84421480492a54ba70bfb84a421890`;
  no Rust implementation changed for RT-05. Debug binary SHA-256:
  `b3d133233412522434848729c8d3868d754b8a89c04ae75127810da840d57ea8`.
- rustc 1.94.1 (`e408947bf 2026-03-25`), Cargo 1.94.1
  (`29ea6fb6a 2026-03-24`), Darwin arm64, Python 3.14.7.
- OTS 1.7.0, asserted at runtime, linux/amd64 image
  `sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`.
  RabbitMQ image
  `sha256:d74949457982b2e9d353f8c983f6b490b3b19b83c75209761c338df4c886fc52`.
  Docker engine 29.4.0 and Compose v5.1.2; cached images were used.
- Sender: PyTAK 7.6.1 `protocol_factory`, as in the pinned one-event sender,
  with a persistent connection for the ordering/reconnect sequence. Recipient:
  Python standard-library asyncio/ssl with complete XML-event framing.
- Both sender and recipient negotiated TLS 1.3 during the exchange. Server CA
  and `localhost` hostname verification remain enabled. The reused RT-04 setup
  also checks positive client authentication and missing-certificate rejection
  separately under TLS 1.2 before the exchange.
- The [RT-04 setup](rt-04-reference-rebuild.md) supplies OTS SQLite, one parser,
  RabbitMQ transient-queue compatibility, disabled TCP/plugins/MediaMTX and
  loopback-only published TLS. Web and RabbitMQ have no published host ports.
- Distinct enabled users `rustytak-sender` and `rustytak-recipient` have enabled
  IN/OUT membership in OTS `__ANON__`. Fresh OTS-issued client certificates,
  localhost server certificate and CA are also supplied to Rusty TAK:
  `--bind 127.0.0.1:25090 --cert localhost.pem --key localhost.nopass.key
  --client-ca ca.pem`. Rusty TAK admits both certificates into its one ephemeral
  broadcast channel. This gives equivalent send/receive permission for these two
  clients; it does not establish equivalence of authorization models.

The [raw JSON](rt-05-exchange.json) records build/image IDs, harness source hashes,
public certificate fingerprints, exact transmitted fixtures and received frames.
It contains no private keys or account passwords. The containing commit identifies
the harness snapshot; its recorded Git HEAD is the unchanged server baseline.

## Exchange and actual observations

Every marker uses UID `rustytak-test-001`, callsign `TEST-001`, latitude `35.0000`
and longitude `-110.0000`. Four events have fresh UTC timestamps, five-minute
expiry and remarks `RT05 sequence 1` through `RT05 sequence 4`. The same generated
bytes are used for both servers. Client announcement UIDs are separate from the
marker UID. A received recipient-to-sender announcement establishes routing
readiness before the ordered send, including after reconnect.

| Observation | OTS 1.7.0 | Rusty TAK baseline |
| --- | --- | --- |
| Before `<takv>` announcements | Neither peer received the other's event in its one-second observation window | Each received the other's event |
| Sequences 1 and 2 in one PyTAK write | Exactly 1, then 2, with expected UID, callsign and coordinates | Same |
| Frame representation | Attributes reordered and spaces before `/>` removed | Original event frame preserved |
| Sender echo after ordered write | None in 0.3 seconds | None in 0.3 seconds |
| Recipient disconnected; sequence 3 sent | Sender remained connected | Sender remained connected |
| Same recipient certificate reconnected | No marker replay observed | No marker replay observed |
| Sequence 4 after renewed routing readiness | Exactly sequence 4 with expected fields | Same |

The collector observes each ordered/fresh phase for two seconds. Reconnect replay
is observed for one second before the readiness announcement and 0.3 seconds after
it; no sequence 3 appears in the subsequent two-second fresh-event observation
either. The recipient closes its TLS connection, waits 0.5 seconds, sequence 3 is
sent, and another 0.5 seconds elapses before reconnect. This is a finite reconnect
observation, not a durability or delivery-acknowledgement guarantee. Frame byte
comparison excludes inter-event whitespace; the full JSON retains complete XML
frames, not a packet capture.

## First divergence and retained fixture

The earliest difference is receipt before an EUD announcement: Rusty TAK relays
immediately after mutual TLS; OTS does not subscribe either unannounced peer.
The [single-event fixture](rt-05-unannounced.xml) is the smallest exercised input
retained for that difference, taken from `ots.unannounced_probe` in the JSON.
Send it from one authenticated connection while the other has not announced;
the later readiness announcement adds `<takv>` and a distinct contact callsign.
The harness regenerates timestamps on each run rather than replaying expired XML.

The first development attempt used only a bare event as its readiness probe and
timed out on OTS. Inspection of `eud_handler/client_controller.py` inside the pinned
image explained this: `parse_device_info` requires `<takv>`, `<contact>` and a UID
before declaring/binding recipient queues. The final harness explicitly retains
that pre-announcement phase, then announces both peers identically against both
servers. It does not conceal the admission difference with a Rust server change.
Once announced, the first delivered marker also demonstrates the XML serialization
difference; values and ordering still match.

## Checks and remaining scope

The exact evidence-producing command was
`sh tools/reference/compare_exchange.sh --output docs/evidence/rt-05-exchange.json`.
It exited 0; both servers reported
`ordered_values_match=true`, `fresh_values_match=true` and no replayed marker
events. OTS reported `ordered_bytes_match=false`; Rusty TAK reported `true`.
The setup's certificate rejection checks and teardown completed successfully.
Python AST parsing, `sh -n tools/reference/compare_exchange.sh` and
`git diff --check` passed. `cargo build --locked` passed as part of the run.
No Rust code changed, so the roadmap's Rust-change test/fmt/Clippy requirement is
not triggered by this ticket.

Both RT-05 evidence criteria are met. The announcement and serialization
differences remain open parity gaps, not hidden failures or repaired behaviors.
No Android map display, arbitrary unknown detail preservation by OTS, channel
isolation, restart recovery, TLS-version matrix or long-duration replay behavior
is claimed. QA port 18089 and the Pixel were untouched. The coordinator owns the
backlog checkbox and should link this report when integrating the commit.

## Integrated rerun

After merging the HTTPS and CoT reference fixtures, ran the comparison again from main on ports 25189 and 25190. Both servers matched ordered and fresh marker values and showed no offline replay. Rusty TAK preserved the frame bytes. Setup checks and teardown passed.
