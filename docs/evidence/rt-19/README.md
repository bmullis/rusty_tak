# RT-19 — native ATAK content observations

See the [follow-up run](followup/README.md) for resolved package retrieval, native
OTS/Rust profile imports, enrollment CSR diagnosis and a displayed protobuf update.
The observations below describe the original snapshot.

Run on 2026-12-09 local time (UTC−07:00), crossing into 2026-12-10 UTC.
**Qualification remains open.** The Pixel was available; the package browser
found a Rust route incompatibility, enrollment stopped inside the client, and
the installed client had no Data Sync tool. Successful scripted prerequisites
do not close those native-client gaps.

## Pinned combination

- QA Pixel 9, ATAK-CIV `5.5.1.8 (7f381e4d)`, versionCode `1761249075`,
  rechecked with `adb shell dumpsys package com.atakmap.app.civ`.
  APK identity is the [RT-06a pinned installation](../rt-06a-idle-atak.md);
  this run did not reinstall it or independently rehash the installed APK.
- Rust source `f6d7d056b0ff897b91c424054cddc18a4c039046`, built with
  `cargo build --locked`. Executable SHA-256
  `583bcd2cfe46538dbb590b44f84076e7d7d962d90c2491801d676cc4392d9388`.
- Existing OTS 1.7.0 QA stack and credentials from
  [reference setup](../../reference-server.md), image
  `sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`.
  Temporary Nginx HTTPS sidecar used the RT-07 image
  `sha256:a8b39bd9cf0f83869a2162827a0caf6137ddf759d50a171451b335cecc87d236`,
  on that stack's private network, publishing only host `127.0.0.1:19443`.
  It verified optional client certificates and replaced `X-Ssl-Cert` with
  Nginx's verified peer certificate, using the RT-07 configuration.
- Rust listeners: CoT `127.0.0.1:19089`, HTTPS `127.0.0.1:19444`;
  managed device/channel stores, package/profile stores, missions enabled,
  and `--encoding tak-v1`. Existing distinct `rustytak-sender` and
  `rustytak-android` leaves were enabled with both directions on channel `rt19`.
  These permissions were in temporary Rust databases, not the QA OTS policy.

ATAK's own local service occupied device port 8443. Its **Secure Server API
port** preference was temporarily changed from 8443 to 19443. USB reverse
mapped device 19443 to each server's HTTPS listener in turn. The original
`localhost:18089:ssl` connection retained its identity; device 18089 was
temporarily mapped to Rust 19089 for the profile/encoding observation.

## Results by capability and evidence type

| Workflow | Visual evidence | Downloaded data / client observation | Server observation / result |
| --- | --- | --- | --- |
| Package discovery and retrieval on OTS | [Native package detail dialog](ots-package-details.png), showing name, size and digest | ATAK reported download complete in one attempt and extracted `synthetic.txt`; device file SHA-256 matched the fixture text below | Native `GET /Marti/sync/search` and `GET /Marti/sync/content` both returned 200 |
| Same package browser on Rust | No retained error screenshot | ATAK's native HTTP log reported 404 and `QueryMissionPackageOperation` failed; no native Rust download claimed | **First divergence:** `/Marti/sync/search?keywords=missionpackage` is 404; implemented discovery route is `/Marti/api/sync/search` |
| Assigned profile on Rust | No visual preference-change or map assertion | Native client reported 200, auto import/delete, `Imported: RT19 Synthetic ... 1 Files, 0 Map Items`, and successful callback | Same synthetic ZIP assigned to the enabled Android leaf through `profile assign`; its native reconnect requested the connection-profile route |
| Profile on OTS | None | This run inspected its ZIP through a scripted HTTPS client, not a qualified native import | 200 with preference and CA files; it also changes update-server/channel settings. No new native OTS profile parity claim; [RT-14 scripted comparison](../rt-14-device-profiles.md) remains separate |
| Enrollment on both targets | [Registration failed dialog](enrollment-failure.png) | Both attempts found zero trust anchors and failed locally with `Provided enrollment CA Certificate is invalid` | No enrollment HTTP exchange reached OTS in this attempt; no issued Rust leaf. **Setup blocker, not evidence of equivalent signing behavior** |
| Mission reconnect | Settings reported zero loaded plugins; no screenshot retained | No Data Sync tool was present in the inspected Tools inventory; no native subscription, disconnect delta or replay was exercised | [RT-13 polling evidence](../rt-13-mission-sync.md) is unchanged and does not qualify this client |
| Optional TAK v1 | None | Native Commo log accepted version 1 and switched protocol | Observed against Rust with `--encoding tak-v1`; no fresh synthetic marker update was captured in this task, so protobuf map delivery remains open |

### Package fixture and first divergence

[rt19.zip](rt19.zip) is a 628-byte synthetic TAK package. Its SHA-256 is
`39ba04080c40a583b3ac7a3a153d01e933ac2e8a191adad132589fa0b4a75224`.
The manifest names `RT19 Synthetic`, UID `rt19-synthetic-package`, and one
`synthetic.txt` entry. The text is exactly `RT-19 synthetic content\n`, whose
SHA-256 is `ff3882a378fc13a43f16cacb0a221ad7a1612228760842ac53f818a965eaac05`.
The ZIP contains no device identifiers, credentials or operational data.

Setup used the RT-11 single-part multipart form (`assetfile`, filename
`rt19.zip`, MIME `application/zip`) at `POST /Marti/sync/missionupload`;
Rust added `?channel=rt19`. Both returned 200. Both accepted
`PUT /Marti/api/sync/metadata/<fixture-sha256>/tool` with `missionpackage`.
This is **scripted fixture creation**, not native upload qualification.

