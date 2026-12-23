# RT-28d: ATAK distribution reference/API study

Study date: 2026-12-09. This completes only the pre-RT-19 reference/API study.
All RT-28d acceptance checkboxes remain open. No Rust server code, QA phone,
ADB mapping, existing reference stack, or server plugin was changed. The
coordinator owns the backlog and integration.

Later [native Package Management qualification](native/README.md) records the
pinned Pixel's list, compatibility, download and authorization results, including
reference metadata defects and a native fresh-download digest limitation.

Follow-up: [actual signed APK administrator upload](upload.md) replaces the
upload-path uncertainty with observed digest/prerequisite defects and exact
download verification. The original inert-fixture study below remains historical;
neither study establishes native acceptance.

## Reproduction and pins

Run from the checkout root with Python 3 and Docker Compose:

```sh
python3 tools/reference/plugin_distribution_reference.py
```

The [probe](../../../tools/ts/reference/plugin_distribution_reference.ts) (ported from `tools/reference/plugin_distribution_reference.py` in RT-52) uses the
existing disposable RT-04/RT-07 fixture, with a private `rustytak-rt28d-*`
temporary directory, random Compose project, and two available loopback ports.
The successful run used project `rustytak-rt28d-16e05c57`, CoT
`127.0.0.1:64217`, and HTTPS `127.0.0.1:64218`. The OTS HTTP backend and RabbitMQ
had no published host ports. Ports are selected afresh on replay; there is a
small bind-to-Compose allocation race, which fails startup rather than reusing
an existing service. Parent checkout: `26025e6f65064f88c787e11d6d2fbcdaf5e2589e`
plus this study's probe. The synthetic HTTP client is Python 3.14.7's standard library,
not ATAK.

| Component | Pin / scope |
| --- | --- |
| OTS | 1.7.0; source `9133c42f40a5519c77469fa03013b0fb1e54f9bf`; image `ghcr.io/brian7704/opentakserver@sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341` |
| RabbitMQ | `rabbitmq@sha256:d74949457982b2e9d353f8c983f6b490b3b19b83c75209761c338df4c886fc52` |
| HTTPS terminator | `nginx@sha256:a8b39bd9cf0f83869a2162827a0caf6137ddf759d50a171451b335cecc87d236` |
| UI source candidate | OpenTAKServer-UI v1.7.0, `3cc52c248f07bb866ce2815f9d6fed1c71064de2`; inspected only, no UI build installed or qualified |
| ATAK source | `7d583c8834f7f432da8dfc4a1e7c61d7df65e846`, the existing 5.5.1.8 baseline tag |
| Future native recipient | Existing [parity baseline](../../parity.md): ATAK 5.5.1.8 (7f381e4d), versionCode 1761249075, APK SHA-256 `cbb51757d8adaa5c24186d17153472c7a6df40f3c923aa9b5d8f3c69f748d007`; inherited evidence, not rechecked on the phone in this study |

[Source ledger](source-ledger.json) records immutable file URLs and SHA-256
digests. The three OTS runtime source hashes printed in the capture match the
pinned package routes, package model and certificate verifier exactly. Live
documentation is explicitly separate from immutable source evidence.

## Identity, fixture and transport

Fresh CA/server certificates and separate `rustytak-sender` and
`rustytak-recipient` certificates were generated. Both accounts initially have
the `user` role and enabled IN/OUT memberships in `__ANON__`. Neither is a package
administrator. Sender and recipient are simply two independent HTTP readers in
this study; there is no CoT package notification or sender-to-recipient delivery
claim. The harness also creates its normal synthetic login account and changes
the disposable administrator password; credentials never enter the capture.

HTTPS verifies the CA and `localhost` hostname. Nginx accepts an optional client
certificate, verifies any presented certificate, and overwrites `X-Ssl-Cert`
with its verified certificate. The backend is not exposed. Missing certificates
reach the app and receive HTTP 401 on the tested package routes. The independent
CoT fixture check requires mutual TLS and rejects a missing certificate during
handshake. These are different authentication outcomes on different listeners.

Fixture administration inserts two synthetic `Packages` rows directly in the
disposable database and calls the **unchanged upstream** `create_product_infz`.
It writes inert text files with `.apk` names solely to exercise ordinary download
routes. This bypasses upload parsing and signature extraction and does **not**
establish that OTS accepts these bytes through its APK upload API. No APK is
installed, loaded or executed. Enrollment/connection installation flags are
false; `OTS_ENABLE_PLUGINS` is false throughout.

