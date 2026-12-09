# RT-26 alternate reference: official TAK Server 5.7

Observed 2026-12-09. **Public source obtained; readiness not established within the 15-minute budget. All live acceptance cases remain untested.** This follow-up preserves the [earlier FTS study](../README.md). The coordinator owns backlog and parity changes. No Rusty TAK parity is claimed.

The subsequent [build continuation and live two-peer observations](../official-5.7-continuation/README.md) completed an explicitly adapted build and exercised readiness, authenticated delivery, group denial, duplicate-link prevention and reconnect. The historical time-boxed results below remain unchanged.

## Reference identity and supported configuration

The public [TAK Product Center Server release 5.7-RELEASE-14](https://github.com/TAK-Product-Center/Server/releases/tag/5.7-RELEASE-14) resolves to commit `5187abd46d827d37cfc5708805eced197a837e49`. The [saved release response](release.json) has an empty `assets` array: GitHub provides source archives, but no prebuilt server package for this release. Source was cloned anonymously to `/tmp/rt26-official-57`; no TAK account or third-party server was used.

The pinned [development instructions](https://github.com/TAK-Product-Center/Server/blob/5187abd46d827d37cfc5708805eced197a837e49/README.md) support Linux/macOS with Java 17 and prescribe `./gradlew clean bootWar bootJar shadowJar`. The wrapper selects Gradle 8.10.2. The pinned [configuration guide](https://github.com/TAK-Product-Center/Server/blob/5187abd46d827d37cfc5708805eced197a837e49/src/docs/TAK_Server_Configuration_Guide.pdf) has SHA-256 `84a6424b093396f8315c4761999c9bad4019455828e8da6d0fb01b1a114295bd`.

That guide establishes a suitable documented authenticated federation reference:

- Sections 12.2–12.4, printed pages 45–47: enable federation, restart, exchange public CA certificates into separate federation trust stores, create one outgoing connection, and configure incoming/outgoing filtering groups on both peers. The connection form selects protocol, destination port and reconnect interval.
- Section 12.5, page 48: optional remote-to-local group mapping. Its documented fallback to ordinary federate groups must be considered when constructing a denied-group case.
- Section 12.7, pages 50–51: mission disruption tolerance. This is not evidence that ordinary live CoT events are durably replayed.

The intended normal configuration is mutual certificate authentication, separate synthetic CAs for A/B/C, explicit group permissions and one connection per peer pair. Token authentication is unnecessary. No reference source edits, dependency substitutions or relaxed authentication are part of this attempt.

## Attempt and readiness gate

The acquisition/readiness budget was 15 minutes, beginning approximately 22:58 UTC. Build downloads may use the public Internet; test runtime traffic must use an isolated loopback namespace, with no host-published ports. No client device, QA service or existing container is part of the test.

1. Anonymous clone and release API retrieval succeeded.
2. Native macOS 27.0.1 arm64 build, Temurin 17.0.20.1+1, fresh `GRADLE_USER_HOME=/tmp/rt26-official-gradle`: exited 1 after 50 seconds. [Full build output](build.txt) stops at `:takserver-protobuf:generateProto`. The downloaded `protoc-gen-grpc-java-1.65.1-osx-aarch_64.exe` is executable by its owner, but `file` identifies it as Mach-O **x86_64**. The generator reports that the program is absent or not executable. This is a build prerequisite failure, not a federation rejection.
3. Retried the unchanged build in Linux amd64 using Docker Engine 29.4.0 under OrbStack, with upstream Java 17 image `eclipse-temurin:17-jdk-jammy@sha256:8fa8154a51eb54bcc7d2579576ed1003beeb81e1efd6b9b2e2bee92d3e42ece3`; [pull output](linux-image.txt), [build output](linux-build.txt). Container name: `rt26-official-build`. The container runs build tasks only, has no published ports and mounts only the disposable source checkout. Java reports Temurin 17.0.21.1+2. The source tag pins the reference; the logs/image pin identify this build environment, not a complete transitive dependency lock.
   This build passed protobuf generation, then exited 1 after 2m33s because the upstream `applyGrpcPatch` task requires the missing OS executable `patch`. It also logged a native file-watcher error, but continued compilation past it.
4. Preserved the downloaded build cache with `docker commit rt26-official-build rt26-official-build-cache:5.7` (image ID `sha256:533b62095862779a3372e7394e2303029bcaeaf3e5d6b9b5b3c19b26bb2c0abf`) and retried in container `rt26-official-build-tools` after `apt-get update && apt-get install -y --no-install-recommends patch`. [Build-tools retry output](linux-build-tools.txt) records the installed package version and result. This installs an upstream-required build utility; it does not modify the reference code.
   Ubuntu installed `patch 2.7.6-7build2`. The task then logged patch exit 2: it targets `build/generated/source/proto/main/java/com/atakmap/Tak/GeoEvent.java`, while generation produced `build/generated/sources/proto/main/java/com/atakmap/Tak/GeoEvent.java`. Gradle continued past this error. Core Java compilation and `bootJar` completed, and the build reached `:takserver-core:test`; it did not complete the documented build before the deadline. At 23:13:01 UTC the agent issued `docker stop --time 10 rt26-official-build-tools`; it exited 143 at 23:13:02, not because Gradle reported a final failure. [First Linux exit state](linux-build-state.json) and [retry exit state](linux-build-tools-state.json) distinguish the failure and deliberate stop. The interrupted upstream test suite has no final pass/fail result.

A partial `takserver-core/build/libs/takserver-core-5.7-RELEASE-14.jar` exists outside this repository (208 MiB; SHA-256 `60cbf2d05f8d22bdd17932bc4c3378f038f76c1a4c43f785cbc4c2ec43ea2d24`). Its manifest identifies Spring Boot's JarLauncher and `tak.server.ServerConfiguration`. It was not launched. The core WAR and schema-manager artifact needed by the documented runtime procedure were not available at the stop. No database, test CA, configured peer, or scripted client was created. No federation test runtime ran; loopback-only runtime isolation was therefore planned but not exercised. The build container had default bridge networking solely for dependency acquisition and upstream build/test tasks, and no published ports.

The precise remaining prerequisite is a completed, validated build/deployment of this pinned reference, including resolution or upstream explanation of the generated-file patch error. This run does **not** prove that official TAK Server cannot build or federate: the final Linux build was deliberately interrupted at the time limit. It does show that this environment did not reach readiness in the allotted attempt. A longer Linux build investigation or an authorized packaged release is needed before the live cases below can be attempted. No test was counted as an authorization denial merely because the build failed.

## Runtime observations required after readiness

These are pending test definitions, **not performed observations**. Readiness requires database/schema setup, configuration/messaging/API services, successful authenticated local client admission, and retrieval of a synthetic event by a second local client on each node. Process liveness alone is insufficient.

| Case | Required observation |
| --- | --- |
| Identity/direction | Record certificate fingerprints, active peer identities, protocol/ports and A export/B import group configuration. |
| Authorized event | A sender emits UID `rt-26-synthetic-001`, callsign `RT26-TEST`, point (35, -110), fresh timestamp/expiry; B receiver retrieves the same event. Capture received payload, not just send completion. |
| Denial | Repeat with an untrusted synthetic peer CA and with a disallowed group; preserve rejection evidence and absence of B delivery alongside a working permitted control. |
| Cycle | Measure recipient counts during a finite 30-second observation window for reciprocal connection attempts and an A–B–C–A topology; record duplicate-connection rejection if the normal configuration refuses reciprocal links. |
| Reconnect | Send distinct pre-disconnect, disconnected and post-reconnect events; record retry interval, authenticated reconnection, delivery counts and any replay/duplicates. |

The pinned [submission path](https://github.com/TAK-Product-Center/Server/blob/5187abd46d827d37cfc5708805eced197a837e49/src/takserver-core/src/main/java/com/bbn/marti/service/SubmissionService.java#L2026) rejects an event bearing its own flow tag when filtering is enabled. [FlowTagFilter](https://github.com/TAK-Product-Center/Server/blob/5187abd46d827d37cfc5708805eced197a837e49/src/takserver-core/src/main/java/com/bbn/cot/filter/FlowTagFilter.java#L39) adds a server tag and warns that an empty server ID defeats filtering. These are source-level expectations, not observed cycle safety. [tryReconnect](https://github.com/TAK-Product-Center/Server/blob/5187abd46d827d37cfc5708805eced197a837e49/src/takserver-core/src/main/java/tak/server/federation/DistributedFederationManager.java#L2301) schedules retries using the configured interval and retry limits; its existence does not establish delivery or replay behavior.

## Reproduce acquisition and build

Use fresh paths/container names if these already exist. These commands reproduce build prerequisites, not a complete federation harness. The Linux command below combines the image acquisition and OS-tool installation used in the successive attempts; the recorded run reused its first container's downloaded Gradle cache as described above.

```sh
git clone --depth 1 --branch 5.7-RELEASE-14 https://github.com/TAK-Product-Center/Server.git /tmp/rt26-official-57
git -C /tmp/rt26-official-57 rev-parse HEAD
curl -fsSL https://api.github.com/repos/TAK-Product-Center/Server/releases/tags/5.7-RELEASE-14
# Native attempt, from the cloned src directory:
GRADLE_USER_HOME=/tmp/rt26-official-gradle ./gradlew --no-daemon clean bootWar bootJar shadowJar
# Linux retry, from any directory:
docker run --name rt26-official-build-tools --platform linux/amd64 \
  --mount type=bind,src=/tmp/rt26-official-57,dst=/workspace \
  --workdir /workspace/src -e GRADLE_USER_HOME=/gradle \
  eclipse-temurin:17-jdk-jammy@sha256:8fa8154a51eb54bcc7d2579576ed1003beeb81e1efd6b9b2e2bee92d3e42ece3 \
  bash -c 'apt-get update && apt-get install -y --no-install-recommends patch && ./gradlew --no-daemon clean bootWar bootJar shadowJar'
```

## Verification and cleanup

Saved JSON parsing, local Markdown link checks and staged `git diff --check` passed. The public reference checkout has no tracked source changes. Logs retain their messages, with CR line endings/trailing whitespace normalized, tabs expanded and NUL bytes rendered as `<NUL>` for text review. No private keys or account credentials were generated or saved. Both task-created containers were removed with `docker rm -v rt26-official-build rt26-official-build-tools`; public source, native Gradle cache, base image and intermediate build-cache image remain outside the repository. No Rust files changed, so Cargo tests were not applicable. RT-26 remains open: authenticated peer identity/direction, successful remote delivery, denied peer/group, cycles and reconnect behavior all remain unobserved.