On ATAK: Tools → Data Packages → download → existing QA server → `rt19.zip`
→ Download. OTS's UI showed `null` for the uploader, 628 B and the fixture
digest. At device-local 17:00:05, native logs reported all 628 bytes received,
extraction and successful completion in one attempt. `adb shell sha256sum`
on the extracted synthetic file verified the text digest above. The complete
downloaded ZIP was not independently recovered and rehashed from the device;
the dialog and native transfer log reported its digest.

After routing HTTPS to Rust, the same native browser request at 17:00:52 was:

```http
GET /Marti/sync/search?keywords=missionpackage HTTP/1.1
```

ATAK expected 200 and received `404 Not Found`. This is the smallest failure
fixture; no rewriting proxy or server patch was introduced to bypass it.
Native authorization denial cases and native Rust retrieval remain unverified.

### Profile and protocol observations

The Rust assignment used `profile assign --store <temporary-profiles>
--devices <temporary-devices> --id <Android-leaf-sha256> --name rt19
--file rt19.zip`. A text-only package avoided changing application preferences.
The native reconnect observation was at device-local 17:02:08–17:02:09:

```text
GET /Marti/api/device/profile/connection?syncSecago=<client-value>&clientUid=<redacted>
response: 200
Auto importing/deleting Package: <temporary incoming file>
Imported: RT19 Synthetic, <temporary incoming file>, 1 Files, 0 Map Items
DeviceProfileRequest finished successfully
onDeviceProfileRequestComplete: true
```

At 17:02:04 the native Commo log reported support for protocol 1, requested
transition to version 1, then `Protocol negotiation request accepted, swapping
proto version`. These are sanitized transcriptions of tool-observed client
logs; the rolling raw log had advanced before a dedicated capture was started.
They are not presented as independently retained raw log artifacts. Server
audit confirmed the Android leaf was authenticated and authorized. Profile
replacement/removal, renewal reassignment and denied-device delivery were not
exercised through ATAK.

### Enrollment and mission limits

A temporary `RT19_enrollment` connection used `127.0.0.1:19089:ssl`, enrollment
enabled and preconfigured trust, with a copied QA CA-only PKCS#12. The add
connection form rejected bare `localhost`, so the temporary reference HTTPS
certificate included both `localhost` and `127.0.0.1`, signed by the existing
QA CA. No original server certificate was overwritten. Device 8446 was mapped
to the respective HTTPS listener. OTS had a disposable `rt19_native` user;
Rust had a scoped grant for that name and the actual client UID (not retained
here). The secret was generated outside Git.

Both attempts stopped before enrollment networking: at 17:07:17 on the OTS
mapping and 17:08:15 on the Rust mapping, ATAK logged zero trust anchors,
`Enrollment failed to start`, and the invalid-enrollment-CA exception. Root
cause of the enrollment trust setup was not established. Issuance, renewal
and post-enrollment reconnection remain open. The Rust temporary HTTPS
certificate did not cover the IP alias, which would also need correction
before a successful network-level retry; this was not reached in the observed
failure. No authentication or certificate verification was disabled.

The installed client's Settings → Tool Preferences reported `0 plugins loaded`.
The inspected Tools inventory had Data Packages but no Data Sync entry.
Install/enable and pin the required mission-capable client component before
claiming mission subscribe/reconnect parity; this task did not install plugins
or substitute polling scripts for the missing native workflow.

## Restoration and validation

Restoration required more than removing USB mappings. After removal of the
temporary enrollment connection, ATAK reported that the original trust-store
password needed re-entry. The original private QA configuration package was
reimported; reimport alone did not repair the cached credential entry. The
debuggable pinned APK allowed a temporary loopback JDWP connection, through
which ATAK's existing `AtakAuthenticationDatabase.saveCredentials` API restored
the original CA/client PKCS#12 password for the default and `localhost` scopes.
The temporary debugger detached and its forwarding port was removed. This
was restoration, not an enrollment success or an alternate content test.
No private key or certificate was regenerated for the Android identity;
its PKCS#12 bytes still matched the pre-restoration saved package.

Final native logs validated the original `rustytak-android` certificate and
QA CA, and reported original `localhost:18089:ssl` **connected=true**. Original
Secure Server API port 8443, enrollment port 8446, enabled profile updates,
enabled file sharing and disabled VPN-only streaming were checked. AppOps
permission modes were identical before and after; runtime timestamps naturally
changed. Battery/background permission prompts were denied, with hint settings
unchanged. The Tools list was returned to its grid layout.

Final USB reverse inventory was exactly `8083 → 8083` and `18089 → 18089`;
there were no forward mappings. The original four OTS containers remained
running. Temporary Rust listeners and the Nginx sidecar were stopped. The
synthetic OTS package and temporary account were removed; copied trust/config
files and extracted synthetic content were removed from the device. Private
inspection logs, debugger material, credentials and databases were kept out of
Git and deleted after evidence extraction. Application logs/history naturally
record the test and reconnection; no claim of byte-identical app storage is made.

Checks: locked build succeeded; fixture archive integrity/digests, cropped
screenshots and Markdown links were checked; `git diff --check` passed. No Rust
code changed, so the Rust-change test/fmt/Clippy requirement does not apply.
Backlog completion belongs to the coordinator. Keep RT-19 open for enrollment,
native mission support, native OTS profile comparison and Rust package-route
compatibility, with a new pinned run after those gaps are resolved.
