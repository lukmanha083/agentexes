# RAVM — Rust Actor Virtual Machine

A bytecode virtual machine for lightweight, immutable, supervised actors, inspired by the Erlang BEAM, written in Rust and designed to run inside Cloudflare Durable Objects.

**Status:** repository foundation only. No VM code exists yet.

Licensed under the [MIT licence](LICENSE).

| Document | Content |
|---|---|
| [docs/ravm_specification.md](docs/ravm_specification.md) | Design, BEAM research, milestones |
| [docs/contracts/](docs/contracts/README.md) | Exact behaviour contracts (milestone M0, in progress) |
| [docs/engineering_setup.md](docs/engineering_setup.md) | Tooling, dependencies, CI/CD |

## Local commands

| Command | Does |
|---|---|
| `cargo fmt --all --check` | Formatting |
| `cargo lint` | Clippy, warnings are errors |
| `cargo test --workspace` | Native tests |
| `cargo wasm-check` | Core crates build for `wasm32-unknown-unknown` |
| `cargo wasm-test` | Core crate tests under Wasmtime |
