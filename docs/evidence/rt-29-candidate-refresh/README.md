# RT-29 refreshed local candidate

Passed 2026-12-09 America/Phoenix / 2026-12-10 UTC using the unchanged
[RT-18 rehearsal](../../local-release.md). Clean HEAD matched local main at
`2827f77fea762b6db52da8372b913f5bd925e6bc` before evidence edits. This is the
tested source snapshot; the subsequent evidence commit is not the build input.

The private bundle is `/private/tmp/rusty-tak-rt29-release-20261209-2827f77`;
the executable is its `rusty-tak` file. The prior bundle at
`/private/tmp/rusty-tak-rt18-release-20261209` remains intact; all 12 of its
checksums were reverified. Both locations are temporary local storage.

| Identity | Value |
| --- | --- |
| Version | Rusty TAK 0.1.0 |
| Platform | macOS 27.0.1 (26A434), arm64; aarch64-apple-darwin |
| Tools | Rust/Cargo 1.94.1; LLVM 21.1.8; Apple clang 21.0.0 (clang-2100.3.34.2); Python 3.14.7 |
| Executable SHA-256 | `7b1210835d3bdc58897b0e4ae0e558fa3a28f446b9bea36ca7f34ce2e10f1b34` |
| Source archive SHA-256 | `7da92819e1716fb063191e495fe0d3aba6fe4203dbb885ae8551f28dad80d658` |
| Cargo.lock SHA-256 | `b0791c8da4388ee81e63d5d8dca9c858ea1c902a0bef8f4ad08f71dfa493c7bf` |
| Dependency inventory SHA-256 | `296f7cf13f7609fc0a6b768bce757ee7f0b2dc128dd8340a00e9f5d418f8dc43` |

```sh
python3 tools/release_rehearsal.py /private/tmp/rusty-tak-rt29-release-20261209-2827f77
cd /private/tmp/rusty-tak-rt29-release-20261209-2827f77
shasum -a 256 -c SHA256SUMS
shasum -a 256 -c SUPPLEMENT-SHA256SUMS
./rusty-tak --version
```

The fresh external target directory used `CARGO_INCREMENTAL=0` and frozen,
offline Cargo commands. [manifest.json](manifest.json) retains all eight
commands, zero exit statuses and log hashes; [SHA256SUMS](SHA256SUMS) retains
the 12 original bundle hashes. [dependencies.json](dependencies.json) covers
the complete lockfile, including platform-specific packages.

| Check | Result |
| --- | --- |
| Release build | Passed; retained executable equals target/release/rusty-tak by SHA-256 |
| [Release suite](test.log) | 60 passed: 5 library and 55 integration; 0 failed; 1 optional signed-fixture test ignored |
| Formatting / release Clippy | Passed, including all targets and warnings denied |
| [Python recovery checks](state-backup.log) | Passed |
| [Candidate checksums](checksum-verification.txt) | All 12 passed |
| [Prior candidate checksums](prior-checksum-verification.txt) | All 12 passed |
| [Separate signed-fixture release test](signed-fixture.log) | 1 passed; 0 failed; 2 filtered out |

The optional test used the documented retained RT-28d signed fixtures against
this same exported source and nonincremental release target. Exact argv,
environment, status and log digest are in [supplement.json](supplement.json);
[SUPPLEMENT-SHA256SUMS](SUPPLEMENT-SHA256SUMS) covers these additional records
without altering the rehearsal's original manifest. Both APK pins were enforced,
with exact downloads before/after restart, index/prerequisite checks, range/HEAD,
access denial, revocation and removal. No plugin was installed or executed.

The refreshed suite covers the earlier relay, denial, shutdown and three-store
restore assertions plus integrated native package discovery, CSR whitespace
handling and plugin catalog tests. Federation v2 mapping/framing unit tests also
pass. These are executable or unit fixtures, not a rerun against official/OTS
servers or native clients; consult individual test names in the retained log.
Shutdown and recovery remain separate fixtures, as documented in RT-18.

Only evidence and the [provisional report](../../rt-29-provisional-report.md)
changed. No devices, external publication, push or deployment were used.
The environment is not hermetic; checksums are unsigned and do not establish
cross-host reproducibility. RT-29 final qualification and external publication
remain open; native mission reconnect, Windows and iOS evidence are still gaps.
The coordinator retains ownership of backlog integration.
