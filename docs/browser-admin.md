# Local operator console

Run the console as a separate loopback HTTPS listener against the relay's existing device store. It serves `/admin` and operator APIs only; TAK client routes and enrollment credentials are unchanged.

Initialize devices and create groups with the existing `device init` and `channel create` commands. Generate a random token of at least 32 bytes for each operator; store only its lowercase SHA-256 hex digest in a private JSON file mapping digests to `admin` or `non-admin`. For example, the following Python creates an administrator token and configuration in an already-created private working directory:

```python
import hashlib, json, os
from pathlib import Path
os.umask(0o077)
token = os.urandom(32).hex()
Path('admin.token').write_text(token)
Path('operators.json').write_text(json.dumps({hashlib.sha256(token.encode()).hexdigest(): 'admin'}))
```

```sh
rusty-tak admin --bind 127.0.0.1:9443 --cert server.pem --key server.key \
  --client-ca ca.pem --device-store devices.db --operators operators.json
```

Use a server certificate trusted by the browser, open `https://localhost:9443/admin`, and enter the administrator token. Operator configuration is read at startup; remove or rotate a token and restart the admin process to revoke it. Locking or reloading the page clears its in-memory token; no cookie or browser storage is used. Protect the token and configuration files as administrative credentials.

Create a local username with a single CA-issued client leaf PEM certificate. The registry binds that name to the certificate's SHA-256 identity, using the existing device store. Names use 1–64 ASCII letters, digits, dots, underscores or hyphens. Existing identities cannot be claimed, aliased or re-enabled through creation. New users have no groups. Certificate trust, validity and client usage are checked by the existing mTLS listener when the device connects.

Select the user and an existing group, then choose IN (send), OUT (receive), both, or no access. Saving replaces both directional permissions for that group and preserves other groups. The existing channel transaction applies policy and emits its audit action; the operator wrapper also records the authenticated operator digest. The relay evaluates policy during delivery, so changes can apply to active sessions; reconnect to verify the new policy.

This workflow manages local certificate accounts. Directory/LDAP users, password login, operator provisioning, enrollment scope editing, certificate issuance/renewal, deletion and arbitrary device adoption are outside it. An enrolled certificate cannot grant operator privileges. Use existing local commands for device disablement and group creation.

| Endpoint | Administrator operation |
| --- | --- |
| `GET /admin/api/users` | List local names, certificate identities, enabled state and memberships |
| `POST /admin/api/users` | JSON `name`, `certificate` (PEM); create atomically |
| `PUT /admin/api/groups` | JSON `name`, `group`, `mode` (`send`, `receive`, `both`, `none`) |

Every API request requires `Authorization: Bearer TOKEN`; mutations require `Content-Type: application/json`. Unknown credentials receive 401, configured non-admins receive 403, and invalid changes receive 400 without raw database errors. Public HTML/CSS/JS contain no registry data. The browser uses explicit bearer headers, the server grants no cross-origin access, and CSP restricts scripts and framing. Shared HTTPS request size, deadline and connection limits apply.

See the [RT-28c evidence](evidence/rt-28c-browser-admin.md) for the synthetic browser and direct HTTPS checks.
