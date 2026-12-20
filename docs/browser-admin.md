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
- **CSRF & caching protection:** All admin responses carry `Cache-Control: no-store` and the workspace CSP. Mutating routes (`POST`, `PUT`, `DELETE`) enforce a matching same-origin `Origin` header and `Content-Type: application/json`, plus strict unknown-JSON-field rejection.
- **Self-lockout safeguards:** The server refuses (`409`) to disable the calling administrator's own certificate or the enrollment scope that issued it, across both single-device and atomic bulk status updates.
- **Explicit confirmation:** Destructive or disruptive actions (force-disconnecting a live CoT session, disabling one or more devices, disabling an enrollment grant, deleting a channel template, or removing a channel grant) require explicit inline confirmation.

### Console sections

Switching between `Map` and `Admin` keeps the live map mounted underneath the Admin overlay so zoom, basemap, and tracks are preserved when you switch back.

#### Stage 1 — Core Operations & S6 Exercise Admin Operations

| Section | Capabilities |
| --- | --- |
| **Overview** | Live server readiness, connection cap and active CoT sessions, accepted/closed/rejected/delivered/dropped/pending counters, **Expiry Radar** summaries (`Expired`, `< 24h`, `< 7d`, `OK`, `Unknown`) for enabled device certificates and enrollment scopes, policy counts, and configured optional store summaries (`GET /map/api/admin/status`). |
| **Health** | Live federation peer configuration, transport (`xml` / `official-v2`), link state (`Connected` / `Disconnected` / `Not configured`), and last activity; loopback `--udp-ingest` bind address, identity, and live accepted/denied/malformed counters; and a **Stores & Retention** table covering `devices`, `history`, `videos`, `emergencies`, `missions`, `packages`, `profiles`, and `plugins` with `Configured` / `Not configured` badges, tabular counts, on-disk SQLite + WAL/SHM byte sizes (without exposing host filesystem paths), and retention/max-age policies (`GET /map/api/admin/health`, stderr-only poll auditing so periodic 5 s refreshes never evict the 500-entry audit ring). |
| **Sessions** | Live table of currently authenticated mTLS CoT sessions (`GET /map/api/admin/sessions`, stderr-only poll auditing so the 500-entry audit ring is never evicted) showing session ID, device name/fingerprint, observed callsign, active encoding (`XML` or `TAK v1`), live duration, last activity, and authorized channels, plus inline-confirmed single-session **Disconnect** (`POST /map/api/admin/sessions/{id}/disconnect`) that cleanly closes the TCP/TLS stream without disabling the device certificate. |
| **Devices** | Search registered certificates by name, fingerprint, or channel; inspect certificate expiry timestamps/countdowns and expiry warning badges (`Expired`, `< 24h`, `< 7d`); register local certificate users (`POST /map/api/admin/devices`); edit per-channel directional grants; enable or disable devices (`POST /map/api/admin/devices/{id}/status`); and run multi-select atomic **Bulk Channel Grants** (`POST /map/api/admin/devices/bulk-grants`) and **Bulk Status** (`POST /map/api/admin/devices/bulk-status`, with full `409` self-disable and sibling-cascade rollback). |
| **Channels** | List channels with sender/receiver counts, create validated channels (`POST /map/api/admin/channels`), and manage member directional grants (`PUT /map/api/admin/channels/{name}/grants`). |
| **Enrollment** | List enrollment scopes with expiry badges without exposing salts or verifiers (`GET /map/api/admin/enrollments`), create local enrollment grants with a one-time 256-bit hex secret reveal (`POST /map/api/admin/enrollments`), manage reusable **Channel Templates** (`GET/POST/DELETE /map/api/admin/enrollment-templates`), run atomic **Batch Enrollment** (`POST /map/api/admin/enrollments/batch`) with one-time secret reveal and JSON/CSV manifest downloads, generate in-memory **ATAK Onboarding `.zip`** packages (`POST /map/api/admin/enrollments/package`), and disable grants and their issued certificates (`POST /map/api/admin/enrollments/{name}/disable`). |

#### Stage 2 — Content & Audit Operations

Optional stores (`--missions enabled`, `--package-store`, `--profile-store`, `--plugin-store`, `--video-store`, `--history-store`) render clean unconfigured notices when omitted and populate automatically when enabled on the server:

| Section | Capabilities |
| --- | --- |
| **Missions** | Inspect missions, creator/owner metadata, subscriptions, and active contents (`GET /map/api/admin/missions`), and atomically rebind a mission's channel (`PUT /map/api/admin/missions/{name}/channel`). |
| **Packages** | Inspect uploaded data packages, MIME types, byte sizes, uploader/channel metadata, and copyable SHA-256 digests (`GET /map/api/admin/packages`). |
| **Profiles** | Inspect assigned device profiles, target device status, archive SHA-256 digests, and ZIP member listings without extracting payload bytes (`GET /map/api/admin/profiles`). |
| **Plugins** | Inspect registered ATAK plugins, versions, TAK prerequisites, min SDK, channel bindings, and pinned APK SHA-256 hashes (`GET /map/api/admin/plugins`). |
| **Audit Log** | Query the bounded 500-entry in-memory ring buffer of sanitized `audit_v1` records with event, outcome, actor, and limit filters (`GET /map/api/admin/audit`), and export filtered shift-handover logs as sanitized JSONL or formula-injection-safe CSV (`GET /map/api/admin/audit/export?format=jsonl|csv`, `Cache-Control: no-store`). Periodic read polls never evict mutations, denials, or lifecycle events. |

### Verification

Run the end-to-end Playwright Chrome suite (covering non-admin isolation, unconfigured store states, Core Operations, Content & Audit views, and desktop + handheld responsive layouts):

```sh
cargo build --locked
(cd tools/browser-map && pnpm install --frozen-lockfile --ignore-scripts && pnpm build)
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/check_admin_console.py target/debug/rusty-tak --browser-channel chrome
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/check_toc_wave4.py target/debug/rusty-tak --browser-channel chrome
```

> **Historical note:** The integrated Operator Admin Console supersedes the earlier standalone bearer-token `rusty-tak admin` listener originally verified in [RT-28c](evidence/rt-28c-browser-admin.md), which has been removed.
