# agentexes

An open-source platform for running long-lived, supervised software agents on Cloudflare, built in layers. Everything lives in this one repository.

| Component | What it is | Status |
|---|---|---|
| **RAVM** — Rust Actor Virtual Machine | A bytecode VM for lightweight, immutable, supervised actors, inspired by the Erlang BEAM; runs inside Cloudflare Durable Objects | Actors and the scheduler released as `ravm-v0.3.0` (milestone RAVM M3): many actors run in one shard, in memory; the standard library comes next (M4) |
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

Each component is released on its own, with tags of the form `<component>-v<version>`. The latest is [`ravm-v0.3.0`](https://github.com/lukmanha083/agentexes/releases/tag/ravm-v0.3.0): actors and the scheduler. On top of the sequential VM of `ravm-v0.2.0` it has a shard that runs many actors in turns: messages and both receive forms, timeouts, links, monitors and names, with every turn committed or undone as a whole. The same sequence of events gives the same result on every run, natively and in Wasm, which a deterministic simulation checks. Everything is in memory: there is no storage, no standard library and no Cloudflare adapter yet.
