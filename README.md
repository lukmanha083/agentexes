# agentexes

An open-source platform for running long-lived, supervised software agents on Cloudflare, built in layers. Everything lives in this one repository.

| Component | What it is | Status |
|---|---|---|
| **RAVM** — Rust Actor Virtual Machine | A bytecode VM for lightweight, immutable, supervised actors, inspired by the Erlang BEAM; runs inside Cloudflare Durable Objects | Wasm and the Durable Object released as `ravm-v0.6.0` (milestone RAVM M6): the runtime is a Wasm module that runs a shard in a Cloudflare Durable Object over the object's SQLite, behind a gateway Worker, and the same module runs in Wasmtime; distribution over several shards comes next (M7) |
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

Each component is released on its own, with tags of the form `<component>-v<version>`. The latest is [`ravm-v0.6.0`](https://github.com/lukmanha083/agentexes/releases/tag/ravm-v0.6.0): Wasm and the Durable Object. The runtime of `ravm-v0.5.0`, with its durable actors and its store, is built as one Wasm module with a boundary of a few calls (contract 07). A Cloudflare Worker runs a shard of it in a Durable Object: the object's SQLite is the store, a pump runs the shard in slices between other events, an alarm brings a shard back for its timeouts, modules come from R2, and a gateway Worker is the way in from outside. The same module runs in Wasmtime, and every run through it is held against the runtime without Wasm. The conformance suites give the same on all three, a shard that loses its memory in each way the platform has goes on from its last commit, and what a shard holds and costs in an object is measured. Every name of the gateway is in one shard for now: several shards with messages between them, and a source language, are not there yet.
