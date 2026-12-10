# RT-18 local release rehearsal

Passed on 2026-12-09 America/Phoenix (2026-12-10 UTC). This is a local
Apple silicon candidate, version `Rusty TAK 0.1.0`; nothing was published and
no existing operator credentials, data or repository visibility were changed.
The coordinator owns ticket/backlog closure and integration.

## Identity and environment

The clean source export is commit
`de75bd81c0cc990837e4c8d8d64c24b2afe310f8`, based on main snapshot
`cf7e8b9655b13bfcb45193bc69555cc9b3af1926`. This evidence is committed afterward;
the tested source revision is explicitly the earlier commit, not the evidence
commit. No server source or lockfile changes were made for this rehearsal.

| Item | SHA-256 |
| --- | --- |
| Exact Git archive (`source.tar`) | `2a0668469810497452cf0411b554a545af789b43b85ad10f9b0fccaeebaf64f4` |
| Release executable (`rusty-tak`) | `28ed2cf28f03ca13396fdf5207b257ed214ed86e1d3a13b609a1834f14e5953c` |
| `Cargo.lock` | `95d9f96b6952d37087b7ac08b94a8fd1837da3ceafe0a6dca2d6c1d4946c4d28` |
| Locked dependency inventory | `110f042bf67dc8322c5918948ca2cfd1e15198b05f32d7bd70411006216e571d` |

Rust/Cargo 1.94.1 is pinned in `rust-toolchain.toml`; rustc commit
`e408947bfd200af42db322daf0fadfe7e26d3bd1`, LLVM 21.1.8. Host: macOS 27.0.1
(26A434), arm64; Apple clang 21.0.0 (`clang-2100.3.34.2`); Python 3.14.7.
Python, native compiler, SDK and OS are recorded host prerequisites, not
vendored or hermetically pinned inputs. Bit-for-bit rebuild reproducibility
across machines is not established.

The private retained bundle is
`/private/tmp/rusty-tak-rt18-release-20261209`. It contains the source archive,
optimized executable, fresh target directory, manifest, inventory and logs.
Generated test PKI and SQLite stores lived under its private `tmp` directory
and were removed by fixture cleanup. The bundle is local temporary storage;
copy it to protected retained storage if longer retention is needed.

[manifest.json](manifest.json) records exact commands, exit statuses and log
digests. [dependencies.json](dependencies.json) inventories the complete lockfile,
including target-specific packages and registry checksums. [SHA256SUMS](SHA256SUMS)
checksums the bundle, including the manifest. Run checksum verification in the
bundle directory: the binary and source archive intentionally are not in Git.

## Commands and observations

```sh
python3 tools/release_rehearsal.py /private/tmp/rusty-tak-rt18-release-20261209
cd /private/tmp/rusty-tak-rt18-release-20261209
shasum -a 256 -c SHA256SUMS
```

The script refused a dirty checkout, exported Git HEAD and used a new target
directory, `CARGO_INCREMENTAL=0`, and cached dependencies only. All eight
recorded commands exited zero:

| Check | Result |
| --- | --- |
| `rustc -Vv`, `cargo -V` | Pinned 1.94.1 tools verified in retained logs |
| `cargo build --release --frozen --offline` | Optimized native executable built successfully |
| `cargo test --release --frozen --offline` | 51 integration tests and 3 library tests passed; none failed or ignored |
| `cargo fmt --check` | Passed |
| `cargo clippy --release --frozen --offline --all-targets -- -D warnings` | Passed |
| `python3 tools/test_state_backup.py` | Recovery, corruption rejection and interrupted restore checks passed |
| `target/release/rusty-tak --version` | `Rusty TAK 0.1.0` |
| `shasum -a 256 -c SHA256SUMS` | All 12 bundle files verified |

The release integration tests use `CARGO_BIN_EXE_rusty-tak`, pointing to the
optimized executable copied into the bundle. They generate fresh rcgen CA,
server and client certificates; rustls verifies server trust and `localhost`.
Listeners use loopback; the ordered relay fixture uses port 22089, with other
fixtures using ephemeral ports. A second concurrent suite using port 22089
would conflict; run this rehearsal in isolation.

| Acceptance path | Expected and observed through the release artifact |
| --- | --- |
| Authenticated delivery | `executable_relays_original_frames_in_order_and_reconnects_without_replay` received original bytes in order, without sender echo or replay after reconnect |
| TLS denial | `executable_keeps_accepting_after_a_rejected_client` rejected missing client credentials and then accepted two valid client identities |
| Managed authorization | `operator_commands_persist_distinct_devices_and_revoke_live_access` relayed authorized data, closed a revoked partial-frame session, rejected unknown/disabled identities and preserved denial across restart |
| Graceful shutdown | `executable_emits_private_monitoring_and_gracefully_stops` observed readiness and periodic counts, sent SIGTERM, required successful exit and final not-ready/zero-active counts |
| Durable restore | `missions_over_verified_https_persist_and_enforce_current_policy` backed up all three populated stores, restored into a new directory, compared every SQLite logical dump, booted the release artifact and verified mission/history, package bytes/hash, assigned profile bytes and disabled-device HTTP 403 |
| Interrupted restore and rollback | The same integration test killed restore after its first copied store, required no completion marker, checked original files unchanged, and successfully booted the previous dataset before testing successful restore |

These are observed executable fixture assertions in [test.log](test.log), not
an inference from earlier ticket results. The recovery fixture stops its server
by kill-and-wait before backup; graceful SIGTERM is exercised separately by the
shutdown fixture. No single uninterrupted scenario claims graceful shutdown,
backup and restore together. Test logs include only generated synthetic identity
hashes, not personal device identities or private keys.

## Operating instructions and gaps

Follow [local release instructions](../../local-release.md) for verification,
managed launch, monitoring, shutdown and recovery. Follow
[state recovery](../../state-recovery.md) for writer quiescence, separate key
handling, prior-dataset retention and policy reconciliation.

This closes the local scripted rehearsal evidence only. No new native
ATAK/WinTAK/iTAK qualification, non-macOS binary, live LDAP restore, production
key escrow, online multi-store backup, hardware power-loss durability, load
qualification or external deployment is claimed. Rust is pinned and dependencies
are locked, but the host build environment is not hermetic. The checksum manifest
is unsigned. License selection and external publication remain separate work.