The rows are named `compatible-label` and `incompatible-label`, with repository
versions `5.5.1` / `0.0.0` and TAK prerequisites
`com.atakmap.app@5.5.1.CIV` / `com.atakmap.app@0.0.0.CIV`. These are illustrative
metadata, not validated native compatibility. The 49-byte compatible-label body
is `RT-28d inert bytes: compatible-label; NOT AN APK` followed by a newline;
SHA-256 is `0c14e07bf2e27d5703f103577b77c8e223398466a47f375a13eb8d84b5041549`.
The other body and digest are included in the generated all-version index.

## Observed HTTP results

[Sanitized capture](http-capture.txt) records method, path, identity, expected and
actual status, selected headers, extracted index text, and artifact body/digest.
The expectations came from source inspection, including the permissive cases;
passing them is not an endorsement of that policy. All cases were repeated after
tearing down and restarting the project/network with the persisted fixture data.
All 56 recorded HTTP status checks passed (28 per round); exact full-artifact
bytes were also asserted. Python syntax parsing and `git diff --check` passed.

Paths below are relative to `/api/packages`.

| Request / identity | Expected and observed |
| --- | --- |
| GET `/repositories.inf`, either certificate | 200, lines `5.5.1` and `0.0.0` |
| GET `/product.infz`, either certificate | 200, ZIP with `product.inf` containing both rows |
| GET `/5.5.1/product.infz` or `/0.0.0/product.infz`, either certificate | 200, ZIP containing only the corresponding row |
| GET `/rt28d-compatible-label.apk`, either certificate | 200, exact 49 bytes and matching fixture SHA-256 |
| Same GETs without certificate | 401, empty body |
| HEAD all-version/versioned index, recipient | 200, JSON content type and length 17; no body, **not the ZIP's GET metadata** |
| HEAD artifact, recipient | 200, APK content type and length 49; no body |
| Same HEADs without certificate | 401 |
| GET missing version index or missing artifact, recipient | 404 |
| GET `/0.0.0/rt28d-compatible-label.apk`, recipient | 200 with the same bytes: version prefix does not restrict artifact lookup |
| GET artifact with `Range: bytes=0-6`, recipient | 206, `Content-Range: bytes 0-6/49`, body `RT-28d ` |
| GET artifact with valid account Basic credentials but no certificate | 401: this route does not use Basic login |
| GET 5.5.1 index and artifact after recipient account disabled and all channel memberships removed | **200**: trusted certificate still grants access |

The capture's `sha256`/`size` fields describe response body bytes, so the HEAD
artifact row has the empty-body digest and size zero; its `Content-Length` is 49.
Neither ZIP container timestamps nor certificates are expected to be identical
between fresh runs. Extracted CSV and inert artifact content are the fixtures.

Account/membership state was restored before each restart. The final successful
capture confirms teardown and deletion of disposable credentials/logs. The
[first](first-attempt.txt) and [second](second-attempt.txt) attempts stopped before
HTTP capture because the initial harness imported OTS models before `create_app`,
causing `AttributeError: 'NoneType' object has no attribute 'relationship'` in
Flask-Security initialization. Both projects were torn down. Moving model imports
after app initialization fixed the harness; no upstream code was patched.

## Source documentation and API interpretation (not client observations)

