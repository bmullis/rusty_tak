# Rusty TAK

Rusty TAK is an early-stage Rust server project for Team Awareness Kit clients. The first milestone is for two authenticated clients to exchange a Cursor on Target (CoT) event in a local test environment. The first executable prints its version and exits. The library frames XML CoT events for the upcoming TLS listener. Open-source license selection is open.

| Start here | Purpose |
| --- | --- |
| [Roadmap](docs/roadmap.md) | Delivery stages, unattended execution and release criteria |
| [Backlog](docs/backlog.md) | Pick the next task and find its acceptance criteria |
| [Server parity](docs/parity.md) | Compare observable behavior and track client test results |
| [Government requirements](docs/government.md) | Scope the deployment and map applicable requirements to evidence |
| [Contributor instructions](AGENTS.md) | Find the repository skills and update the local records |

## Build and test

From the repository root, run:

```sh
cargo build --locked
cargo test --locked
cargo run --locked
```

Verified with rustc and Cargo 1.94.1 on Apple silicon macOS. The root Cargo package builds the `rusty-tak` executable from `src/main.rs`. Its startup test in `tests/startup.rs` runs the compiled binary. The separate Python tools in `tools/reference/` exercise the reference server.

## CoT stream reader

Wrap a blocking byte source with `rusty_tak::CotReader::new(source)` and iterate over its results. Each successful item contains one event's original bytes, including its optional XML declaration and unknown detail elements. The reader returns as soon as the root `event` closes. Adjacent events need no delimiter.

The inclusive per-frame limit is **1 MiB (1,048,576 bytes)**, counted from the opening markup through the final `>`. Whitespace between frames is discarded. The reference format uses UTF-8 without a BOM. Comments or processing instructions before a root belong to the following frame and require that frame to complete. A framing error ends the iterator. CoT field and schema validation are separate from framing.
