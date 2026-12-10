# RT-28d native Package Management qualification

Observed 2026-12-09 17:41–17:55 MST (2026-12-10 UTC). This run adds native
list, compatibility, download and denial observations to the
[compiled-server checks](../compiled-server.md). It does not qualify plugin
installation or execution, production-client signing policy, or the OTS web UI.
The coordinator owns ticket/backlog acceptance; no checkbox is changed here.

## Pins and isolation

- Rust snapshot: `d6e1ad182f3da26b4aa433629aca71fddfaf3bbe`, built with
  `cargo build --locked`; executable SHA-256
  `5dfde0ba475c539f9fa876b930b2542a03b66dba01accb9f4f41c9f87a07bf87`.
- QA Pixel 9: installed ATAK-CIV `5.5.1.8 (7f381e4d)`, versionCode
  `1761249075`; device-side `sha256sum` of the installed base APK reconfirmed
  `cbb51757d8adaa5c24186d17153472c7a6df40f3c923aa9b5d8f3c69f748d007`.
- OTS 1.7.0 image
  `ghcr.io/brian7704/opentakserver@sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`;
  Nginx and RabbitMQ use the immutable images in the [reference study](../README.md).
- Both retained [signed fixtures and UI distribution pins](../fixtures/pins.json)
  were reused. Host SHA-256 reconfirmed compatible
  `8bd43301e38ad9ce378a2ff824111166e06432d86f6243e496e49e791afcf714`
  and incompatible
  `9735ffecc20514a77749ff6ffd13e9133986deff67b1926c36f9d3ce58ed50ec`.
  Each is 12,815 bytes. No APK or private key is committed.

Private scratch directory: `/private/tmp/rt28d-native-qualification`.
Rust CoT and HTTPS listeners were `127.0.0.1:56457` and `127.0.0.1:56456`;
isolated OTS HTTPS was `127.0.0.1:57401`. OTS Compose project `rt28d-native`
had fresh database/security secrets and its own web, RabbitMQ and Nginx
containers/network; backend ports were not published. Server-plugin execution
was disabled. The original four QA containers were not changed.

The temporary app preference was
`atakUpdateServerUrl=https://localhost:58443/api/packages`.
Device reverse port 58443 selected Rust or OTS in turn. Debugger forwarding
used host loopback port 58444. Original reverse mappings 8083→8083 and
18089→18089 were retained. An attempted device port 8443 mapping failed with
address-in-use and was not replaced; the unused 58443 port avoided it.

Copies of the existing QA CA/server credentials stayed in private scratch.
The installed app retained its existing localhost trust and Android client
identity; no certificate was imported, system trust changed, or permission
granted. Rust registered that synthetic Android leaf in a fresh device store
and gave it **receive-only** membership in channel `rt28d`. There was no sender,
CoT notification or peer-to-peer transfer in this workflow. Both artifacts were
published to `rt28d`, with repository `5.5.1` for both, so the selected native
repository contained both compatibility cases. Their actual prerequisites
remained 5.5.1.CIV and 0.0.0.CIV respectively.

OTS used the same CA-authenticated reader, with no corresponding Android user
provisioned in its fresh database. Fixture upload called the unchanged normal
multipart `/api/packages` handler through Flask's test client using an existing
administrator's authentication token. Both returned 200/success. This is an
instrumented administrator upload, not a browser/admin-login test; no package
rows were directly seeded or repaired. Both upload `atak_version` fields were
5.5.1, matching the Rust repository selection. The [earlier HTTPS upload
study](../upload.md) independently covers the network administration boundary.

## Native observations

Ordinary Tools → Plugins → Sync Now → OK retrieved each repository. Product
counts included seven bundled products plus the two synthetic rows. Screenshots
are cropped to synthetic rows/dialogs; unrelated map/device content is excluded.
Retained cached indexes normalize CRLF to LF without changing field content.

| Check | Expected | Observed |
| --- | --- | --- |
| Rust list | Both rows, with different compatibility | [Available / Incompatible](rust-list.png); native cached [product.inf](rust-product.inf) preserves both correct digests and prerequisites |
| Rust compatible details | Version, size and required API displayed | [Details](rust-compatible.png): package ID, 1.0 (1), 12.5 KB, Android 5.0, `com.atakmap.app@5.5.1.CIV`, and “The signature for the plugin is VALID” |
| Rust incompatible selection | Refuse installation action | [Dialog](rust-incompatible.png): “requires TAK v0.0.0.CIV”; Cancel and More Details only, no Install button |
| OTS list | Prior upload defects may erase compatibility | [Both Available](ots-list.png), including incompatible fixture; [native cached index](ots-product.inf) has empty prerequisites and SHA-256 of empty bytes for both rows |
| Rust authorized native download | Exact original compatible APK | 12,815 bytes; downloaded host copy equals the pinned fixture byte-for-byte and by SHA-256 |
| OTS authorized native download | Exact original compatible APK despite catalog defect | Same exact bytes and SHA-256; both normal pinned-hash and catalog-hash requests completed |
| Rust revoked receive access | Download denied immediately | Set Android membership to send-only, then requested a new destination filename: native 404 / “Download Failed - Connection Data Error: Not Found (404)”; no destination APK |
| OTS missing accepted client identity | Download denied and authentication UI | Isolated Nginx advertised a fresh unrelated client CA while retaining the QA-signed server certificate; native request returned 401 and displayed [Login to Update Server](ots-denial.png); no destination APK. Cancelled without entering credentials |

