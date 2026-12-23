# Local release rehearsal

This produces a private local candidate, not a published release. Use the
installed Rust **1.94.1** toolchain and its rustfmt/Clippy components, Node 24+
(with `pnpm --dir tools/ts install --frozen-lockfile --ignore-scripts`), a
native C compiler/linker and cached Cargo dependencies. `rust-toolchain.toml`
pins Rust; `Cargo.lock` pins crate versions and registry checksums. No
dependency or tool installation is attempted by the rehearsal. Rustup must
already have the pinned components installed.

From a clean, committed checkout:

```sh
node tools/ts/release_rehearsal.ts /private/tmp/rusty-tak-release-UNIQUE
cd /private/tmp/rusty-tak-release-UNIQUE
shasum -a 256 -c SHA256SUMS
./rusty-tak --version
```

Choose a new directory outside Git on trusted local storage. The script creates
it with private permissions, exports exactly Git HEAD, builds in an empty
external target directory with incremental compilation disabled, and runs the
optimized integration suite, formatting, Clippy and native Rust state-backup
recovery checks (`cargo test --release --locked --offline --test state_backup`).
Cargo runs frozen and offline. A missing cache entry is a failure, never
permission to fetch dependencies. Fixture PKI is generated inside private
temporary directories and removed by the test fixtures.

`source.tar`, `rusty-tak`, `dependencies.json`, command logs, `manifest.json`
and `SHA256SUMS` identify the candidate and observations. The inventory includes
every locked package, including platform-specific dependencies; it is not a
claim that every package is linked into this host's binary. A failure leaves
logs and a partial manifest, without `result: passed` or a final checksum list.
Retain the original artifacts with their manifest; the evidence copy in Git
contains only metadata, inventory and logs. Digests detect changes; they are not
signatures, provenance attestation or a promise of bit-reproducible builds.

## Operate the candidate

The artifact targets the build host's platform. Copy it only to a compatible
host, verify its SHA-256 against the retained manifest, and provision server
certificate/key and client trust separately. Keep keys and stores in a private
operator directory outside Git. The server certificate must match the hostname
clients verify. The generated test PKI is disposable and is not operational PKI.

Use the artifact, rather than Cargo, for each operator command in the
[device guide](device-access.md) and [channel guide](channels.md). Initialize a
device store, create each approved certificate identity and assign directional
channel memberships before launching:

```sh
/path/to/rusty-tak --bind 127.0.0.1:8089 \
  --cert /private/operator/server.pem --key /private/operator/server.key \
  --client-ca /private/operator/ca.pem \
  --device-store /private/operator/devices
```

Retain `--device-store`: omitting it enables bootstrap CA-only admission.
Use the [enrollment](enrollment.md), [package](data-packages.md),
[mission](missions.md) and profile instructions for optional HTTPS services;
record all launch arguments and all three store paths in the protected operator
inventory. Only loopback listeners are rehearsed here.

Collect stderr continuously: `audit_v1` carries audit events and `monitor_v1`
carries readiness/resource counts. Wait for `ready=true` before admitting
clients. Send SIGTERM or Ctrl-C, wait for successful exit and final
`ready=false`, zero connections/sessions/pending; do not assume a forced kill
drained work. Stop all writers before following the whole-dataset
[backup/restore procedure](state-recovery.md). Restore to a new directory,
retain the prior dataset, provision the same keys separately, and validate
authorized content and disabled-device denial before activation.

The release integration suite starts the compiled release artifact with freshly
generated CA/server/client credentials. It exercises authenticated exact-byte
CoT relay, bad-client denial and subsequent healthy admission, durable device
revocation, signal shutdown, and populated three-store restore through real
CoT/HTTPS connections. It also tests interrupted restore and previous-dataset
rollback. This is scripted local evidence; native client qualification,
production PKI escrow, live directory recovery, load certification and external
deployment remain separate work.

See [RT-18 evidence](evidence/rt-18/README.md) for the recorded snapshot,
checksummed inventory, observations and remaining gaps.
