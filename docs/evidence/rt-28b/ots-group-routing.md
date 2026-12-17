# OpenTAKServer 1.7.0 directory group qualification

Subsequent live qualification: [OTS 1.7.0 AD-schema streaming, official policy parity, and Rusty TAK continuous-session enforcement](policy-and-ots-qualification.md) executes unmodified OTS 1.7.0 end-to-end against a scalar-`cn` AD-subschema shim over the pinned OpenLDAP container and confirms live that `eud_handler --ssl` binds all mTLS clients to `__ANON__.OUT` (delivering to `outsider`), accepts an untrusted wrong-hostname LDAPS certificate (`CERT_NONE`), and continues delivering for natively `ppolicy`-locked certificates.

On December 11, 2026, a schema comparison in the pinned OTS image distinguished two prerequisites for the native delivery test. The LDAP library must return the group name in the form OTS consumes. The streaming controller must also obtain a directional membership for the authenticated client.

## Reproduce the group-name observation

The image contains OpenTAKServer 1.7.0, Flask-LDAP3-Login 1.0.2 and ldap3 2.9.1. This probe used the image's bundled schema snapshots and a synthetic sender DN in the group’s member attribute. Docker disabled networking for the probe.

```sh
docker run --rm -i --platform linux/amd64 --network none --entrypoint python \
  ghcr.io/brian7704/opentakserver@sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341 - <<'PY'
from ldap3 import Connection, MOCK_SYNC, OFFLINE_AD_2012_R2, OFFLINE_SLAPD_2_4, Server

for schema, group_class in [(OFFLINE_AD_2012_R2, "group"), (OFFLINE_SLAPD_2_4, "groupOfNames")]:
    server = Server("fixture", get_info=schema)
    connection = Connection(server, client_strategy=MOCK_SYNC)
    connection.bind()
    base = "dc=example,dc=test"
    member = f"cn=sender,{base}"
    group = "ots_blue_WRITE"
    connection.strategy.add_entry(f"cn={group},{base}", {
        "objectClass": group_class, "cn": group, "member": member,
    })
    assert connection.search(base, f"(&(objectClass={group_class})(member={member}))", attributes=["cn"])
    print(schema, repr(connection.response[0]["attributes"]["cn"]))
PY
```

Observed output:

```text
AD_2012_R2 'ots_blue_WRITE'
SLAPD_2_4 ['ots_blue_WRITE']
```

Flask-LDAP3-Login's installed `get_user_groups` returns the search result's attributes and adds the DN. The OpenLDAP result agrees with the [live grouped-user observation](fresh-admission-and-ots.md). The Active Directory schema result identifies a candidate for a live compatibility test. The offline probe exercised library decoding only.

## What the stream needs

Inspection of the same image found three distinct operations:

| Operation | Installed 1.7.0 behavior |
| --- | --- |
| LDAP login | The callback persists application roles. It excludes names ending in `_read` or `_write` when adding preference roles. [Login callback](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/ots_api/ldap_api.py) |
| TAK client lists channels | With LDAP enabled, the Marti API queries directory groups. It selects the configured prefix, reports `_write` as IN and `_read` as OUT. The original fixture's bare `blue` group does not express either direction. [Marti group API](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/marti_api/group_marti_api.py) |
| Authorized marker delivery | The streaming controller reads local `GroupUser` rows for sender IN and receiver OUT. The LDAP login and group-list paths inspected above do not create those rows. Both ordinary administrative membership writers direct the operator to LDAP when LDAP mode is enabled. [Streaming controller](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/eud_handler/client_controller.py) · [Group administration](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/ots_api/group_api.py) · [User administration](https://github.com/brian7704/OpenTAKServer/blob/9133c42f40a5519c77469fa03013b0fb1e54f9bf/opentakserver/blueprints/ots_api/user_api.py) |

A live positive comparison needs a live lookup in which ldap3 decodes the group’s `cn` as a string, direction-suffixed memberships, and observed delivery through the intended named channel. A successful login, group list or unqualified marker receipt alone cannot establish this. No supported directory-to-stream membership synchronization path was identified in the inspected release paths. This run established neither native delivery nor live Active Directory compatibility.
