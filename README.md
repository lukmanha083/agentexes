# agentexes

An open-source platform for running long-lived, supervised software agents on Cloudflare, built in layers. Everything lives in this one repository.

| Component | What it is | Status |
|---|---|---|
| **RAVM** — Rust Actor Virtual Machine | A bytecode VM for lightweight, immutable, supervised actors, inspired by the Erlang BEAM; runs inside Cloudflare Durable Objects | Bytecode toolchain released as `ravm-v0.1.0` (milestone RAVM M1); the VM itself starts with M2 |
| Durable workflow engine | Timers, retries and recovery on top of RAVM actors | Planned, not started |
| Agent harness | Persistent, supervised AI agents and tool orchestration on top of workflows | Planned, not started |

Licensed under the [MIT licence](LICENSE).

## Documents

| Document | Content |
|---|---|
| [docs/README.md](docs/README.md) | Map of the documentation |
| [docs/ravm/specification.md](docs/ravm/specification.md) | RAVM design, BEAM research, milestones |
| [docs/ravm/contracts/](docs/ravm/contracts/README.md) | RAVM exact behaviour contracts |
| [docs/engineering_setup.md](docs/engineering_setup.md) | Tooling, dependencies, CI/CD, review (whole repository) |

## Layout

| Path | Content |
|---|---|
| `crates/` | All Rust crates, flat, named by component prefix (`ravm-*`) |
| `docs/<component>/` | Design documents per component |
| `docs/` (top level) | Documents that apply to the whole repository |

## Local commands

| Command | Does |
|---|---|
| `cargo fmt --all --check` | Formatting |
| `cargo lint` | Clippy, warnings are errors |
| `cargo test --workspace` | Native tests |
| `cargo wasm-check` | Core crates build for `wasm32-unknown-unknown` |
| `cargo wasm-test` | Core crate tests under Wasmtime |
