# Contributing

Before opening a pull request:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
```

Every MCP tool change must update its JSON Schema, keep read-only safety defaults intact, and include an end-to-end test in `tests/gate_integration.rs`. Physical equations belong in verified libraries (such as `beadcheck`, `Varjam`, `compas-forge`, or `Xvarna`) rather than duplicated heuristics.
