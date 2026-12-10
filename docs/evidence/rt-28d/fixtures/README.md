# RT-28d local plugin fixture preparation

Prepared 2026-12-09. This is local build and static inspection evidence only.
No device was contacted, no APK was installed or executed, and no QA cache,
server deployment or backlog was modified. RT-19 and native qualification remain
with the coordinator. These replace the earlier study's inert text artifacts only
as inputs for a future qualification; no OTS upload was performed here.

## Artifacts and scope

Both APKs contain a Java 8 no-op `gov.tak.api.plugin.IPlugin` implementation,
an `IServiceController` constructor, `assets/plugin.xml`, a synthetic blue PNG
icon, and the SDK's `com.atakmap.app.component` discovery declaration. They request
no permissions and implement no network, storage, map or UI actions. The discovery
activity names a host component following the SDK sample; it is not a standalone
launcher activity. There are no native libraries or bundled TAK classes.

| Variant | Package | `plugin-api` | APK SHA-256 |
| --- | --- | --- | --- |
| Compatible metadata | `org.rustytak.rt28d.compatible` | `com.atakmap.app@5.5.1.CIV` | `8bd43301e38ad9ce378a2ff824111166e06432d86f6243e496e49e791afcf714` |
| Incompatible metadata | `org.rustytak.rt28d.incompatible` | `com.atakmap.app@0.0.0.CIV` | `9735ffecc20514a77749ff6ffd13e9133986deff67b1926c36f9d3ce58ed50ec` |

Each is 12,815 bytes, versionName `1.0`, versionCode `1`, minSdk `21`, targetSdk
`35`, compiled with Android platform 36 revision 2. Separate package IDs allow
later side-by-side comparison without replacing an operational plugin. The
incompatible fixture changes the declared API, not the compiled interface; 0.0.0
is below the pinned registry's 4.10.0 backward-compatibility floor. Compatibility
labels describe metadata intent, not observed Package Management or load results.

Both use a newly generated local RSA-3072 test certificate, DN
`CN=Rusty TAK RT-28d Synthetic Fixture`, certificate SHA-256
`82ddabf3f00432fd4d0e41ab09f937b8d73ce8e984f0d512dbcef8c24af2ba3b`.
Public-key SHA-256 is
`4f8d7824532eced35e2cb9ac69bc238581fcb2c6de6b1e9d64c5d884cbeeb8cb`.
The private key and password are retained outside Git with mode 0600 in a 0700
directory. They are test-only credentials, not TAK authority credentials.

Local handoff paths (not committed artifacts):

- APKs and pinned UI ZIP: `/Users/brian/.local/share/rusty-tak/rt28d-fixtures-20261209-v4/`
- Key and password: `/Users/brian/.local/share/rusty-tak/rt28d-fixtures-20261209/signing/`
- Independent replay: `/Users/brian/.local/share/rusty-tak/rt28d-fixtures-20261209-replay/`
- Fresh SDK download/extraction: `/private/tmp/rt28d-fixtures-build/`; existing QA caches were not used or changed.

## Exact public inputs and toolchain

[Machine-readable pins](pins.json) record SHA-256 for `main.jar`, Android platform
jar, aapt/aapt2, D8, apksigner, zipalign, JDK binaries/modules and package metadata.
The only compile dependencies are the SDK `main.jar` and Android `android.jar`;
both are compile-only. There is no Gradle, AGP, Maven resolution or floating
dependency in this build. This intentionally avoids the bundled HelloWorld
sample's 5.6.0 API setting and floating TAK Gradle dependency.

