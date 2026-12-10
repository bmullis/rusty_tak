# RT-28d actual reference APK upload

Observed 2026-12-10 UTC (2026-12-09 America/Phoenix). **Reference API
observation only; native acceptance remains open.** No APK was installed or
executed, no Pixel was contacted, and the QA stack was not modified. The
coordinator owns backlog and integration.

## Result

Both retained signed no-op fixtures uploaded successfully through administrator
`POST /api/packages`. Both downloaded byte-for-byte unchanged through the
certificate-authenticated repository API. However, OTS published incorrect
SHA-256 values and omitted the manifest TAK prerequisites. Restarting the
disposable stack preserved these defects. This does not qualify compatible or
incompatible behavior in ATAK Package Management.

| Observation | Compatible fixture | Incompatible fixture |
| --- | --- | --- |
| Administrator multipart upload | 200, `success: true` | 200, `success: true` |
| Repository version submitted | `5.5.1` | `0.0.0` |
| Versioned `product.infz` | 200, one matching package and PNG icon | 200, one matching package and PNG icon |
| Expected manifest prerequisite | `com.atakmap.app@5.5.1.CIV` | `com.atakmap.app@0.0.0.CIV` |
| Published prerequisite | JSON `null`, CSV empty | JSON `null`, CSV empty |
| Download | 200, 12,815 exact original bytes | 200, 12,815 exact original bytes |
| Published SHA-256 | SHA-256 of empty bytes | SHA-256 of empty bytes |
| Download SHA-256 | `8bd43301e38ad9ce378a2ff824111166e06432d86f6243e496e49e791afcf714` | `9735ffecc20514a77749ff6ffd13e9133986deff67b1926c36f9d3ce58ed50ec` |

The wrong digest is
`e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855`.
Name, package ID, version `1.0`, revision `1`, minimum SDK `21`, icon and byte
count were extracted. Both installation flags remained false. The downloaded
bytes were compared directly with the external pinned APKs, not merely by
comparing hashes. APK bytes and private credentials are excluded from Git.

The generated `repositories.inf` contains `5.5.1` and `0.0.0`. The all-version
`/api/packages/product.infz` returns **404** after these two versioned uploads,
including after restart. Unlike the earlier direct-seed study, this run did not
call `create_product_infz` itself to create or repair an index.

## Authorization observed in both rounds

| Request | Identity | HTTP |
| --- | --- | --- |
| POST APK / GET administrative package list | None | 401 |
| POST APK / GET administrative package list | Valid ordinary-user login token | 403 |
| GET administrative package list | Valid administrator login token | 200 |
| GET either APK | None | 401 |
| GET either APK | Valid ordinary-user login token, no certificate | 401 |
| GET either APK and either versioned index | Valid recipient certificate | 200 |
| GET either versioned index | None | 401 |

Administrator uploads occurred only in the first round; the second round reads
the persisted records after a clean container/network restart. The existing
harness provisions fresh synthetic users and certificates and changes the
disposable administrator password. All package writes use the ordinary HTTPS
API. This run does not repeat disabled-account or channel-membership changes;
the earlier [certificate-boundary study](README.md) covers that separate scope.

## Reproducible inputs and transport

- OTS 1.7.0 source `9133c42f40a5519c77469fa03013b0fb1e54f9bf`, image
  `ghcr.io/brian7704/opentakserver@sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341`.
- RabbitMQ and nginx retain the [earlier pinned digests](README.md).
- [Signed SDK fixtures and toolchain](fixtures/README.md); the harness enforces
  both fixture digests before starting containers.
