# Certificate enrollment and renewal

Enrollment is opt-in and requires the persistent device store. Keep the store,
issuing CA key, server key and generated credentials in a private directory
outside Git. The issuing CA must be valid, have CA/keyCertSign constraints,
match its unencrypted PEM key, and be the single certificate passed as
`--client-ca`. The server certificate must match the HTTPS hostname.

Provision one credential per device scope. Usernames and UIDs each contain
1–128 ASCII letters, digits, dots, underscores or hyphens. UIDs are unique
across scopes; they bind enrollment, not CoT event data or routing identity.

```sh
umask 077
python3 -c 'import secrets; from pathlib import Path; Path("/private/operator/enrollment.secret").write_text(secrets.token_hex(32))'
target/debug/rusty-tak device init --store /private/operator/devices.sqlite
target/debug/rusty-tak enrollment grant --store /private/operator/devices.sqlite --name field_device --uid field-device-1 --secret-file /private/operator/enrollment.secret
target/debug/rusty-tak --bind 127.0.0.1:8089 --cert /private/operator/server.pem --key /private/operator/server-key.pem --client-ca /private/operator/ca.pem --device-store /private/operator/devices.sqlite --https-bind 127.0.0.1:8443 --enrollment-ca-key /private/operator/ca-key.pem
```

The grant command reads a generated 64-character hex secret without printing
it. It stores a salted PBKDF2-HMAC-SHA256 verifier (100,000 iterations).
Grants expire after 90 days. Duplicate names or UIDs fail and never reset
expiry or re-enable a scope. Credential rotation/reactivation is not exposed
yet; plan reprovisioning before expiry.

The client verifies HTTPS, fetches `GET /Marti/api/tls/config`, generates its
own key and signed PKCS#10 CSR, and posts the CSR to
`/Marti/api/tls/signClient/v2?clientUid=field-device-1` with
`Authorization: Basic <base64(field_device:secret)>`. Both PEM CSR and bare
base64 CSR bodies work, including native ATAK's 64-column wrapping and final
LF or CRLF. Bare bodies accept trailing XML whitespace (space, tab, CR, LF);
other characters outside the base64 alphabet and XML whitespace are rejected.
`clientUID` aliases `clientUid`. Supply the UID
literally using allowed characters. Keep the private key on the client;
never put credentials in URLs or shell command arguments.

For Accept `application/json` or `*/*`, the response has base64 DER strings
`signedCert`, `ca0` and `ca1` (both CA fields are the issuing CA). Accept
`text/plain` returns that JSON with text/plain content type. Other Accept
values return XML `<enrollment><signedCert>…</signedCert><ca>…</ca></enrollment>`.
Decode the leaf for the client's TLS stack or wrap it in certificate PEM.
The returned leaf and retained private key can immediately connect to CoT.

Certificates last 30 days, capped by CA expiry, with a five-minute notBefore
backdate for clock skew. Issuance fails if the CA has less than five minutes
remaining. Renew before expiry with the same exchange and credential; a new
key is recommended. Renewal is allowed anytime while the credential and scope
are enabled and the credential has not expired. No old certificate is required,
so clients can recover after expiry by omitting the expired certificate on
HTTPS. Any certificate actually presented is TLS-validated, including expiry.
Old valid leaves remain usable until expiry or scope disable; renewal does not
extend their expiry. There is no automatic renewal scheduler.

First enrollment with a local secret grants no channel memberships. The operator uses `channel set`
to grant directions explicitly. Renewal inherits those grants. Changing or
removing a channel grant on any leaf updates all leaves in that enrollment
scope atomically, so an older certificate cannot restore stale permissions
during a later renewal. If membership rows are inconsistent, renewal inherits
only the channels and directions common to every existing leaf.

CSR signatures are verified. Only the CSR public key is retained; the service
sets the scoped username CN, digitalSignature usage and clientAuth EKU.
Requests cannot grant CA authority, serverAuth, arbitrary SANs or another
identity. Each leaf has a random serial. Issuance commits the device and scope
mapping together before returning the certificate; transaction failure returns
no certificate and rolls back authorization. A retry after a lost committed
response issues another leaf in the same scope.

```sh
target/debug/rusty-tak enrollment disable --store /private/operator/devices.sqlite --name field_device
```

Disabling a scope, or running `device disable --store PATH --id SHA256` on
**any** enrolled leaf, disables the scope and every associated leaf atomically.
The existing device watchers close active CoT sessions. Restart preserves the
decision and renewal fails. Concurrent issuance either commits before disable
and is disabled with its siblings, or sees disable and fails. Explicit
`device create` cannot re-enable existing disabled fingerprints. Device-only
stores retain their existing behavior.