- [Public ATAK SDK 5.5.1.8](https://github.com/TAK-Product-Center/atak-civ/releases/download/5.5.1.8/ATAK-CIV-5.5.1.8-SDK.zip):
  SHA-256 `c92139d4600f6684fcf9b640fc0fb67a6105940e9bdc2e578ae26f08f477bf56`, matching the GitHub release asset digest.
- SDK `main.jar`: `d3ee41ead8bdd98a24c2a3c20d6be4498854189f8650bef207170973c478a307`.
- Homebrew OpenJDK/Javac `25.0.2`; `javac --release 8`; Android build-tools
  `35.0.0`, D8 `8.6.2-dev` build `abaab469b5ebd4dd2bb91ba0ed6f45277faae4ca`;
  aapt `0.2-11948202`; Python `3.14.7`; macOS `27.0.1 (26A434)`, arm64.
- [Public OTS UI v1.7.0 ZIP](https://github.com/brian7704/OpenTAKServer-UI/releases/download/v1.7.0/OpenTAKServer-UI-v1.7.0.zip):
  SHA-256 `51fd6dfe971f88fedd68d0ba5e39374d316d5bf937cc8e6a44d7d1daf4a52037`, matching the GitHub release asset digest;
  matching release source `3cc52c248f07bb866ce2815f9d6fed1c71064de2`.
  The archive contains `opentakserver/assets/js/PluginUpdates-D3URAGTm.js`, whose
  digest is in `pins.json`. This is a downloaded distribution pin, not a rendered
  UI qualification or a claim that the release ZIP was independently reproduced.

## Reproduce without device access

Download the public SDK to a separate external location and verify its digest.
Supply the pinned Android packages and JDK above; compare their hashes with
`pins.json` before claiming identical toolchain reproduction. From the repo root:

```sh
python3 tools/reference/plugin-fixtures/build.py \
  --sdk-zip /private/tmp/rt28d-fixtures-build/sdk.zip \
  --android-sdk /Users/brian/Library/Android/sdk \
  --java-home /opt/homebrew/opt/openjdk/libexec/openjdk.jdk/Contents/Home \
  --output /private/tmp/rt28d-new-fixtures
```

The output directory must not exist and must be outside the checkout. Compilation
uses a fresh temporary directory and leaves the APKs, key and public inspection
logs in the output. The SDK archive and compile jar digests are enforced. Add
`--signing-dir /Users/brian/.local/share/rusty-tak/rt28d-fixtures-20261209/signing`
to reuse this run's key. A fresh key intentionally changes the signature and APK
hashes; the same retained key and pinned toolchain produced **byte-identical APKs
in two independent builds**. ZIP entry timestamps are normalized before alignment
and signing. No secret is needed to review the fixture sources or public logs.

The script checks `apksigner verify --verbose --print-certs`, `aapt dump badging`,
`aapt dump xmltree ... AndroidManifest.xml`, and `zipalign -c 4`. Both APKs passed
v1, v2 and v3 signature verification; v4 and SourceStamp are not used. The checked-in
`*-badging.txt`, `*-manifest.txt` and `*-signature.txt` are the raw public results.
JDK 25 emits a native-access warning from apksigner's Conscrypt dependency; signature
verification still succeeds. Initial packaging attempts failed on manifest resource
handling before producing signed APKs; the final script uses aapt2 and a string
resource for `android:description`.

## Signing boundary and remaining blockers

Local `aapt` inspection of the SDK's `atak.apk` confirms package
`com.atakmap.app.civ`, versionCode `1761249075`, versionName `5.5.1.8 (7f381e4d)`
and `plugin-api=com.atakmap.app@5.5.1.CIV`. Its SHA-256 is
`cbb51757d8adaa5c24186d17153472c7a6df40f3c923aa9b5d8f3c69f748d007`, exactly the
inherited parity baseline. Its signing certificate SHA-256 is
`ccb0994def1e512877a02bf84ef1099ebae3d156dd78e638b77f5c31c9ac7234`.
`dexdump classes2.dex` shows [the actual APK's BuildConfig](bundled-atak-buildconfig.txt)
has `BUILD_TYPE="sdk"` and `DEV_BANNER="DEVELOPER BUILD"`. Do not infer that from
`main.jar`: the jar's BuildConfig instead says `debug`.

The [pinned registry source](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atak/plugins/impl/AtakPluginRegistry.java)
returns true for signature verification on SDK builds. Together with the APK
inspection, this supports expecting the local test signature to be usable with
this specific SDK client. It is still a static inference, not a device test.
No private SDK or private UI distribution artifact is required for preparation.

For a non-SDK production client, these local keys do not establish acceptance:
the precise additional prerequisite is a signature recognized by that client's
ATAK/accepted-key or app-transparency policy, or an authorized signing service.
No authority key was sought, copied, or bypassed. No claim is made about release
client support. For the recorded SDK baseline, the remaining gate is coordinator
release after RT-19, followed by real OTS administrator upload (including digest
validation), native compatible/incompatible display and download checks, and
eventual Rusty TAK comparison. Nothing in this fixture preparation closes those
acceptance criteria.
