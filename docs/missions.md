# Missions

Mission create, discovery, metadata reads and subscription use the shared HTTPS
listener. Provision the device store, distinct certificates, enrollment scope and
HTTPS CA as described in [enrollment](enrollment.md). Set channel permissions with
the [channel commands](channels.md). Then initialize the additive mission tables:

```sh
rusty-tak mission init --store devices.sqlite
rusty-tak mission bind --store devices.sqlite --id CERTIFICATE_SHA256 --uid CLIENT_UID --username DISPLAY_USERNAME
```

Run the binding command once per authorized certificate. The ID is the exact
leaf DER SHA-256 printed by `device create`; it is never a certificate common
name or a claimed CoT UID. UID bindings are unique and immutable through this
command. A duplicate or conflicting binding fails instead of replacing policy.
Usernames are operator-set display metadata and do not grant authority. Existing
enrollment UID records are not automatically adopted; bind the issued certificate
explicitly. Renewal produces a new certificate identity and requires operator
handling; migration of existing mission membership to a renewed identity is not
part of this workflow.

Add `--missions enabled` to the existing server invocation with `--device-store`,
`--https-bind` and `--enrollment-ca-key`. Enrollment and configured profile routes
remain active. Startup fails if mission setup has not been run. `mission init`
is repeatable and also upgrades the initial RT-12 tables with token and username
tables without deleting missions or memberships. Protect the SQLite file and its
backups as private credentials: subscription tokens are persisted there.

| Operation | Request |
| --- | --- |
| Create | `PUT /Marti/api/missions/NAME?creatorUid=CLIENT_UID&group=CHANNEL&description=TEXT` |
| Discover | `GET /Marti/api/missions` |
| Read | `GET /Marti/api/missions/NAME` or `/Marti/api/missions/guid/GUID` |
| Subscribe | `PUT /Marti/api/missions/NAME/subscription?uid=CLIENT_UID` |
| Subscribe again | Same PUT, or PUT without uid with `Authorization: Bearer TOKEN` |

All operations require a trusted TLS client certificate and an enabled registered
device. Creating requires both send and receive on the mission channel. Reading,
discovering and joining require current receive access. A subscription or token
does not preserve access after channel membership is removed. The server checks
device state and channel policy in the same SQLite transaction as mutations.

Successful create/subscription returns 201. Repeated subscription returns the same
token and creation time with one membership. Duplicate create returns 409; metadata
updates are outside this endpoint's implemented scope. Missing certificate returns
401, unknown or disabled device 403, and inaccessible or missing missions 404.
Discovery omits inaccessible missions. Wrong claimed UID returns 403. A supplied
token must belong to the current certificate and mission, otherwise 401. Corrupt
or inaccessible storage fails closed with 503. Error bodies are empty.

The core JSON structure follows the [pinned capture](evidence/rt-12-reference-capture.txt),
including owner and role fields, discovery's string group names, detailed reads'
group objects, UUIDs and subscription HTTP-date timestamps. Tokens are opaque
256-bit handles, not OTS RS256 JWTs. QR connection data is empty rather than
advertising an unconfigured client-visible server address. Roles describe the
captured mission model; operations for write, delete, password, invitation,
unsubscribe and role management are not implemented and cannot be enabled by a
role field. Native TAK client compatibility and mission change synchronization
are separate qualification work. [Evidence and limitations](evidence/rt-12-production.md).