Missing, invalid, disabled or expired credentials return empty 401. UID mismatch
or disabled/missing previously issued device rows return empty 403. Malformed
CSR or ambiguous HTTP input returns empty 400; signing/store failures return
empty 500; unknown routes return 404. No request bodies, headers or underlying
enrollment errors are logged. Transport errors use a fixed message. Reference
capture raw logs remain private and are deleted during teardown.

## Directory-backed enrollment

Use `grant-directory` to bind an enrollment scope and device UID to one LDAP
distinguished name. The scope has the same 90-day lifetime as a local grant.
Use a distinct scope name and UID for each device, and create the mapped
channels in the device store before issuing certificates.

```sh
target/debug/rusty-tak enrollment grant-directory --store /private/operator/devices.sqlite \
  --name field_device_ldap --uid field-device-1 --dn 'uid=alice,dc=example,dc=test'
```

Add `--directory-admission fresh --directory-config /private/operator/directory.json`
to the HTTPS and CoT server invocation. Use the existing [LDAPS configuration](evidence/rt-28b/README.md#scope-and-selected-behavior)
with a trusted CA, service reader and group-to-channel mappings. The client uses
the same HTTPS CSR exchange with the scope name as the Basic username and the
LDAP user's current password. Rusty TAK reads the LDAP DN from operator policy.
It verifies the server name and certificate on LDAPS, binds as the user, then
checks account eligibility and mapped groups via the configured service reader.
Rusty TAK keeps the password out of the store, response and audit log.

Issuance and renewal atomically save the new certificate fingerprint, the
directory association, a 60-second password-authenticated admission lease and
the current directional group grants. An explicit `channel set` cannot override
those grants. Reconnecting checks eligibility and group mappings again, within
the lease. Renewing with a fresh CSR requires the current LDAP password and
creates a separate lease for the new certificate. A prior certificate is optional.
The 30-day leaf validity still applies, and existing leaves retain their own
short admission leases. New directory-enrolled certificates require fresh mode
for application admission.

Invalid passwords, disabled accounts, loss of all mapped groups, untrusted
directory TLS and directory outages deny issuance or renewal with HTTP 401.
Failed renewal leaves earlier leases subject to their original expiry and fresh
admission checks. Scope disable revokes all issued leaves. The current LDAP
policy uses the configured synthetic active-account marker and direct group
memberships. See the [directory enrollment test evidence](evidence/rt-28b/directory-enrollment.md).

## Shared HTTPS interface and limits

`https::bind` permits missing client certificates but verifies any presented
certificate. `https::serve` calls a `Fn(Request) -> Response` dispatcher.
Mount content routes by method/path and delegate enrollment to
`Enrollment::handle`. `Request::verified_client_leaf` comes from rustls, never
an HTTP header. `Request::authorized_device(&Store)` requires that leaf and
checks current device policy, returning the fingerprint. Content handlers must
check the verified leaf and current device policy and apply resource authorization; enrollment Basic credentials confer
no content access. Responses support binary bodies and extra headers.

This is loopback HTTP/1.1: one request per connection, 16 concurrent requests,
32 headers, 16 KiB total headers, 64 KiB request body, and ten seconds total
connection lifetime including TLS. Duplicate headers and transfer encoding
are rejected. Chunked uploads, keep-alive, HTTP/2 and streaming large packages
are not supported. Future upload work needs its own bounded body policy.
CoT listener admission/relay behavior is unchanged.

Enrollment commands explicitly add tables to the version-2 device store;
original device records are preserved. Older binaries do not implement
scope-wide revocation, so rollback loses that guarantee. Do not drop
`--device-store` as a fallback. See [RT-09 evidence](evidence/rt-09-enrollment.md).
Existing version-1 databases must first use the normal `device init` migration;
enrollment never migrates them implicitly. Audit events record fixed outcomes
and certificate/scope hashes, never enrollment secrets or CSR contents.

## Assigned device profiles

Initialize and populate the separate profile store with the local `profile`
commands, then add `--profile-store /private/operator/profiles.sqlite` to the
HTTPS command above. A missing or invalid store fails startup; omitting the flag
leaves the profile routes unmounted (404).

`GET /Marti/api/device/profile/connection?syncSecago=0` and
`GET /api/connection` return the authenticated enabled leaf's assigned archive,
with its SHA-256 as a quoted ETag and Cache-Control: no-store. Missing client
certificates return 401, unknown/disabled devices 403, enabled devices with no
assignment 204, and unavailable stores 503. Enrollment credentials and forwarded
certificate headers do not grant profile access. Names/query values never select
another device's assignment. Each request reads current device and assignment
state, so replacement, removal and disable apply without restarting.

Archives are opaque operator-supplied bytes, bounded to 4 MiB; the server does
not validate ZIP contents. Retrieval returns the full archive regardless of
syncSecago. Assignments survive restart but remain tied to the exact certificate
fingerprint; renewal requires explicit assignment to the new leaf.
See [RT-14 evidence and operator commands](evidence/rt-14-device-profiles.md).