- [Pinned UI ZIP](fixtures/pins.json) SHA-256
  `51fd6dfe971f88fedd68d0ba5e39374d316d5bf937cc8e6a44d7d1daf4a52037`;
  `PluginUpdates-D3URAGTm.js` SHA-256
  `2af2c69ca66d6f858eee9b24e134029c2d030a5feff297e27fa92ac15fcd2f1b`.
  Both were rechecked locally. The bundle posts multipart `apk`, `icon`,
  `description`, `platform`, `plugin_type`, `atak_version`. This API run omits
  the optional icon to exercise APK icon extraction and explicitly submits
  false installation flags. The UI version selector omits `0.0.0`; that
  deliberately incompatible repository value was supplied through the ordinary
  API. No rendered UI qualification is claimed.
- Python 3.14.7 HTTPS client, with CA and `localhost` hostname verification and
  an explicit server leaf fingerprint check on every request. Fresh random
  loopback ports and Compose project isolate this instance. The backend has no
  host port; nginx replaces the certificate header with the certificate it
  verified. No `verify=False`, plaintext credential transport, or forged proxy
  certificate headers are used. The inherited CoT listener also verifies mTLS.

Run from the repository root with the external fixtures retained locally:

```sh
PYTHONDONTWRITEBYTECODE=1 python3 tools/reference/plugin_upload_reference.py \
  --fixtures /Users/brian/.local/share/rusty-tak/rt28d-fixtures-20261209-v4
```

The harness tears down its own containers and volumes and deletes temporary
credentials/logs. `OTS_ENABLE_PLUGINS` is false throughout. No server plugin
installation or enable endpoint is invoked. Successful completion means the
observation finished, not that the reference's catalog is correct.

## Reference defects and diagnostic evidence

1. **Wrong published digest:** the unchanged route saves the uploaded stream
   before `Packages.from_wtform` hashes `form.apk.data.stream.read()`. The
   observed empty-byte digest is consistent with the saved stream being
   exhausted. Both ordinary uploads reproduce it; the downloaded bytes remain
   correct. No repair or upstream patch was applied.
2. **Missing prerequisite:** the pinned model calls
   `manifest.find_all("meta-data", "lxml")`. A separate read-only parse using
   the same image and APKs returned zero nodes for that expression, while
   `find_all("meta-data")` returned the expected `ns0:name="plugin-api"`
   values for both fixtures. See [parser diagnostic](upload-parser-diagnostic.json).
   The diagnostic supplied `features="lxml"` explicitly to BeautifulSoup;
   the model supplies no parser name to its constructor and instead passes
   `"lxml"` as the second argument to `find_all`. This strongly localizes the
   extraction failure without changing server behavior.
3. **Missing all-version index:** `add_package` calls
   `create_product_infz(form.atak_version.data)` only. These nonempty-version
   uploads created their version-specific indexes but no global index. The
   observed 404 is limited to this fresh deployment/workflow.

Read-only image inspection confirmed the package-route, package-model and
certificate-verifier source hashes exactly match the existing
[source ledger](source-ledger.json): respectively
`b01f82e0678a40fc2d5b42b8b90516a3ef9ca46d8e65878b14ecbb26201a69e4`,
`aedee0e66dc9703445da0e5df86874c1029f17457979c1a5946f180c3abefb26`, and
`d250345c2d13049033c4837d57349a519a07199fe896f4ed51d76ae358003bf0`.

## Captures and limitations

The [first divergence](upload-first-divergence.txt) preserves the initial run:
both uploads succeeded, then an assertion expecting the compatible prerequisite
stopped at the first versioned index. Its disposable stack was removed. The
harness was adjusted to record metadata mismatches rather than abort, then
rerun from fresh state. [Complete sanitized capture](upload-capture.txt) includes
the two successful uploads, administrative records, literal index CSV, download
digests, byte-equality results, authorization statuses and restart replay.
The completed run records 36 HTTP observations, four exact byte comparisons,
four digest mismatches and four prerequisite mismatches. Python syntax parsing
and `git diff --check` passed; no Rust code changed.

Native list/download UI, compatibility rejection, digest handling and plugin
load behavior remain untested. No Rust server implementation or native
acceptance checkbox changes are included. These reference defects need an
explicit decision before using the catalog as the native comparison baseline.
