# RT-31 · Optional loopback-only UDP CoT ingest bridge

Enable local sensor gateways (ADS-B, AIS, mesh bridges, local scripts) to feed single Cursor on Target (CoT) XML datagrams into Rusty TAK over loopback UDP without weakening Rusty TAK's mutual-TLS core security model.

**Owner label** `ready-for-agent`
**Blocked by** RT-08, RT-10 and RT-15
**External prerequisite** None for automated verification; live ATAK-CIV `5.5.1.8` rendering QA is owned by the coordinator.

## Acceptance

- [x] Add opt-in CLI flags `--udp-ingest <LOOPBACK:PORT>` and `--udp-ingest-identity <SHA256>` requiring both flags together and `--device-store`.
- [x] Reject non-loopback `--udp-ingest` addresses (such as `0.0.0.0:8087` or `[::]:8087`) and invalid 64-character lowercase hexadecimal identities at startup, and print `UDP CoT ingest listening on <bound_addr>` once bound.
- [x] Bound each UDP datagram to 64 KiB, validate UTF-8 and single-event CoT XML `<event ...>...</event>` (preserving unknown `<detail>` elements and rejecting malformed, truncated, DOCTYPE, or multi-event datagrams without stopping the listener).
- [x] Enforce per-datagram fail-closed authorization against `--device-store`: the configured identity must be registered, enabled, directory-admitted, and hold a `send` grant on at least one channel; revoking `send` or disabling the identity immediately drops subsequent datagrams.
- [x] Route accepted datagrams through the existing bounded channel relay and browser-map track observer (`/map/api/tracks`) strictly scoped to the ingest identity's authorized `send` channels.
- [x] Emit sanitized `audit_v1` records for ingest startup, shutdown, denied datagrams, malformed datagrams, and accepted ingest without logging raw CoT payloads, and join the UDP thread cleanly on server shutdown.
- [x] Document the security model, CLI flags, examples, and channel behavior in [docs/udp-ingest.md](../udp-ingest.md) and cover startup validation, channel isolation, revocation, malformed resilience, browser map visibility, and clean shutdown in `tests/udp_ingest.rs`.

Implemented in `src/udp_ingest.rs`, `src/relay.rs`, `src/server.rs`, `src/channel.rs`, `src/browser_map.rs`, `src/mission.rs`, `src/audit.rs`, and `src/main.rs`. Verified with `cargo fmt --all --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked` (including `tests/udp_ingest.rs`).