The signature label is a **UI observation on an SDK client**, before installing
the artifact. It is not proof of cryptographic verification of downloaded APKs
or acceptance by production ATAK. No artifact digest was displayed in the
inspected Package Management detail fields; digests were read from the cached
index and independently measured on downloaded bytes.

The OTS denial changes only the isolated proxy's `ssl_client_certificate`, with
`ssl_verify_client optional`. It changes the acceptable client-CA list, not the
server certificate or Android trust. The resulting 401 is observed in both
native and proxy logs. No packet capture establishes the precise certificate
selection mechanism; omission of the QA leaf in response to the unrelated CA
list is an inference. This is a missing-identity case, not disabled-account
enforcement. OTS's successful read without a provisioned Android account is
consistent with its certificate-only authorization boundary.

## Download-only instrumentation and digest limitation

The ordinary compatible dialog offered **Install**, not a download-only button.
That action was not pressed. The debuggable installed client was attached via
loopback JDWP/JDB and its own `ApkDownloader.downloadAPK(ApkFileRequest)` was
called with `bInstall=false`, `bSilent=true`, a unique destination filename and
empty Basic credentials. This uses the real app's native HTTP/certificate stack
and file downloader; it is not a host-side HTTP substitute or a qualification of
the UI Install workflow. SDK `javap -c` confirmed constructor argument six is
`bInstall` and argument seven is `bSilent`.

Retained successful/denied invocation transcripts:
[OTS pinned hash](ots-invocation.txt), [Rust permission denial](denied-invocation.txt),
[OTS catalog hash](ots-catalog-invocation.txt), [OTS authentication denial](ots-denied-invocation.txt).
The first Rust successful call used the same request form and pinned hash,
with destination `rt28d-native.apk`. [Native client log excerpts](native-client.log)
and [OTS request log](ots-http.log) retain the exchanges. The native downloader
logs a HEAD intention, but OTS actually records two GETs per successful artifact
download; do not treat the client log wording as wire-method proof.

For the OTS catalog-hash run, the supplied hash was
`e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855`,
and the destination did not previously exist. The request still completed with
the real fixture hash `8bd43301…afcf714`. Thus **fresh-download digest mismatch
rejection is not demonstrated and this exercised native path accepted it**.
Existing-file hash/retry behavior and the UI installation workflow were not
tested. Correct Rust catalog metadata and measured byte equality do not imply
a stronger client integrity guarantee.

## Restoration, failures and validation

Before temporary settings, ATAK was stopped and internal shared_prefs,
databases/files and external `atak` storage were archived privately. After the
run, those directories were restored while stopped. [Restoration verification](restoration.txt)
compares exact regular-file path/SHA-256 inventories: 35 internal and 70 external
files matched. Both fixture packages were absent from Android's package list.
Temporary device files and mappings were removed, and original reverse mappings
and the four QA containers remained. ATAK was restarted with original data.
The temporary Compose stack/network and Rust process were stopped; private
backups, copied CA keys, APK downloads and full-screen captures were deleted.

Startup battery-optimization prompts were declined, preserving the denied
background mode. No Android permission or system trust was changed. File hash
equivalence is measured before restart; normal runtime logs/timestamps change
after launch.

Early harness attempts are not server regressions: an initial Rust launch lacked
the required enrollment schema; a short-lived launcher exited before native sync,
causing “Socket is closed”; the first instrumented download reversed filename
and directory arguments and failed ENOENT. Corrected calls passed. A manually
held debugger breakpoint caused Android's “not responding” dialog; restarting
the app and using short automated breakpoints completed subsequent checks.
These limitations prevent describing the entire run as an uninterrupted UI flow.

Validation: locked build, installed/fixture/download hashes, exact downloaded
byte comparison, native index inspection, cropped image inspection, restoration
hash inventory, no installed fixture packages, local links and `git diff --check`.
No Rust code changed; the prior locked Cargo suite, formatting and Clippy results
remain in [compiled-server evidence](../compiled-server.md).

Client plugin distribution serves inert Android APK data. Executing server
plugins is a separate capability and was not enabled or exercised. Installation,
execution, production-client signing and rendered OTS UI qualification remain
outside this run. The reference metadata defects and native fresh-download hash
limitation must remain visible in any acceptance/parity claim.
