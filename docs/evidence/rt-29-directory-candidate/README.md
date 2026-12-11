# RT-29 December 10 local release candidate

The [local release rehearsal](../../local-release.md) passed from a clean
checkout of private main `2e193c2fbb54a6b965ee72ef8da36b1467853c82`.
The host used macOS 27.0.1 (26A434) on arm64 and Rust 1.94.1.
The retained bundle is `/private/tmp/rusty-tak-rt29-2e193c2.7AJ102/bundle`.
Its executable reports Rusty TAK 0.1.0 and has SHA-256
`e7c919b075f43a0d31024cc7a46c5983869e2429d47d1c4f521b53c6646489de`.

| Check | Result |
| --- | --- |
| Frozen, offline release build and test suite | Passed. 60 tests passed and one optional signed-fixture test was ignored in the standard suite. |
| Formatting, Clippy and Python state recovery | Passed. |
| [Release bundle checksums](SHA256SUMS) | All 12 passed. The retained executable also matched the tested release executable byte for byte. |
| [Separate signed-catalog fixture](signed-fixture.log) | Passed using the same frozen, offline release target and retained signed RT-28d fixtures. |
| [Live LDAPS enrollment](ldap-observations.json) | Passed against the retained release executable. The compiled server issued and renewed certificates, relayed CoT after restart, and denied invalid credentials, loss of group membership, untrusted LDAP TLS and directory outage. |

The [manifest](manifest.json) records the exact source and binary digests,
toolchain and executed commands. The [supplement checksums](SUPPLEMENT-SHA256SUMS)
cover the published test projections. To run the live directory fixture against
the candidate, expose the retained executable at the fixture's expected
`source/target/debug/rusty-tak` path in the exported source, then invoke
`python3 -B docs/evidence/rt-28b/scenario.py --enrollment` from that source.
The retained bundle already has that symlink. The LDAP container and its
temporary credentials were removed after the run.

The [provisional capability report](../../rt-29-provisional-report.md)
retains the scope of the earlier native Android runs. This rehearsal used
scripted clients and synthetic data. WinTAK, iTAK and the original Android
build's mission qualification remain open. The release bundle is private and
local.
