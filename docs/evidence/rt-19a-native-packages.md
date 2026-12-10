# RT-19a — native package discovery server behavior

Implemented from main snapshot `b56ce2c` in the isolated RT-19a worktree.
The final implementation commit is reported to the coordinator. The first two
ticket criteria are exercised by compiled-server tests; the pinned ATAK app
criterion remains open for RT-19's coordinator. No Pixel commands, QA service
changes, reference-container changes, or QA credential use occurred.

## Contract and source distinction

The [RT-19 native capture](rt-19/README.md) pins ATAK-CIV 5.5.1.8
(`7f381e4d`) and records its request
`GET /Marti/sync/search?keywords=missionpackage`, OTS success, and Rust's 404.
It records native OTS retrieval at `/Marti/sync/content`. It does not retain
the complete native search JSON body. Therefore the response field contract
here comes from versioned upstream source, not an invented raw capture.

Inspected OTS 1.7.0 source at commit
[`9133c42f40a5519c77469fa03013b0fb1e54f9bf`](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/marti_api/data_package_marti_api.py):
`data_package_search` serves `/Marti/sync/search` with `resultCount` and
`results`; `get_data_package` separately serves `/Marti/api/sync/search`
with the version-3 envelope. The native fields are `UID`, `Name`, `Hash`,
`CreatorUid`, `SubmissionDateTime`, `EXPIRATION`, `Keywords`, `MIMEType`,
`Size`, `SubmissionUser`, `PrimaryKey`, and `Tool`. Size and primary key are
strings, expiration is `"-1"`, keywords are `["missionpackage"]`, and unset
tool becomes `"public"`. Neither native search response includes an explicit
URL field: its hash identifies the existing content endpoint,
`/Marti/sync/content?hash=<Hash>`, confirmed by upstream's
`download_data_package` and the [RT-11 HTTP capture](rt-11-reference-capture.txt).

Rust emits that native shape through the existing package store and SQL
authorization query. It retains certificate-derived submission identity,
local timestamps/row identifiers, hash ordering, the 100-row bound, and the
stronger existing channel/mission policy. No upload policy, database schema,
content endpoint, or API search envelope changes. Native keywords are accepted
without filtering, as in the pinned upstream route; `public` is metadata only.

## Compiled-server verification

`tests/packages_http.rs` runs both the original RT-11 fixture and the exact
[RT-19 fixture](rt-19/rt19.zip), 628 bytes with SHA-256
`39ba04080c40a583b3ac7a3a153d01e933ac2e8a191adad132589fa0b4a75224`.
Each run creates temporary CA/server/client certificates and device/package
databases, launches the compiled binary on ephemeral loopback CoT/HTTPS ports,
and verifies the CA and hostname with rustls. It uploads through the existing
channel-scoped multipart route, writes metadata, then restarts the binary.

Assertions cover native 200 and all native fields/types, a content request
constructed from returned `Hash`, byte digest equality, and original API
search/metadata/content/HEAD behavior. A separate authenticated beta identity
gets zero native results and 404 for guessed content/metadata. Anonymous search
and downloads get 401. The send-only owner cannot discover packages; a
receive-only client cannot upload. Removing receive membership immediately
empties native discovery and denies download. Wrong native method returns 405.
Existing oversize/interrupted-upload and enrollment-coexistence checks remain.
`tests/missions.rs` additionally verifies native discovery remains empty after
mission unsubscribe across a compiled-server restart.

Toolchain: rustc 1.94.1 (`e408947bf`), Cargo 1.94.1 (`29ea6fb6a`), Darwin arm64.
Final checks all passed:

```text
cargo test --locked --test packages_http     # 2 passed
cargo test --locked                          # 57 passed; 0 failed/ignored
cargo build --locked
cargo check --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
git diff --check
```

The tested debug executable SHA-256 is
`0b075b54c464a523ef711b110e45478bd2cd24a3c8056b24409519f01f8dfcb3`.

## Remaining qualification

RT-19's coordinator must run the pinned app against the QA connection, retain
cropped listing/download evidence, and restore original connection settings.
These synthetic HTTPS tests do not claim native app qualification. Both OTS
and Rust QA services were left untouched; test children are killed/waited and
temporary stores removed by their test guards.
