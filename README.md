# agentexes

An open-source platform for running long-lived, supervised software agents on Cloudflare, built in layers. Everything lives in this one repository.

| Component | What it is | Status |
|---|---|---|
| **RAVM** — Rust Actor Virtual Machine | A bytecode VM for lightweight, immutable, supervised actors, inspired by the Erlang BEAM; runs inside Cloudflare Durable Objects | The standard library released as `ravm-v0.4.0` (milestone RAVM M4): many actors run in one shard, in memory, with servers and supervisors; persistence comes next (M5) |
| Durable workflow engine | Timers, retries and recovery on top of RAVM actors | Planned, not started |
| Agent harness | Persistent, supervised AI agents and tool orchestration on top of workflows | Planned, not started |

Licensed under the [MIT licence](LICENSE).

## Documents

| Document | Content |
|---|---|
| [docs/README.md](docs/README.md) | Map of the documentation |
| [docs/ravm/specification.md](docs/ravm/specification.md) | RAVM design, BEAM research, milestones |
| [docs/ravm/contracts/](docs/ravm/contracts/README.md) | RAVM exact behaviour contracts |
| [docs/ravm/rasm.md](docs/ravm/rasm.md) | RASM, the text form of a RAVM module |
| [docs/ravm/calibration.md](docs/ravm/calibration.md) | What a reduction costs, measured natively and in Wasm |
| [docs/engineering_setup.md](docs/engineering_setup.md) | Tooling, dependencies, CI/CD, review (whole repository) |

## Layout

| Path | Content |
|---|---|
| `crates/` | All Rust crates, flat, named by component prefix (`ravm-*`) |
| `fuzz/` | Fuzz targets; a Cargo workspace of its own, needing a nightly compiler |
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

Fuzzing is described in [docs/engineering_setup.md](docs/engineering_setup.md) §6.2.

## Releases

Each component is released on its own, with tags of the form `<component>-v<version>`. The latest is [`ravm-v0.4.0`](https://github.com/lukmanha083/agentexes/releases/tag/ravm-v0.4.0): the standard library. On top of the shard of `ravm-v0.3.0`, which runs many actors in turns with messages, timeouts, links, monitors and names, it has a library written in the VM's assembly: calls with a reply, servers, supervisors with three strategies and three restart types, tasks, timers, and functions on lists, maps and binaries. Faults are injected into supervision trees by seed, and each tree is checked after them, natively and in Wasm. Everything is in memory: there is no storage, no source language and no Cloudflare adapter yet.
