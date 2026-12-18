# Operator Admin Console

Rusty TAK provides an integrated **`@effect/ui` Operator Admin Console** inside the authenticated browser workspace (`Map | Admin`), sharing the Field atlas low-light [design system](browser-map-design-system.md), mutual TLS authentication, and SQLite policy stores. See [ADR-0002](adr/0002-operator-admin-console.md) for the full architecture, authorization model, and API contract.

## Integrated Operator Admin Console (`Map | Admin`)

### Granting administrator access

Operator privileges are stored in the SQLite `admin_roles` table (schema version 3) and can **only** be granted or revoked from the local operator CLI:

```sh
# Grant admin access to an already-registered client certificate identity (SHA-256 hex)
rusty-tak device set-admin --store /path/to/devices.sqlite --id <SHA256_ID> --enabled true

# Or grant admin access at registration time
rusty-tak device create --store /path/to/devices.sqlite --cert /path/to/admin.pem --admin
```

Client certificate enrollment and browser local-user registration can never grant administrator privileges. Non-admin browser clients never see the `Admin` tab and receive HTTP `403` on every `/map/api/admin/*` route; unauthenticated requests receive `401`.

When running the local demo (`./tak up --demo`), the generated loopback viewer certificate is automatically granted `admin` access so you can explore both `Map` and `Admin` immediately.

### Security & transport hardening

- **Fail-closed authorization:** Every `/map/api/admin/*` request verifies that the client certificate is registered, enabled, directory-admitted (when configured), and present in `admin_roles`. Missing or corrupt stores fail closed with `503`.
- **CSRF & caching protection:** All admin responses carry `Cache-Control: no-store` and the workspace CSP. Mutating routes (`POST`, `PUT`) enforce a matching same-origin `Origin` header and `Content-Type: application/json`.
- **Self-lockout safeguards:** The server refuses (`409`) to disable the calling administrator's own certificate or the enrollment scope that issued it.
- **Explicit confirmation:** Destructive actions (disabling a device, disabling an enrollment grant, or removing a channel grant) require explicit inline confirmation in the Inspector.

### Console sections

Switching between `Map` and `Admin` keeps the live map mounted underneath the Admin overlay so zoom, basemap, and tracks are preserved when you switch back.

#### Stage 1 — Core Operations

| Section | Capabilities |
| --- | --- |
| **Overview** | Live server readiness, connection cap and active CoT sessions, accepted/closed/rejected/delivered/dropped/pending counters, policy counts, and configured optional store summaries (`GET /map/api/admin/status`). |
| **Devices** | Search registered certificates by name, fingerprint, or channel; inspect identity metadata and source; register local certificate users (`POST /map/api/admin/devices`); edit per-channel directional grants; enable or disable devices (`POST /map/api/admin/devices/{id}/status`). |
| **Channels** | List channels with sender/receiver counts, create validated channels (`POST /map/api/admin/channels`), and manage member directional grants (`PUT /map/api/admin/channels/{name}/grants`). |
| **Enrollment** | List enrollment scopes without exposing salts or verifiers (`GET /map/api/admin/enrollments`), create local enrollment grants with a one-time 256-bit hex secret reveal (`POST /map/api/admin/enrollments`), and disable grants and their issued certificates (`POST /map/api/admin/enrollments/{name}/disable`). |

#### Stage 2 — Content & Audit Operations

Optional stores (`--missions enabled`, `--package-store`, `--profile-store`, `--plugin-store`) render clean unconfigured notices when omitted and populate automatically when enabled on the server:

| Section | Capabilities |
| --- | --- |
| **Missions** | Inspect missions, creator/owner metadata, subscriptions, and active contents (`GET /map/api/admin/missions`), and atomically rebind a mission's channel (`PUT /map/api/admin/missions/{name}/channel`). |
| **Packages** | Inspect uploaded data packages, MIME types, byte sizes, uploader/channel metadata, and copyable SHA-256 digests (`GET /map/api/admin/packages`). |
| **Profiles** | Inspect assigned device profiles, target device status, archive SHA-256 digests, and ZIP member listings without extracting payload bytes (`GET /map/api/admin/profiles`). |
| **Plugins** | Inspect registered ATAK plugins, versions, TAK prerequisites, min SDK, channel bindings, and pinned APK SHA-256 hashes (`GET /map/api/admin/plugins`). |
| **Audit Log** | Query the bounded 500-entry in-memory ring buffer of sanitized `audit_v1` records with event, outcome, actor, and limit filters (`GET /map/api/admin/audit`). Periodic read polls never evict mutations, denials, or lifecycle events. |

### Verification

Run the end-to-end Playwright Chrome suite (covering non-admin isolation, unconfigured store states, Core Operations, Content & Audit views, and desktop + handheld responsive layouts):

```sh
cargo build --locked
(cd tools/browser-map && pnpm install --frozen-lockfile --ignore-scripts && pnpm build)
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/check_admin_console.py target/debug/rusty-tak --browser-channel chrome
```

---

## Legacy standalone `rusty-tak admin` listener

For deployments that want a separate loopback-only HTTPS process authenticated with static bearer tokens instead of mTLS browser certificates, Rusty TAK retains the standalone `rusty-tak admin` subcommand.

Generate a random token of at least 32 bytes for each operator and store only its lowercase SHA-256 hex digest in a private JSON file mapping digests to `"admin"` or `"non-admin"`:

```python
import hashlib, json, os
from pathlib import Path
os.umask(0o077)
token = os.urandom(32).hex()
Path("admin.token").write_text(token)
Path("operators.json").write_text(json.dumps({hashlib.sha256(token.encode()).hexdigest(): "admin"}))
```

```sh
rusty-tak admin --bind 127.0.0.1:9443 --cert server.pem --key server.key \
  --client-ca ca.pem --device-store devices.sqlite --operators operators.json
```

Open `https://localhost:9443/admin` and enter the bearer token. Tokens are held only in page memory (no cookies or browser storage), and operator config changes take effect on process restart.

| Endpoint | Standalone administrator operation |
| --- | --- |
| `GET /admin/api/users` | List local names, certificate identities, enabled state, and memberships |
| `POST /admin/api/users` | Register a local username with a CA-issued client leaf PEM certificate |
| `PUT /admin/api/groups` | Replace a user's directional access (`send`, `receive`, `both`, `none`) on a group |

All requests require `Authorization: Bearer TOKEN`; mutations require `Content-Type: application/json`. See the [RT-28c evidence](evidence/rt-28c-browser-admin.md) for synthetic browser and direct HTTPS verification.
