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
is repeatable and upgrades the initial RT-12 tables with token, username, content
membership and ordered change tables without deleting missions or memberships.
Run it before starting an upgraded server. Protect the SQLite file and its
backups as private credentials: subscription tokens are persisted there.

| Operation | Request |
| --- | --- |
| Create | `PUT /Marti/api/missions/NAME?creatorUid=CLIENT_UID&group=CHANNEL&description=TEXT` |
| Discover | `GET /Marti/api/missions` |
| Read | `GET /Marti/api/missions/NAME` or `/Marti/api/missions/guid/GUID` |
| Subscribe | `PUT /Marti/api/missions/NAME/subscription?uid=CLIENT_UID` |
| Subscribe again | Same PUT, or PUT without uid with `Authorization: Bearer TOKEN` |
| Add references | `PUT /Marti/api/missions/NAME/contents?creatorUid=CLIENT_UID`, JSON `{"hashes":["SHA256"],"uids":["EVENT_UID"]}` |
| Remove a reference | `DELETE /Marti/api/missions/NAME/contents?creatorUid=CLIENT_UID&hash=SHA256` (or `uid=EVENT_UID`) |
| Read changes | `GET /Marti/api/missions/NAME/changes` |
| Resume changes | `GET /Marti/api/missions/NAME/changes?after=CURSOR` |
| Retrieve attached markers | `GET /Marti/api/missions/NAME/cot` |
| Unsubscribe | `DELETE /Marti/api/missions/NAME/subscription` |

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
captured mission model; mission deletion, metadata changes, passwords, invitations
and role management are not implemented and cannot be enabled by a role field.
Native TAK client compatibility is separate qualification work.
[Creation/subscription evidence](evidence/rt-12-production.md).

## Reconnect synchronization

Configure the existing `--package-store` and `--package-origin` options to attach
uploaded packages. Upload through `/Marti/sync/missionupload` as described in
[data packages](data-packages.md), then include its SHA-256 in `hashes`. Attachment
requires an existing package in the mission's channel. The archive is neither
copied nor moved. For marker content, first send a CoT event on the authenticated
stream, then attach its UID through the contents API using the same certificate.
With missions enabled, accepted `a-` and `b-` marker events from bound identities
are snapshotted under `(certificate identity, UID)`; another certificate claiming
the same UID cannot replace that author's snapshot. Attachment copies its marker
details and original event XML into mission state. `/cot` returns the current
attached events inside `<events>`. Unknown detail XML is preserved. If the sender
has not submitted a marker, its UID remains a reference with null details.

A fresh stream event alone does not change a mission. PUT the UID again to
publish its updated snapshot. Identical XML produces no additional change;
changed XML records a new ADD_CONTENT transition. Stream snapshots and mission
history are retained on disk. This does not change ordinary channel relay rules
or implement `<dest mission>` routing.

Updates require a current subscription, enabled device, and both send and receive
access to the mission channel. `creatorUid`, when provided, must match the
certificate's operator binding. JSON updates accept up to 100 references and
64 KiB; all references commit together or none do. Repeating an add or remove of
the current state changes neither membership nor history. Removing then re-adding
records both transitions. Timestamps come from the server; durable sequence
numbers determine replay order.

`/changes` publishes a `MissionChange` envelope following the captured OTS fields,
with an additional integer `cursor`. Save that cursor only after applying the
entire response, then reconnect with `after=CURSOR` for exclusive ordered replay.
Apply adds/removes as set operations using `contentResource.hash` for packages
and `missionGuid` for UID references (the latter follows the captured OTS JSON).
Retries of a history read are safe. Negative, malformed and future cursors return
400. Cursors belong to this database and mission; after restoring an older backup,
discard an invalid cursor and reconcile from the mission snapshot/full history.

Without `after`, the endpoint returns full history. Like the pinned reference,
`start` and `squashed` do not filter that history. Its `start` behavior and lost
re-add record make timestamps unsuitable as a reliable resume cursor. Mission
GET and subscription responses also include current references and history.
History is retained without compaction; pagination and live `t-x-m-c` CoT push
notifications are not implemented. This is a polling HTTPS workflow.

Unsubscribe deletes the caller's membership and token atomically. Old tokens
return 401, including after a fresh subscription issues a new token. Without a
token, unsubscribed history and `/cot` reads return 404. Channel peers can still discover
basic mission metadata and choose to join, but protected references/history are
redacted until they subscribe. Channel removal and device disable continue to
deny access. Unsubscribe is an opt-out, not an operator ban; revoke channel access
or disable the device to prevent rejoining.

Once a package has been attached to any mission, package search, GET, HEAD and
metadata reads additionally require a current subscription to a mission that
has referenced that hash, as well as current package-channel receive access.
This restriction survives reference removal so historical digests cannot bypass
unsubscribe. A subscription to another mission referencing the same package
still grants access. Packages never attached to a mission retain RT-11 channel
authorization. Removing content does not erase archived bytes.

[RT-13 reference capture, compiled-server checks and limitations](evidence/rt-13-mission-sync.md).
