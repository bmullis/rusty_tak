# Integrate an operator admin console into the browser workspace

[ADR-0001](0001-browser-map-workspace.md) reserves the application header for a second operator workspace when device and channel administration ships, with its own views and access checks. Rusty TAK integrates the Operator Admin Console alongside the live map as `Map | Admin` inside the existing `@effect/ui` browser application, sharing the Field atlas low-light [design system](../browser-map-design-system.md), square-corner tokens, and mTLS transport without exposing administration to non-admin clients.

## Authorization and SQLite role model

- **Explicit SQLite `admin_roles` table (schema version 3)**: Operator privileges are stored in `admin_roles (device TEXT PRIMARY KEY REFERENCES devices(id))` inside the device store. Existing version 2 stores open read-only without breaking compatibility (treating all devices as non-admin until migrated), and `device init` or `device set-admin` migrates the store cleanly to version 3 while preserving `devices`, `channels`, and `memberships`.
- **CLI-only role management**: Admin privileges can only be granted or revoked via the local operator CLI (`rusty-tak device set-admin --store PATH --id SHA256 --enabled true|false` or `device create --admin`). Client enrollment (`src/enrollment.rs`) and local-user registration (`POST /map/api/admin/devices`) never touch `admin_roles` and can never grant administrator rights.
- **Fail-closed checks**: `Store::is_admin(identity)` requires the leaf certificate to be registered, enabled, directory-admitted (when applicable), and present in `admin_roles`. Missing or corrupt stores fail closed with HTTP `503`.
- **Capability discovery**: `GET /map/api/tracks` returns `isAdmin: bool` for the authenticated certificate. Non-admin viewers never see the `Admin` tab in the header and receive `403` on every `/map/api/admin/*` route. Unauthenticated requests receive `401`.
- **CSRF and transport hardening**: All `/map/api/admin/*` responses carry `Cache-Control: no-store` and the map workspace CSP. Every mutating endpoint (`POST`, `PUT`) enforces a matching same-origin `Origin` header (`https://<host>`) and `Content-Type: application/json`, returning `403` otherwise. Every access check and mutation emits `audit_v1` records without logging PEM certificates or secrets.
- **Self-lockout safeguard**: `POST /map/api/admin/devices/{id}/status` refuses (`409`) to disable the calling administrator's own leaf identity, and `POST /map/api/admin/enrollments/{name}/disable` refuses to disable an enrollment scope that issued the calling admin's certificate.

## Admin API surface (`/map/api/admin/*`)

| Method & Path | Purpose |
| --- | --- |
| `GET /map/api/admin/status` | Live server readiness, connection limit, active connections/sessions, accepted/closed/rejected/delivered/dropped/pending counts from `monitor::Monitor`, core device/channel/enrollment counts, and optional mission/package/profile/plugin configured counts. |
| `GET /map/api/admin/devices` | List registered devices (`id`, optional local `name`, `enabled`, `admin`, `source`, and per-channel directional `grants`). |
| `POST /map/api/admin/devices` | Atomically register a new local user (`name` + leaf `certificate` PEM). Rejects duplicates and never re-enables or grants admin. |
| `POST /map/api/admin/devices/{id}/status` | Enable or disable a device (`{ enabled: bool }`). Disabling closes active CoT sessions via the device store watcher. |
| `GET /map/api/admin/channels` | List channels with sender/receiver/member counts and authorized members. |
| `POST /map/api/admin/channels` | Create a validated channel (`1–64` ASCII letters, digits, `.`, `_`, `-`). |
| `PUT /map/api/admin/channels/{name}/grants` | Atomically set or remove a device's directional grant (`send`, `receive`, `both`, `none`), reusing `channel::set`. |
| `GET /map/api/admin/enrollments` | List enrollment scopes (`name`, `uid`, `expiresAt`, `enabled`, `expired`, `directory`, `issuedCount`, `channels`) without exposing salt or verifier. |
| `POST /map/api/admin/enrollments` | Create a local enrollment grant (`name`, optional `uid`, optional `ttlSeconds` or `expiresAt`). Generates a 256-bit hex secret returned once in the `201` response and stored only as a PBKDF2-HMAC-SHA256 verifier. |
| `POST /map/api/admin/enrollments/{name}/disable` | Disable an enrollment grant and any certificates issued under it. |
| `GET /map/api/admin/missions` | List missions (`configured: bool`, description, bound channel, creator/owner, subscriptions, active package/marker contents) without exposing mission bearer tokens or raw CoT XML. |
| `PUT /map/api/admin/missions/{name}/channel` | Atomically rebind an existing mission to another configured channel (`{ channel }`). Enforces same-origin `Origin`, JSON `Content-Type`, and strict unknown-field rejection. |
| `GET /map/api/admin/packages` | List uploaded data packages (`configured: bool`, SHA-256 hash, filename, MIME type, byte size, uploader/creator, channel, submitted timestamp, keywords) without reading archive blobs. |
| `GET /map/api/admin/profiles` | List assigned device profiles (`configured: bool`, label, assigned device fingerprint/name/status, channels, archive SHA-256, byte size, and central-directory member names without extracting bytes). |
| `GET /map/api/admin/plugins` | List registered ATAK plugins (`configured: bool`, package ID, version/revision, channel, repository, TAK prerequisite, min SDK, APK byte size, and pinned SHA-256). |
| `GET /map/api/admin/audit` | Query the bounded in-memory ring buffer (last 500 sanitized `audit_v1` records, newest first) with optional `event`, `outcome`, `actor`, and `limit` (`1..=200`) filters. Allowed Admin GET reads (`operator_read`, `operator_audit_read`) emit `audit_v1` to stderr without re-buffering so periodic console polls never evict mutations, denials, or session/lifecycle events from the ring buffer. |

## Workspace integration and staged roadmap

Switching between `Map` and `Admin` keeps the MapLibre instance mounted underneath the Admin overlay (`inert` and `aria-hidden` while in Admin, resized on return), preserving zoom, basemap, and map state. Inside Admin, desktop screens use a left section navigation rail, a center searchable resource list, and a right Inspector/Draft rail; narrow screens stack cleanly with `44 px` targets and zero horizontal overflow. Destructive actions (Disable device, Disable enrollment grant, Remove channel access) require explicit inline confirmation in the Inspector.

- **Stage 1 — Core Operations**: Overview (live monitor + counts), Devices (search, inspect, register local user, channel grants, enable/disable), Channels (list, create, member grant editor), and Enrollment (list, create with one-time secret reveal, disable).
- **Stage 2 — Missions, Packages, Profiles, Plugins & Audit Log**: Extended the `Admin` section rail into grouped **Core Operations** and **Content & Audit** sections, wired optional mission/package/profile/plugin stores into `BrowserMap` with clean `{ configured: false }` responses when omitted, added a bounded 500-entry thread-safe `audit_v1` ring buffer in `src/audit.rs`, and added Mission channel binding, copyable SHA-256 hashes, and filterable Audit Log inspection.
