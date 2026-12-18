# RT-30 · Add Rust mTLS CoT sender and receiver examples (XML & TAK Protocol v1)

**Owner label** `ready-for-agent`

Provide two minimal, copy-pasteable Rust examples under `examples/` that demonstrate connecting to a Rusty TAK listener over mutual TLS, publishing and receiving Cursor on Target (CoT) events in both XML and TAK Protocol v1 protobuf modes without adding new crate dependencies.

## Acceptance

- [x] `examples/cot_sender.rs` connects over mTLS (`--addr`, `--server-name`, `--ca`, `--cert`, `--key`, `--uid`, `--callsign`, `--lat`, `--lon`, `--stale-secs`, optional `--tak-v1`), emits a CoT marker with ATAK-compatible millisecond UTC `Z` timestamps (`YYYY-MM-DDTHH:MM:SS.mmmZ`), and waits for a session-local `t-x-c-t` heartbeat echo before exiting.
- [x] `examples/cot_listener.rs` connects over mTLS (`--addr`, `--server-name`, `--ca`, `--cert`, `--key`, optional `--tak-v1`, optional `--count N`), decodes incoming XML or TAK Protocol v1 protobuf CoT frames via `rusty_tak::encoding::Reader`, and prints a summary line (`uid`, `type`, `callsign`, `lat`, `lon`, `stale`) per event.
- [x] Both examples use `rusty_tak::listener::crypto_provider()` and existing `Cargo.toml` dependencies only (zero `Cargo.toml` / `Cargo.lock` changes and zero `rustls` deprecation warnings).
- [x] `tests/examples_smoke.rs` exercises end-to-end round-trip delivery between the compiled `cot_sender` and `cot_listener` binaries against a real loopback Rusty TAK listener with disposable certificates in both XML and `--tak-v1` modes.
- [x] `README.md` and `docs/README.md` document how to run both examples with `cargo run --locked --example ...`.
- [x] Locked formatting, Clippy (`--all-targets -- -D warnings`), example builds, and full test suite pass.
