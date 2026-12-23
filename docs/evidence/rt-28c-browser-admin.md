# RT-28c — Local browser administration

## Pinned reference documentation

TAK Product Center Server **5.7-RELEASE-14**, immutable commit `5187abd46d827d37cfc5708805eced197a837e49`: [User Management UI](https://github.com/TAK-Product-Center/Server/blob/5187abd46d827d37cfc5708805eced197a837e49/src/takserver-core/src/main/webapp/Marti/documentation/takserver/usermanagementui/index.html), pinned by the [RT-28 source ledger](rt-28-source-ledger.md).

Retrieved source SHA-256: `7d9071c4ac10e6196a99ed4d077d4e8bed3a8b58e5b524ab56db5a3e32d8393c`.

The documented administration screen requires administrator access and edits local file users rather than LDAP accounts. Add User creates a user. The user menu opens View/Edit groups; operators place groups into directional boxes and select Update, or Reset to reload existing groups. IN allows the user to write messages into a group, OUT allows reading messages from it, and both permits both directions. These are source-documented behaviors, not a newly observed run of the reference server.

## Rusty TAK implementation

The [operator workflow](../browser-admin.md) uses an original labeled-form design, keyboard-operable native controls, visible focus states and live status feedback. It creates named certificate-backed local users and updates an existing group's IN/OUT policy. Directory accounts remain outside the workflow. Rusty TAK intentionally uses certificate identities rather than claiming password-account parity with the reference. Operator bearer tokens are independent of enrolled device certificates.

The separate `admin` subcommand reuses shared HTTPS framing/limits and the existing SQLite device/channel store. Creation inserts the identity and local name in one transaction. Group changes reuse the existing channel command transaction and audit action. Existing device identities cannot be adopted or re-enabled by creating a local username. The implementation does not modify TAK client routes.

## Observed local run — 2026-12-09

All identities and payloads were synthetic. Working directory: `/tmp/rt-28c-browser-1796859100`, mode 0700. Relay `127.0.0.1:65185`; operator HTTPS `127.0.0.1:65186`; test browser proxy `127.0.0.1:49269`. No QA device host service, trust store, port or certificate was changed.

Browser: Orca, Chrome **156.0.8078.129**, Electron **45.6.1**, macOS user agent. Desktop capture: 1200 × 1400 CSS pixels. The temporary synthetic CA was rejected by Orca's browser, and the CLI has no certificate-exception control. The browser therefore used a test-only HTTP loopback proxy forwarding to certificate-verified HTTPS. Direct API checks connected to HTTPS independently. Python disabled its additional X.509 strict-extension flag for the macOS-generated fixture certificates, while retaining CA signature and hostname verification. This demonstrates browser interactions and HTTPS backend enforcement; browser-native trust of this temporary CA remains untested. Production instructions require a browser-trusted server certificate.

Commands and fixture generation were preserved in historical `rt-28c-scenario.py` (removed in RT-52; preserved in git history). Setup provisions a temporary CA, server and two client leaves, random admin/non-admin tokens, a device store, and a `rescue` channel. The sender has IN/send only. Browser actions: unlock as admin, create `synthetic-recipient` with its leaf PEM, select `rescue`, set OUT/receive, save, lock, attempt unlock with non-admin token. The server was restarted and the registry remained intact. A modern-browser pattern error found during the first run was corrected by escaping the hyphen; the rebuilt page reported `checkValidity() = true` for `synthetic-recipient` without that error.

| Check | Expected | Actual |
| --- | --- | --- |
| Browser administrator creates user | Persist enabled identity with no groups | Passed |
| Browser saves OUT membership | Registry shows rescue OUT | Passed; [screenshot](rt-28c-admin.png) |
| Browser non-admin unlock | Denied; no registry shown | Passed; [screenshot](rt-28c-denied.png) |
| Direct HTTPS non-admin GET/POST/PUT | 403 for all | Passed |
| Direct HTTPS device certificate only GET/POST/PUT | 401 for all | Passed |
| Sender IN; recipient OUT after reconnect | Receive exact synthetic event | Passed |
| Sender IN; recipient IN after reconnect | No event | Passed |
| Sender IN; recipient IN+OUT after reconnect | Receive exact synthetic event | Passed |
| Sender IN; recipient no access after reconnect | No event | Passed |

The script verifies each reconnect using actual TLS client sockets and byte equality, with a 600 ms receive deadline for denials. The final snapshot leaves sender IN and recipient OUT. [Results and server snapshot](rt-28c-results.json) include commands, ports, identity fingerprints and expected/actual observations; [audit output](rt-28c-audit.log) records authenticated reads, denied operations, device creation and group updates without credentials or PEM content. Operator events identify the peer with a one-way token digest in the existing session field; channel mutations retain their existing CLI audit event plus an operator attribution event.

## Reproduction and checks

```sh
cargo build --locked
python3 docs/evidence/rt-28c-scenario.py setup /tmp/rt-28c-UNIQUE
# If needed for the isolated browser only, run in a separate terminal:
python3 docs/evidence/rt-28c-scenario.py proxy /tmp/rt-28c-UNIQUE
# Read state.json/proxy.json for assigned ports, perform browser actions above.
python3 docs/evidence/rt-28c-scenario.py verify /tmp/rt-28c-UNIQUE
python3 docs/evidence/rt-28c-scenario.py stop /tmp/rt-28c-UNIQUE
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
```

Toolchain: rustc 1.94.1 (`e408947bf`, 2026-03-25), Cargo 1.94.1 (`29ea6fb6a`, 2026-03-24), LibreSSL 3.3.6. Locked test suite (36 tests), formatting and Clippy passed. The new Rust integration test covers server handler authorization regardless of supplied device credentials, atomic duplicate rejection, disabled-device protection, local-only updates and durable registry reads. Both listeners were restarted on the final binary before the recorded final direct-API/reconnect run; the results include its SHA-256. Initial browser screenshots precede the nonvisual pattern and audit-classification fixes. This run proves scripted delivery, not a TAK client map display or directory-management compatibility. Shared backlog integration belongs to the coordinator.

## Integrated verification

All 52 locked Cargo tests, formatting and Clippy passed on the combined local main tree. The admin command uses a separate HTTPS listener and the same durable device and channel store.
