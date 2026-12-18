# Security Policy

## Supported Versions

Rusty TAK is currently an early `0.1.x` preview on `main`. Security fixes are applied to the latest `main` branch and any active `0.1.x` preview release.

| Version | Supported |
| --- | --- |
| `0.1.x` / `main` | Yes |

## Reporting a Vulnerability

**Do not open a public GitHub issue for security vulnerabilities.**

Report suspected vulnerabilities privately using [GitHub Private Vulnerability Reporting](https://github.com/bmullis/rusty_tak/security/advisories/new).

Please include:

- The affected Rusty TAK commit SHA or release version.
- A clear description of the vulnerability and its security impact (for example: mTLS authentication bypass, channel-isolation leak, privilege escalation, DoS, or secret disclosure).
- Minimal steps to reproduce using **synthetic data only** (disposable self-signed certificates, loopback addresses, and synthetic CoT coordinates). Never attach production certificates, private keys, enrollment secrets, LDAP credentials, or real operational locations.

Maintainers will acknowledge private reports and coordinate a fix and disclosure timeline with the reporter.

## Security Scope and Boundaries

Rusty TAK enforces mutual TLS, directional channel policy, explicit SQLite admin roles, and fail-closed authorization across its CoT, HTTPS/Marti, browser map, and operator admin interfaces. However, operators should note the following current boundaries:

- **No FIPS 140-3 cryptographic module validation**: Rusty TAK currently uses `rustls` with the `ring` crypto provider and has not undergone FIPS 140-3 module validation. See [government deployment notes](docs/government.md) for compliance status and evidence.
- **Operator-owned PKI and host security**: Issuing, protecting, rotating, and revoking CA keys, server certificates, enrollment secrets, LDAP bind credentials, SQLite stores, and host firewall/TLS termination controls remain the responsibility of the deploying operator.
- **No unauthenticated administration**: Administrative privileges are stored in the SQLite `admin_roles` table and granted only via the local CLI (`rusty-tak device set-admin` or `device create --admin`). Client enrollment and browser registration cannot grant administrator privileges.
