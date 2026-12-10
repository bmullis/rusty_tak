# RT-19: supported native mission client acquisition

Reviewed 2026-12-09 America/Phoenix (2026-12-10 UTC). **No runnable,
version-pinned mission path is established for the existing ATAK-CIV 5.5.1.8
SDK client.** The supported companion is TAK Product Center's **ATAK Plugin:
Data Sync**, package `com.atakmap.android.datasync.plugin`. A newer official
Play-distributed pair is a realistic separate QA candidate, not an observed
qualification. RT-19 acceptance remains open. The initial review was public-source and
local SDK inspection only: no Pixel access, permission changes, installation,
restricted downloads, or substitute client construction.

## Sources and exact builds

| Source | Observation and limit |
| --- | --- |
| [Official Data Sync Play listing](https://play.google.com/store/apps/details?id=com.atakmap.android.datasync.plugin&hl=en&gl=US) | Names TAK Product Center as publisher; requires the ATAK baseline and TAK Server 1.3.3+; explicitly describes mission subscription and missed-data synchronization after disconnect. This is the needed capability, distinct from Data Packages. Current embedded app metadata reports `3.7.4 (58746181) - [5.6.0]`, updated February 15, 2026. It does not identify the companion build for 5.5.1.8. |
| [Official ATAK Play listing](https://play.google.com/store/apps/details?id=com.atakmap.app.civ&hl=en&gl=US) | Current embedded app metadata reports `5.6.0.12 (9c9a5897)[playstore]`, updated January 31, 2026. The listing specifies GLES 3.0 graphics. Both pages expose Install; device/account eligibility and delivered APKs were not checked. |
| [GitHub release API](https://api.github.com/repos/TAK-Product-Center/atak-civ/releases/tags/5.5.1.8) / [release](https://github.com/TAK-Product-Center/atak-civ/releases/tag/5.5.1.8) | Release ID `257955704`, published `2025-10-28T20:02:35Z`, contains one uploaded asset: `ATAK-CIV-5.5.1.8-SDK.zip`, asset ID `309824258`, 468620462 bytes. No separately distributed Data Sync APK is listed. |
| [TAK.gov Data Sync](https://tak.gov/plugins/datasync) | Anonymous HTTP request returned 302 to the TAK.gov OpenID sign-in endpoint. No authenticated catalog was inspected. Historical build availability, account eligibility and download entitlement remain unknown; an account is not proof of access. |

[Retained Play metadata excerpts](play-metadata.json) pin the retrieval times,
response hashes and version fields from app metadata, not review text. These
are mutable distribution pages, not APK hashes or a guarantee of what Play
will deliver to a particular device. Search of public TAK.gov/release sources
did not establish an exact supported 5.5.1 companion build; this is a bounded
negative result, not a claim that none exists.

## Pinned SDK inspection

The already acquired [public SDK asset](https://github.com/TAK-Product-Center/atak-civ/releases/download/5.5.1.8/ATAK-CIV-5.5.1.8-SDK.zip)
was rehashed locally: SHA-256
`c92139d4600f6684fcf9b640fc0fb67a6105940e9bdc2e578ae26f08f477bf56`,
matching GitHub's asset digest. ZIP inventory contains only one APK,
`ATAK-CIV-5.5.1.8-SDK/atak.apk`. Its SHA-256 is
`cbb51757d8adaa5c24186d17153472c7a6df40f3c923aa9b5d8f3c69f748d007`.
Android build-tools 35.0.0 `aapt dump badging` reports
`5.5.1.8 (7f381e4d)`, versionCode `1761249075`, minimum SDK 21;
`aapt dump xmltree … AndroidManifest.xml` reports
`plugin-api=com.atakmap.app@5.5.1.CIV`. `main.jar` SHA-256 is
`d3ee41ead8bdd98a24c2a3c20d6be4498854189f8650bef207170973c478a307`;
its ZIP class-name inventory has no case-insensitive `datasync` match.
This corroborates the [prior native inventory](../followup/README.md), but
class-name absence alone cannot prove absence of all mission-related code.

The [pinned registry source](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atak/plugins/impl/AtakPluginRegistry.java#L834)
checks plugin API/flavor, permits some older APIs on newer ATAK releases, and
does not generally permit a newer API on an older host. Its SDK signature-check
exception is separate from API compatibility. Thus the 5.6.0 label is not
evidence that current Play Data Sync loads on 5.5.1.8. This is source-based
reasoning, not a runtime test of either plugin; do not patch metadata or bypass
checks to manufacture a qualifying client.

## Authorized next path and parity impact

For the existing claim, an authorized TAK.gov operator must establish whether
the catalog supplies a Data Sync build supported on `5.5.1.CIV`, including this
SDK host variant, or obtain that compatibility information from the publisher
(`support@tak.gov`, listed on Play). Record the actual plugin versionCode,
versionName, plugin API, signing identity and SHA-256 before any qualification.
The public evidence does not justify guessing a historical version number or
downloading from APK mirrors. No additional organization/account eligibility
rule was publicly established in this review.

Alternatively, use a separate authorized QA Android device with Google Play
access to install the official ATAK baseline and then official Data Sync from
the linked publisher listings. Normal Play installation uses a Google account
([Google's installation help](https://support.google.com/googleplay/answer/113410?hl=en));
confirm the offered builds and successful plugin loading before proceeding.
The currently advertised 5.6.0 pair makes this a plausible acquisition route,
but no installation, signer verification, device suitability or server
compatibility was demonstrated here. It is not a ready-to-run local fixture.

## Pixel sideload search on December 10, 2026

Read-only ADB inspection confirmed ATAK-CIV `5.5.1.8 (7f381e4d)` on the QA
Pixel and found no installed Data Sync package. TAK.gov still returned HTTP
302. The pinned registry sets a `5.3.0` minimum for Data Sync and allows
older compatible APIs, so the search also considered the publicly listed
5.3.0 and 5.4.0 builds. The mirror's historical pages for those versions
linked to the same 5.6.0 download. Local Android build tools identified the
downloaded base APK as `3.7.4 (58746181) - [5.6.0]`, versionCode `1769093904`,
with manifest `plugin-api=com.atakmap.app@5.6.0.CIV`. Base APK SHA-256 was
`4339a7a52e32b1b6632fb5b6c7cae944af61b6f735e7a97c895b1d8d0738ab9b`.
The candidate targets a newer API than the installed ATAK. A compatible APK
remains unavailable from the sources checked, so no APK was installed and the
native reconnect test remains pending.

That alternate run must pin both delivered artifacts and compare the same
synthetic subscribe/disconnect/missed-update/reconnect exchange against OTS
1.7.0 and Rusty TAK with explicit TLS identities and equivalent permissions.
Record native displayed/retrieved data and first divergence. Success would
qualify that **5.6.0.12 + Data Sync 3.7.4** combination only; it cannot close the
existing 5.5.1.8 acceptance by substitution or retroactively extend the earlier
package, profile and enrollment observations. Rebaseline the ticket explicitly
or retain separate per-build evidence. Server support is still a test question:
the publisher's TAK Server prerequisite is not an OTS/Rust parity guarantee.

## Emulator sideload on December 10, 2026

Installed the following APKs through ADB on the Android 15 arm64
`rusty_tak_mission_qa` emulator (`emulator-5560`) without signing into
Google Play. Both base APK manifests declare `com.atakmap.app@5.6.0.CIV`.

| Artifact | Version code | SHA-256 |
| --- | --- | --- |
| ATAK-CIV 5.6.0.12 (9c9a5897), Play build | 1769863102 | `4d5e6a8010d24e4c42c4ef6bb3028479bd7e0c0d107c768be0c85798228f2114` |
| Data Sync 3.7.4 (58746181), base | 1769093904 | `4339a7a52e32b1b6632fb5b6c7cae944af61b6f735e7a97c895b1d8d0738ab9b` |
| Data Sync xxhdpi split | 1769093904 | `ef68c16fda796f49c1af0e5c2fe5c859097169eab67e44351f6aa119b4f4eef8` |

ATAK was retrieved from Aptoide and Data Sync from APK.Watch. Android
build-tools verified the APK signatures. The ATAK signer SHA-256
`94cf4bac08acfd8a90ddfce88f5772215ae0639833d5dd8bfe3fd6819c8961da`
matched the [independent TAKwerx ATAK-CIV certificate pin](https://github.com/takwerx/takwerx-market/blob/main/app/src/main/java/com/atakmap/android/takwerxmarket/Signers.java).
Both Data Sync splits shared signer SHA-256
`4da2c4f079d9e66d6ca3c0b80213113601fc10eb997b850118733cc27c6756ad`.
The base's code transparency JWT verified against a certificate in the
pinned ATAK registry and its recorded DEX digest matched the APK payload.

ADB reported successful installation and confirmed both versions. ATAK
launched to its EULA prompt. First-run setup, plugin loading and the native
mission reconnect comparison remain pending.