The [official update-server guide](https://docs.opentakserver.io/update_server.html)
describes administrator APK upload, metadata/icon extraction, generated indexes,
and version-specific repositories introduced for ATAK 5.5. It recommends the
`https://SERVER:8443/api/packages` update URL and truststore configuration. This
study did not exercise those UI setup instructions or automatic installation.

Pinned [package routes](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/ots_api/package_api.py)
emit a headerless CSV inside `product.infz`. Its ordered fields are:

1. platform
2. plugin type
3. Android package identifier
4. display name
5. version name
6. revision/version code
7. artifact filename
8. icon filename
9. description
10. APK hash
11. minimum Android SDK
12. TAK prerequisite
13. artifact size

Icons, when present, are additional ZIP entries. `atak_version` selects the
repository directory and database filter; it is not a fourteenth CSV field.
The generic artifact route reads from the common packages directory regardless
of its optional version prefix. Administrative GET/POST/PATCH/DELETE
`/api/packages` use Flask-Security authentication and the `administrator` role;
they are distinct from certificate-authenticated repository reads.

The pinned [certificate verifier](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/marti_api/marti_api.py)
validates the forwarded certificate against the CA, without looking up active
accounts, channel permissions or per-package entitlement. The disabled-account
result above is an observed consequence in this deployment, not a claim about
every OTS deployment's proxy or revocation configuration.

The [package model](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/models/Packages.py)
extracts package/version/SDK fields from an APK and a `plugin-api` manifest value
for `tak_prereq`. It computes SHA-256 from the upload stream after the route saves
that stream. **Unverified source concern:** the stream may be exhausted at that
point; a real APK upload must verify that the published digest equals the saved
bytes. Direct fixture seeding deliberately does not validate that path.

The pinned [UI page](https://github.com/brian7704/OpenTAKServer-UI/blob/3cc52c248f07bb866ce2815f9d6fed1c71064de2/src/pages/PluginUpdates.tsx)
posts multipart `apk`, `icon`, `description`, `platform`, `plugin_type` and
`atak_version`. It displays version, ATAK version, OS requirement and revision,
with installation flags. Its listing has no digest column. This is source
inspection, not a rendered UI observation or a UI build qualification.

ATAK's pinned [RemoteProductProvider](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atakmap/android/update/RemoteProductProvider.java)
tries an API-version-specific URL and falls back to the original repository on a
connection exception. Its selected version can be affected by the desired API
preference; do not infer the exact request path from the APK version alone.
[ProductInformation](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atakmap/android/update/ProductInformation.java)
contains OS/API compatibility and installed-plugin signature checks and reasons.
[GetApkOperation](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atakmap/android/update/http/GetApkOperation.java)
uses the catalog SHA-256 when checking an already-downloaded file. These sources
do not establish what the pinned phone displays, nor a demonstrated rejection of
a newly downloaded wrong-digest artifact; those require native qualification.

## Native test-plugin requirements and remaining work

Before the native phase, obtain or build a harmless minimal lifecycle/tool plugin
against the exact compatible SDK/ABI and CIV flavor, with a unique synthetic
Android package ID, explicit versionName/versionCode/minSdk, icon, `plugin.xml`
and `plugin-api` manifest metadata. Pin SDK archive digest, build tools, dependency
versions and build command; record final APK SHA-256 and public signing
certificate fingerprint. Keep the signing key/password outside the repository.
Provide a second deliberately incompatible version and ensure tests do not
replace or alter an operational plugin.

The pinned [HelloWorld build](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/plugin-examples/helloworld/app/build.gradle)
sets ATAK_VERSION to **5.6.0** and uses a floating `3.+` TAK Gradle dependency;
therefore its enclosing 5.5.1.8 source tag alone does not supply a compatible,
reproducible plugin build. Resolve the matching SDK and dependency pins first.
Its [manifest](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/plugin-examples/helloworld/app/src/main/AndroidManifest.xml)
uses the build's `atakApiVersion` placeholder. The pinned
[signature validator](https://github.com/TAK-Product-Center/atak-civ/blob/7d583c8834f7f432da8dfc4a1e7c61d7df65e846/atak/ATAK/app/src/main/java/com/atak/plugins/impl/AtakPluginRegistry.java)
has an SDK-build branch and otherwise checks signatures against ATAK or accepted
keys, with additional validation paths. Establish the installed build's actual
policy before choosing signing; a locally self-signed APK is not automatically
loadable on a release client. No signing-policy changes were made here.

The exact remaining prerequisites and criteria are:

- Coordinator confirms RT-28, RT-07 and RT-11 integration and **RT-19 completion**
  before releasing the pinned client for this workflow; preserve the phone until
  then. Reconfirm its build/digest and capture its update preferences at test time.
- Build and digest-pin the chosen OTS UI artifact, then qualify it with OTS 1.7.0.
  This report pins UI source only.
- Supply the compatible synthetic APK, incompatible APK, matching SDK and accepted
  signing setup described above. Exercise normal administrator upload and verify
  published digest/metadata, rather than relying on direct fixture seeding.
- Capture actual ATAK Package Management list, compatibility reasons, digest
  handling and authentication/denial UI, including unauthorized downloads. The
  HTTP client results above cannot close these criteria.
- Select Rusty TAK's index/version behavior and active-identity/artifact permission
  policy explicitly, accounting for OTS's permissive certificate boundary and
  index HEAD differences. Implement and replay the same native workflow against
  Rusty TAK, including denial and incompatible-plugin cases.
- Run locked Cargo tests, formatting and Clippy for that later Rust code change.
  No Rust code changed here; this probe was validated by the live reference run.

Client distribution serves Android artifacts for a client to install.
Executing OTS server plugins loads Python extensions into the server; it is a
separate G05 capability, outside this study and outside the proposed G04 delivery
implementation. No server-plugin install/enable API was called.
