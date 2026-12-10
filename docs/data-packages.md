# Data packages

Packages are immutable opaque ZIP bytes, addressed by their computed SHA-256.
The server never extracts the archive. A package belongs to one explicit
channel; send membership permits upload, receive membership permits discovery
and download. Both require a currently enabled certificate identity. The
uploader needs current send membership to replace keywords. Removing a channel
grant or disabling a device takes effect on subsequent requests, including
requests over existing TLS connections; bytes already returned cannot be recalled.

Once attached to a [mission](missions.md), a package additionally requires a
current subscription to at least one mission that has referenced its digest.
This applies to search, content, HEAD and metadata reads, and persists after the
reference is removed because historical changes still contain the digest.
Unsubscribe revokes that grant; another referencing mission can still grant
access. Packages never attached to a mission retain ordinary channel sharing.

Initialize a dedicated package database with:

```sh
cargo run --locked -- package init --store packages.sqlite
```

Configure devices and directional channels with the [channel commands](channels.md).
Add these options to the existing managed server and enrollment HTTPS options:

```text
--package-store packages.sqlite --package-origin https://localhost:8443
```

The store must already exist. The origin is an operator-configured HTTPS origin
used in upload responses, never a client Host header. HTTPS currently also
requires the RT-09 enrollment configuration, including its initialized scope
tables and CA signing key; see [enrollment](enrollment.md). Keep database files
in a private directory. Back up the package database along with the device
store; it contains both archive blobs and metadata, with no external files.

| Route | Request and response |
| --- | --- |
| `POST /Marti/sync/missionupload?channel=alpha` | Exactly one multipart ZIP part, e.g. `name="assetfile"; filename="rt11.zip"`, `Content-Type: application/zip`; 200 with the absolute metadata URL. Optional `hash` must equal computed SHA-256; optional `creatorUid` is data, never authorization. |
| `GET /Marti/api/sync/search[?hash=SHA256]` | OTS version-3 resource envelope containing only receive-authorized metadata; maximum 100 rows in hash order. |
| `GET /Marti/sync/search?keywords=missionpackage` | Native ATAK envelope with `resultCount` and `results`, using the same authorization and 100-row limit as API search. Each result supplies `Hash` for `/Marti/sync/content?hash=SHA256`. |
| `GET /Marti/sync/content?hash=SHA256` | 200 with original bytes, `application/zip`, and inline filename. |
| `HEAD /Marti/sync/content?hash=SHA256` | 200 with an empty body when authorized and present, matching observed OTS HEAD behavior. |
| `GET /Marti/api/sync/metadata/SHA256/tool` | Same authorized binary download. |
| `PUT /Marti/api/sync/metadata/SHA256/tool` | Owner-only keyword replacement, at most 1,024 ASCII letters/digits/spaces/commas/dots/underscores/hyphens; 200 with empty body. |

No certificate returns 401; disabled or unknown identity returns 403.
An authenticated caller without receive permission gets an empty search and
404 for content or metadata by ID, the same status as an absent package.
Upload without channel send permission returns 403. Invalid multipart, digest,
or query returns 400. A duplicate content hash returns 409 without changing
the existing package or channel. Storage failure returns 503.

Native search follows the pinned OTS 1.7.0 field casing and types: `UID`,
`Name`, `Hash`, nullable `CreatorUid`, `SubmissionDateTime`, `EXPIRATION`,
`Keywords`, `MIMEType`, string `Size`, `SubmissionUser`, string `PrimaryKey`,
and `Tool`. Like that reference route, it labels stored packages with
`Keywords:["missionpackage"]` and defaults `Tool` to `public`; those fields do
not grant public access. `keywords` is accepted but does not filter results,
matching upstream. Optional `hash` narrows results using the existing query.
`PrimaryKey` is a local SQLite row identifier, not a portable content ID;
downloads use `Hash`. The API route retains its existing metadata semantics.
See [RT-19a evidence](evidence/rt-19a-native-packages.md) for the versioned
upstream contract and the remaining native-client qualification.

Archives are limited to 8 MiB; the complete multipart body is limited to
8 MiB + 4 KiB. Oversized upload returns 413. Shared HTTPS transport allows at
most 16 requests and gives each a ten-second total lifetime. Other routes retain
the existing 64 KiB request limit and denial behavior. Ambiguous framing,
chunked bodies and duplicate HTTP headers are rejected by that transport.
Interrupted bodies and malformed multipart never reach a storage commit.
The package bytes and metadata become visible together in one SQLite commit;
the final send authorization is repeated in that transaction.

The accepted multipart shape is intentionally the captured single-file form:
Content-Disposition followed by Content-Type, CRLF delimiters, a simple ASCII
filename, and an ASCII alphanumeric/hyphen/underscore boundary of at most 70
bytes. Extensionless names with ZIP content type gain `.zip`; other extensions
are rejected. Arbitrary multipart header order, additional form fields, non-ZIP
conversion, pagination beyond the first 100 results and native TAK client
qualification remain outside this implementation. The channel query is a Rust
extension: native clients that do not send it need a separately designed channel
selection policy. [RT-11 evidence](evidence/rt-11-data-packages.md) records the
observed reference differences.
