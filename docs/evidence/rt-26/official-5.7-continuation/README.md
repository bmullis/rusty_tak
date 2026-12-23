# RT-26: official reference build and live two-peer observations

Observed 2026-12-09. **Reference readiness, authenticated federation v2 delivery, group denial, duplicate-connection prevention and bounded reconnect behavior were observed.** This continues the [time-boxed build attempt](../official-5.7/README.md), preserving its failures. The coordinator owns backlog, ticket and integration decisions. No Rusty TAK or mobile-client parity is claimed.

## Reference and build identity

Reference: [TAK Product Center Server 5.7-RELEASE-14](https://github.com/TAK-Product-Center/Server/tree/5187abd46d827d37cfc5708805eced197a837e49), commit `5187abd46d827d37cfc5708805eced197a837e49`. The previous report pins the official configuration guide and source acquisition. This continuation reused `/tmp/rt26-official-57` and cache image `rt26-official-build-cache:5.7`, ID `sha256:533b62095862779a3372e7394e2303029bcaeaf3e5d6b9b5b3c19b26bb2c0abf`.

- First continuation: install Ubuntu `patch 2.7.6-7build2`, then `./gradlew --no-daemon bootWar bootJar shadowJar` with `GRADLE_USER_HOME=/gradle`. Omitting `clean` intentionally reused the earlier generated/compiled artifacts. [Build log](build.txt), [exit state](build-state.json). All **55 core tests passed**, zero failures/errors/skips in 15 suites; [XML-report metadata](core-tests.json). The build then failed at `:takserver-tool-ui:bundle`: ESLint reported an unknown `jest/globals` environment. It exited 1 after 4m05s, rather than being interrupted.
- Build-only adaptation: retain the dependency cache with `docker commit rt26-official-continuation rt26-official-continuation-cache:5.7` (ID `sha256:1addddc52b8f076d2a539ba3dcb0b0646fc351e80e05ea5745108aff2f762e04`), then rerun the same Gradle command with **`DISABLE_ESLINT_PLUGIN=true`**. The installed `react-scripts/config/webpack.config.js` explicitly supports this environment flag. It bypasses frontend ESLint; it does not disable Java tests, TLS verification or server authorization. [Adapted build log](build-no-ui-lint.txt), [exit state](build-no-ui-lint-state.json): exit 0, `BUILD SUCCESSFUL in 3m 15s`, 83 actionable tasks. The core test task reused its successful result.
- Runtime Java: Temurin 17.0.21.1+2, Linux amd64 emulation under OrbStack/Docker 29.4.0, base `eclipse-temurin:17-jdk-jammy@sha256:8fa8154a51eb54bcc7d2579576ed1003beeb81e1efd6b9b2e2bee92d3e42ece3`. [WAR/schema-manager SHA-256](artifacts.sha256) identifies the actual artifacts launched.
- No handwritten reference source or Java code was edited. The upstream bundle/deploy task regenerated two **tracked UI assets**; [diff summary](reference-generated-diff.txt), [asset hashes](generated-ui.sha256). npm resolved dependencies during the build and warned about Node engine compatibility. This is an explicitly adapted source build, not a byte-identical packaged official release or a fully locked dependency build.

## Generated patch diagnosis

[Patch probes](patch-probes.json) execute `patch --dry-run --batch TARGET proto2compatFix.patch` against the actual generated file. The original target returns exit 2 because `build/generated/source/proto/.../GeoEvent.java` does not exist. Changing only the target to `build/generated/sources/proto/.../GeoEvent.java` returns exit 1: both hunks fail. These probes modify no source.

Three findings explain why merely installing `patch` did not repair the upstream task:

1. The [build task](https://github.com/TAK-Product-Center/Server/blob/5187abd46d827d37cfc5708805eced197a837e49/src/takserver-protobuf/build.gradle#L102) names the singular directory; code generation uses the plural directory.
2. The [legacy patch](https://github.com/TAK-Product-Center/Server/blob/5187abd46d827d37cfc5708805eced197a837e49/src/takserver-protobuf/proto2compatFix.patch) removes `field != 0D` guards. Current generated Java uses `Double.doubleToRawLongBits(field) != 0`, so the old hunks do not match.
3. `compileJava.finalizedBy(tasks.applyGrpcPatch)` schedules patching after compilation. Even a matching generated-source patch at that point would not establish that the already compiled class contains the change.

The Ant patch failure is logged but does not fail the adapted Gradle build. It was **not repaired or suppressed** in this study. Rebasing/reordering it would change generated serialization and needs a separate compatibility test. All transmitted fixture point values here are nonzero; these observations do not establish zero-valued-field or proto2/proto3 compatibility.

## Isolated runtime and readiness

All runtime services and scripted clients shared the network namespace of `rt26-official-db`, which used **`--network none`**. PostgreSQL listened on `127.0.0.1`; no host ports were published. Build containers separately used ordinary bridge networking to download public dependencies. [Container state before cleanup](container-state-before-cleanup.json) records network modes, image IDs and exits without environment secrets.

Database image: `postgis/postgis:15-3.3@sha256:a2fc46b52819d25add4ed93d3da83e106e17ea3ace6883cce3791631c9820bb2`, Linux amd64; [pull log](postgis-image.txt). A used database `cot`; B used `cot_b` with the PostGIS extension. The pinned schema manager applied 94 updates successfully to each: [A schema](schema.txt), [B schema](b-schema.txt). [Database readiness](database-readiness.txt).

Each node ran the upstream `setenv.sh` and separate `config,duplicatelogs`, `messaging,duplicatelogs` and `api,duplicatelogs` profiles against its WAR. `-XX:ActiveProcessorCount=2`, explicit 512–1024 MiB heaps, and Ignite pool size 4 bounded resource use. The API used `-Dkeystore.pkcs12.legacy`. Configuration starts before messaging, but waits for the messaging process's Ignite server; waiting for configuration startup completion before launching messaging would stall this deployment.

| Setting | A | B |
| --- | --- | --- |
| Client TLS | `127.0.0.1:8089` | `127.0.0.1:18089` |
| Admin HTTPS | `127.0.0.1:8443` | `127.0.0.1:18443` |
| Federation v2 | `127.0.0.1:9001` | `127.0.0.1:19001` |
| Ignite discovery / communication base | 47500 / 47100 | 48500 / 48100 |
| Server ID | `8837f203a59d4aca9011a0a69c4a5242` | `8cc6d50e29474522b8b256eb30fae17b` |
| Server certificate CN | `rt26-a` | `rt26-b` |
| Issuing CA CN | `rt26-a-ca` | `rt26-b-ca` |

Local aliases `rt26-a` and `rt26-b` resolve to loopback in the initiating messaging containers. Default QUIC inputs were removed to focus on TLS. Federation was initially disabled. The upstream `makeRootCa.sh`/`makeCert.sh` generated independent synthetic CAs and server/client identities; credentials were generated and stored only under the private `/tmp/rt26-official-runtime` directory. Public identity [SHA-256 fingerprints](certificate-fingerprints.json) are retained, not PEM keys or certificates.

[A configuration](a-CoreConfig.xml), [B configuration](b-CoreConfig.xml), [A Ignite](a-TAKIgniteConfig.xml), [B Ignite](b-TAKIgniteConfig.xml), and [client group assignments](a-UserAuthenticationFile.xml) are redacted snapshots of the permitted topology before later negative tests. `REDACTED` values must be replaced with newly generated secrets when reproducing. Each node's sender and receiver are in `RT26`; the separate admin identity has `ROLE_ADMIN`.

The client is CPython 3.11.18 from the retained `rt-26-fts:2.2.1` image, ID `sha256:aba912311cb843648d30f0817e36120f4627fb2ea38ad91e83a190344b75bf16`, with its entrypoint overridden to **Python only**. No FTS server runs in these probes. The historical `local_probe.py` script (removed in RT-52; preserved in git history) verifies the server CA and hostname, presents its client certificate, sends fresh synthetic CoT, and waits for a second authenticated client's received event. Both nodes passed: [A received event](local-probe-ready.json), [B received event](b-local-probe.json). Early connection-refused probes are retained separately as startup observations, not authorization denials.

## Authenticated federation observations

Following guide sections 12.2–12.4, federation was enabled and each remote CA was imported into the separate federation trust store using `keytool -importcert`: [import result](trust-import.txt). A's outgoing connection used protocol 2, `rt26-b:19001`, reconnect interval 5 seconds and unlimited retries. A's remote-CA defaults exported `RT26`; B's imported `RT26`. No reverse groups, token auth, automatic group mapping or duplicate-connection override were enabled. Runtime API records confirm these settings and peer identities: [A federate](a-federates.json), [B corrected identity](b-federates-corrected.json), [outgoing connection](a-outgoing-initial.json), [active connection after restart](active-after-reconnect.json).

| Case | Actual observation | Evidence |
| --- | --- | --- |
| First attempted event, invalid setup | Zero deliveries. B had inherited A's generated `network.serverId`; B logged that the event was already processed. This is a setup error, not a reference authorization failure. | [Original trial](authorized.json), [B messaging log](b-takserver-messaging.log) |
| Corrected permitted A→B | One event in 15 seconds, matching UID `rt26-authorized-002` and point (35, −110), with both distinct flow tags. | [Received payload](authorized-corrected.json) |
| Denied group | Remove B's `RT26` inbound group through the authenticated API; zero deliveries in 15 seconds, no client transport error. | [Successful policy update](deny-import-update.json), [empty inbound policy](denied-policy.json), [denied trial](denied.json) |
| Restored control | Restore the inbound group; one new event in 15 seconds. | [Restore response](restore-import-update.json), [received event](restored.json) |
| Unidentified peer | Federation TLS 1.2 handshake without a client certificate rejected with a TLS handshake-failure alert. No CoT sent in this probe. | `anonymous_peer_probe.py` (git history), [result](anonymous-peer.json) |
| Reciprocal connection attempt | B→A request accepted by the API, then disabled with `duplicate federation connection`. Default protection remained enabled; the attempted two-link cycle was not established. Existing A→B delivered one event in 30 seconds. | [Valid request](reciprocal-valid-request.json), [status](reciprocal-valid-status.json), [delivery count](reciprocal-valid-delivery.json) |
| Automatic reconnect | During B's server-ID correction/restart, A logged eleven retries at approximately five-second intervals, then established a new v2 subscription; the corrected permitted trial delivered successfully. | [A messaging log](a-takserver-messaging.log) |
| Operator disconnect/reconnect with continuous receiver | Send before disconnect; disable A's outgoing connection via API and verify `DISABLED`; send while disconnected; re-enable and verify `CONNECTED`; send after reconnect. Counts were **before 1, offline 0, after 1** with B's receiver continuously connected. No offline replay appeared in the 15-second post-reconnect window. | `reconnect_probe.py` (git history), [transitions, fixtures and received events](reconnect.json) |

The first reciprocal API request used a hyphenated display name and received HTTP 400 before any connection attempt: [validation response](reciprocal-request.json). Retrying with API-valid `RT26BtoA` produced the duplicate-connection result above. The initial name-validation trial and its delivery window are retained but are not evidence of cycle handling.

The anonymous-peer probe establishes handshake rejection only; the generic TLS alert alone does not isolate every possible handshake failure cause. The controlled group-permission change, bracketed by successful delivery, is the stronger authorization-denial observation.

The historical `federation_probe.py` script parses complete received XML events and counts the test UID over the stated window. `api.py` verifies the target hostname and CA and uses the synthetic admin certificate (both historical Python scripts were removed in RT-52 and remain in git history). A successful write alone is never counted as delivery. Neither zero deliveries over a finite window nor one delivery establishes a universal loss/duplicate guarantee.

## Reproduction outline and remaining scope

1. Use the pinned public checkout and Java 17 Linux environment from the earlier report. Install `patch`; run `DISABLE_ESLINT_PLUGIN=true ./gradlew --no-daemon bootWar bootJar shadowJar`. Record the patch warning, lint bypass and resulting artifact hashes.
2. Create fresh synthetic secrets outside Git, an isolated `--network none` PostGIS container, two databases, and independent CAs with the upstream certificate scripts. Populate the redacted configuration snapshots with the new secret values and CA fingerprints, ensuring distinct `network.serverId` values. Use `keytool -storepass:env PASS` rather than recording passwords in commands.
3. Run the schema manager's `upgrade` for each node. Start config, messaging and API in the database container's network namespace with no published ports. Mount each node's private directory at `/opt/tak`; use the listed ports and disjoint Ignite settings. Verify local delivery before federation. For the local probe supply `PASS`, plus `RT26_PORT=18089` and `RT26_HOSTNAME=rt26-b` for B.
4. Import the remote public CA into each federation trust store, enable federation and restart. Configure the permitted groups and one outgoing v2 connection. Use fresh identities/fingerprints in API mutations; saved IDs are specific to this disposable run.
5. Run the supplied Python probes in that same isolated namespace. Federation/API probes expect both private node directories beneath `/runtime` and `PASS` in the environment. Pass a fresh UID and window to `federation_probe.py`; keep mutation and collection order as documented above.

Remaining gaps: no three-peer cycle, unknown-but-present peer certificate, zero-valued protobuf compatibility, sustained load, long-disruption replay, mission sync or mobile client test; no Rusty TAK comparison. Duplicate-link prevention is narrower than arbitrary-cycle safety. The generated patch problem remains unresolved despite the successful nonzero-point exchange. These limits must accompany any use of this evidence to bound RT-27.

## Validation and cleanup

The evidence checks parse all JSON/XML, validate Python syntax and local links, assert the observed counts and received coordinates, and scan for the generated secret/private-key material; staged `git diff --check` passes. No Rust files changed, so Cargo checks are not applicable. Logs normalize line endings, trailing whitespace and tabs; NUL is shown as `<NUL>`. Passwords are redacted. API X.509 objects are replaced by certificate SHA-256 summaries to avoid committing raw credential material.

All 17 named containers in the saved state inventory and their anonymous volumes were removed after collection; short-lived probes used `--rm`. No host listeners, QA services or device configuration were changed. Public source/build caches/images and the mode-0700 private runtime directory remain outside Git for local continuation. The backlog and parity tracker are unchanged.
