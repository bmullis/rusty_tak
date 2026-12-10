# ATAK plugin catalog

The compiled server serves locally provisioned APKs as inert download data on
the existing HTTPS listener. It never installs, loads or executes plugins, and
does not offer remote upload or automatic installation. This implements the
RT-28d server contract; native ATAK acceptance remains gated on RT-19.

## Provisioning

Use a dedicated catalog database, writable only by the local operator. Review
the APK signature, manifest and icon with trusted offline tooling before
publishing. The server checks ZIP structure, member paths, decompression bounds
and CRCs; it does **not** verify Android signatures or extract binary manifest
metadata. Metadata is an explicit operator assertion bound to the APK's exact
SHA-256. In particular, copy the manifest's `plugin-api` value unchanged into
`tak_prerequisite`; do not infer it from the repository version or display name.
Client signing-policy and compatibility decisions remain the client's job.

Example `metadata.json` for the retained compatible no-op fixture:

```json
{
  "repository": "5.5.1",
  "channel": "alpha",
  "package": "org.rustytak.rt28d.compatible",
  "filename": "rt28d-compatible.apk",
  "name": "RT28d compatible",
  "version": "1.0",
  "revision": 1,
  "min_sdk": 21,
  "description": "Synthetic no-op RT-28d fixture",
  "tak_prerequisite": "com.atakmap.app@5.5.1.CIV",
  "sha256": "8bd43301e38ad9ce378a2ff824111166e06432d86f6243e496e49e791afcf714"
}
```

```sh
rusty-tak plugin init --store plugins.db
rusty-tak plugin publish --store plugins.db --metadata metadata.json --file rt28d-compatible.apk --icon icon.png
rusty-tak plugin remove --store plugins.db --filename rt28d-compatible.apk
```

Publish atomically replaces an existing filename, including its metadata and
channel. Filenames are globally unique within a catalog; use distinct filenames
for multiple revisions. Add `--plugin-store plugins.db` to the existing server
command with `--https-bind`, `--device-store`, and enrollment TLS configuration.
It does not create another listener or require a public origin setting.
The chosen channel must have been created in the device store; without an
enabled reader's receive grant on that channel, its entries are invisible.

Inputs are limited to 16 MiB per APK, 256 KiB per PNG icon, and 8 KiB metadata.
There are at most 128 entries and 64 MiB aggregate committed payload (APKs,
icons and metadata). SQLite main-file growth through provisioning is capped
at 128 MiB; transaction journals require additional temporary disk space.
Replacements reuse free pages. APK validation permits at most 4,096 members
and 64 MiB total expanded data; no archive member is written to disk. Absolute,
traversing, backslash, special-file and ambiguous member paths are rejected.
CSV fields reject commas and control characters because the ATAK reader uses
literal comma splitting. Icons are size/signature checked PNG data, not decoded.

## HTTPS contract

All catalog routes require a TLS-verified client certificate, an enabled device
(including configured directory policy), and a receive grant for each returned
entry. Basic credentials and forwarded certificate headers confer no access.
Missing certificates return 401, unknown/disabled devices 403, and entries
outside the reader's grants 404. Store failures return 503. Policy is read on
each request; a response already authorized is a bounded snapshot.

| Route under `/api/packages` | Representation |
| --- | --- |
| `/repositories.inf` | Sorted newline-separated versions visible to this reader |
| `/product.infz` | ZIP containing `product.inf` and referenced PNG icons for all visible entries |
| `/{version}/product.infz` | Same format, restricted to one repository version |
| `/{filename}.apk` | Exact stored bytes, APK content type, SHA-256 ETag |
| `/{version}/{filename}.apk` | Same artifact lookup; version prefix does not filter, matching the capture |

GET and HEAD are supported. HEAD reports GET's content type/length with no
body. Artifact GET supports a single byte range (206, or 416 for unsupported/
unsatisfiable ranges). Unknown versions/artifacts and empty catalogs return
404. Other methods return 405 after device admission. All responses use the
shared transport's `Cache-Control: no-store` and connection close behavior.

Each `product.inf` row has the observed 13 columns: platform (`Android`), type
(`plugin`), package, display name, version, revision, APK filename, embedded icon
filename, description, exact APK SHA-256, minimum SDK, TAK prerequisite, byte
count. Both compatible and deliberately incompatible entries are preserved;
the server does not guess which client version is connected. Generated icon
names include the icon digest, avoiding collisions across package revisions.

Compared with the [captured reference upload](evidence/rt-28d/upload.md), Rusty
TAK deliberately preserves prerequisites, publishes the correct artifact
digest, generates an all-version index, enforces current device/channel policy,
and gives HEAD the corresponding GET metadata. Reference defects are not
compatibility requirements.

See [compiled-server evidence](evidence/rt-28d/compiled-server.md) for checks and
the remaining native acceptance criteria. Back up this separate catalog along
with device policy using the existing quiesced local-state procedure.
