# RT-26: federation reference boundary

Observed 2026-12-09. **Reference study recorded; live federation acceptance remains open.** Two local FreeTAKServer instances were built and started, but both failed the CoT admission prerequisite. No successful remote event, authorization denial, cycle, or reconnect was observed. Do not mark RT-26 closed or dispatch RT-27 on the strength of this report.

## Identity and scope

- Reference: [FreeTAKServer v2.2.1](https://github.com/FreeTAKTeam/FreeTakServer/tree/v2.2.1), peeled commit `e90a304d2533875c6e7a3cc7a38bea9a17804117`. Its [release README](https://github.com/FreeTAKTeam/FreeTakServer/blob/e90a304d2533875c6e7a3cc7a38bea9a17804117/README.md) explicitly lists a federation service connecting FTS instances. This is an FTS-to-FTS reference, not a claim of official TAK Server v1/v2 interoperability.
- The [official Docker recipe](https://github.com/FreeTAKTeam/FreeTakServer/blob/e90a304d2533875c6e7a3cc7a38bea9a17804117/Dockerfile) and source were used without changes. The [Docker guide](https://github.com/FreeTAKTeam/FreeTakServer/blob/e90a304d2533875c6e7a3cc7a38bea9a17804117/README_DOCKER.md) warns that this deployment route is not well supported. The source tag is pinned even though that guide normally describes development builds.
- Built image: `sha256:aba912311cb843648d30f0817e36120f4627fb2ea38ad91e83a190344b75bf16`, local tag `rt-26-fts:2.2.1`. Base resolved to `python:3.11@sha256:540a82a61964e04df689de5f0a278cf15e192b5689df41a252f76b46786c6867`. Docker Engine 29.4.0, Linux aarch64 under OrbStack, Python 3.11.18, OpenSSL 3.5.10. [Installed dependencies](dependencies.txt) include digitalpy 0.3.13.7 and opentelemetry-sdk 1.46.1. Upstream leaves some dependencies unbounded; a fresh build can resolve differently.
- Scripted client: CPython 3.11.18 standard-library socket, `tools/reference/rt26/probe.py` (ported to [probe.ts](../../../tools/ts/reference/rt26/probe.ts) in RT-52). No ATAK, WinTAK, iTAK or PyTAK observation is claimed.
- Rusty TAK baseline: `6a9ddaba870347fc3ddcc7dbb7a746732a8515a6`. No Rust implementation or parity result was changed.
- Temporary checkout: `/tmp/rt-26-federation/fts`; containers `rt-26-fed-a` and `rt-26-fed-b`, each with `--network none`, no published host ports. All client probes used container loopback. The QA listener, device and host services were untouched. Generated keys and databases stayed in disposable container volumes, outside the repository.

## Expected exchange and actual first divergence

The intended topology is sender → A → one outgoing federation connection to B → receiver. Proposed names are `rt-26-a` and `rt-26-b`; fixture UID `rt-26-synthetic-001`, callsign `RT26-TEST`, point (35, -110). A successful observation must retrieve the UID and coordinates at B's client connection, not merely complete a write to A. The planned negative case is an untrusted or unidentified peer attempting the same event, with no delivery to B. Neither case reached federation configuration.

The bootstrap stage deliberately kept A and B in **separate network namespaces** until both client listeners passed. These containers cannot exchange traffic in this stage. A subsequent exchange needs a shared isolated network namespace with distinct ports (or an equivalent isolated local topology), federation enabled, an outgoing connection and a receiver. None of those later steps is claimed as performed.

| Check | Expected | Actual |
| --- | --- | --- |
| Tagged source build | Image builds | Passed using upstream Dockerfile |
| A: `127.0.0.1:22601` client admission | Accept synthetic event | Connection refused before send; [fixture and result](a-probe.json) |
| B: `127.0.0.1:22611` client admission | Accept synthetic event | Connection refused before send; [fixture and result](b-probe.json) |
| Peer identities | Authenticated A and B identities | Only configured node labels; no established peer session or certificate fingerprint observed |
| Permitted direction | Explicit A export / B import permission | Not configured at runtime; source exposes bidirectional transport, not established directional channel authorization |
| Successful remote event | B receiver retrieves UID and point | Not tested: admission prerequisite failed |
| Denied peer/channel | Unauthorized input rejected, no B delivery | Not tested; connection refusal is **not** an authorization denial |
| Cycle / reconnect | Bounded delivery and known duplicate behavior | Not tested |

The first startup errors concern component registration (for example, `ComponentManagement` is absent and `cot_management_facade.py` has inconsistent indentation). The log also reports federation component registration failure. The decisive client-visible divergence is connection refusal: the CoT and SSL CoT worker tracebacks end with `AttributeError: property 'span_exporter' of 'BatchSpanProcessor' object has no setter` in digitalpy's factory. The main container remains running, which is not readiness. Data-package startup also reports an existing SQLite table. Trailing whitespace was normalized in the saved logs; their messages are otherwise unchanged. See the complete synthetic [A startup log](a-startup.txt) and [B startup log](b-startup.txt).

Unavailable prerequisite: a working, reproducible FTS 2.2.1 dependency/deployment combination. This study did not patch reference code or invent a dependency downgrade and present it as released behavior. Repairing the environment requires rerunning these admission probes and recording the revised dependency lock before attempting federation. The precise telemetry-version fix has not been established.

## Evidence-based bounds before implementation

These are source findings and proposed Rusty TAK expectations, **not runtime parity claims**. All source links below are pinned to the selected commit.

| Concern | Reference evidence | Bound for RT-27 |
| --- | --- | --- |
| Wire format | [FederationServiceBase](https://github.com/FreeTAKTeam/FreeTakServer/blob/e90a304d2533875c6e7a3cc7a38bea9a17804117/FreeTAKServer/core/services/federation/federation_service_base.py) prefixes a serialized `FederatedEvent` protobuf with a four-byte big-endian length. The [receiver](https://github.com/FreeTAKTeam/FreeTakServer/blob/e90a304d2533875c6e7a3cc7a38bea9a17804117/FreeTAKServer/core/services/federation/federation.py) reads header and body with separate `recv` calls. | Do not equate XML client relay with federation. Preserve a complete frame fixture and exercise fragmentation and size limits before claiming compatible framing. |
| Peer identity and trust | The server's `_create_context` loads its own certificate but does not set `CERT_REQUIRED` or load peer trust roots. `_accept_connection` uses source IP for the peer name, assigns a random UUID and records federate `unknown`; certificate-CN extraction is commented out. The [client](https://github.com/FreeTAKTeam/FreeTakServer/blob/e90a304d2533875c6e7a3cc7a38bea9a17804117/FreeTAKServer/core/services/federation/FederationClientService.py) uses `PROTOCOL_TLSv1_2`, loads its certificate and sets `DEFAULT@SECLEVEL=1`, without configuring certificate verification. | This code does not establish the explicit peer trust required by RT-27. Require a verified certificate identity bound to configured peer policy; test missing, unknown and wrong-identity certificates. This is a deliberate security requirement, not inherited FTS parity. Runtime anonymous-peer behavior is still untested. |
| Direction and channels | Both federation services register as sources and receivers in [FTS.py](https://github.com/FreeTAKTeam/FreeTakServer/blob/e90a304d2533875c6e7a3cc7a38bea9a17804117/FreeTAKServer/controllers/services/FTS.py). [DestinationValidationHandler](https://github.com/FreeTAKTeam/FreeTakServer/blob/e90a304d2533875c6e7a3cc7a38bea9a17804117/FreeTAKServer/core/services/federation/handlers.py) filters directed messages against advertised recipient callsigns. The newer [federate group API functions](https://github.com/FreeTAKTeam/FreeTakServer/blob/e90a304d2533875c6e7a3cc7a38bea9a17804117/FreeTAKServer/components/extended/federation/controllers/federation_api_controller.py) include placeholder returns. | An outgoing connection initiator is not a one-way export policy, and a callsign filter is not channel authorization. Specify independent import/export channel allowlists and denial tests; their interoperability mapping remains open. |
| Loops | [AddDataToCoTList.send](https://github.com/FreeTAKTeam/FreeTakServer/blob/e90a304d2533875c6e7a3cc7a38bea9a17804117/FreeTAKServer/core/util/AddDataToCoTList.py) avoids returning data to the same origin service. That is service-level suppression, not a network-wide visited-peer set. The [protobuf serializer](https://github.com/FreeTAKTeam/FreeTakServer/blob/e90a304d2533875c6e7a3cc7a38bea9a17804117/FreeTAKServer/core/serializers/protobuf_serializer.py) conditionally removes `_flow-tags_`; it establishes no durable deduplication guarantee. | Do not infer arbitrary-cycle safety or exactly-once delivery. Before implementation, define bounded hop/deduplication behavior and an event identity distinct from UID alone (UIDs may be updated). Validate a reciprocal A↔B connection cycle and a three-peer cycle, with counts and a finite observation window. A concrete compatible algorithm is still a design decision. |
| Reconnect | The client `connect_to_server` makes a ten-second connection attempt and records status `Disabled` plus `lastError` on failure. The base disconnect path removes the active session. The inspected services contain no reconnect retry loop. [FederationTable](https://github.com/FreeTAKTeam/FreeTakServer/blob/e90a304d2533875c6e7a3cc7a38bea9a17804117/FreeTAKServer/services/rest_api_service/rest_api_service_main.py) emits CREATE when enabling a previously disabled record. | Treat reconnect as operator-triggered in the inspected path until measured otherwise; no durable event replay is established. Rusty's retry/backoff, reauthentication and replay/duplicate policy must be explicit. Measure pre-disconnect, disconnected and post-reconnect events separately. |

## Reproduce the failed prerequisite

Use a fresh ticket-specific directory if the sample path or container names already exist. Never remove someone else's container. Build/start commands below reproduce this study, not a complete federation harness. Runtime containers have no network access; only the build downloads public dependencies.

```sh
git clone --depth 1 --branch v2.2.1 https://github.com/FreeTAKTeam/FreeTakServer.git /tmp/rt-26-federation/fts
git -C /tmp/rt-26-federation/fts rev-parse HEAD
docker build -t rt-26-fts:2.2.1 /tmp/rt-26-federation/fts
docker run -d --name rt-26-fed-a --network none -e FTS_NODE_ID=rt-26-a -e FTS_USER_ADDRESS=127.0.0.1 -e FTS_DP_ADDRESS=127.0.0.1 -e FTS_API_ADDRESS=127.0.0.1 -e FTS_COT_PORT=22601 -e FTS_FED_PORT=22603 rt-26-fts:2.2.1
docker run -d --name rt-26-fed-b --network none -e FTS_NODE_ID=rt-26-b -e FTS_USER_ADDRESS=127.0.0.1 -e FTS_DP_ADDRESS=127.0.0.1 -e FTS_API_ADDRESS=127.0.0.1 -e FTS_COT_PORT=22611 -e FTS_FED_PORT=22613 rt-26-fts:2.2.1
docker logs rt-26-fed-a
docker logs rt-26-fed-b
# After initial certificate generation and startup, from the repository root:
docker exec -i rt-26-fed-a python - 22601 < tools/reference/rt26/probe.py
docker exec -i rt-26-fed-b python - 22611 < tools/reference/rt26/probe.py
docker exec rt-26-fed-a python -m pip freeze
# Only the two containers created above, including their anonymous test volumes:
docker rm -fv rt-26-fed-a rt-26-fed-b
```

Both probe commands returned exit 2 in this run. They refresh event timestamps, expose the exact synthetic fixture in JSON and report remote delivery as untested. They deliberately do not interpret a successful `sendall` as received or federated data. The preserved dependency inventory and image digest identify the actual run; the mutable upstream base and unbounded dependencies mean the commands alone are not a dependency lock.

Verification: probe Python syntax, saved JSON parsing, local Markdown links and `git diff --check` passed. Both disposable containers and their anonymous volumes were removed with `docker rm -fv` after collection. The local built image and public source checkout were retained. No Rust files changed, so Cargo checks were not applicable.

## Closure and next observable criteria

- [x] Select a documented public release, preserve source/build identity and record first divergence.
- [x] Record source-based loop, reconnect and trust expectations before implementation, with uncertainty visible.
- [ ] Establish a working reference runtime and record authenticated peer identities and configured permitted directions.
- [ ] Deliver the fixture to a remote scripted receiver and record a real denied peer/channel case.
- [ ] Measure cycle/reconnect delivery counts and duplicate behavior; then compare the same cases with Rusty TAK.

The coordinator owns the shared [backlog](../../backlog.md) and [parity tracker](../../parity.md). Link this evidence as a blocked reference study, leave federation unverified, and retain RT-26's live acceptance gap. A second reference with functioning peer trust may be needed to bound RT-27's authorization contract.

## Alternate official reference follow-up

The [TAK Product Center Server 5.7-RELEASE-14 attempt](official-5.7/README.md) records a separate pinned source acquisition and build/readiness investigation. Its results do not replace the FTS observations above or close the live acceptance gap.

A later [official-server continuation](official-5.7-continuation/README.md) completed an adapted build and recorded authenticated two-peer delivery, group denial, duplicate-link prevention and bounded reconnect observations. Its scope and remaining gaps are recorded separately; the FTS failures above are preserved.
