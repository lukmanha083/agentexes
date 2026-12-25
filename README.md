# agentexes

An open-source platform for running long-lived, supervised software agents on Cloudflare, built in layers. Everything lives in this one repository.

| Component | What it is | Status |
|---|---|---|
| **RAVM** — Rust Actor Virtual Machine | A bytecode VM for lightweight, immutable, supervised actors, inspired by the Erlang BEAM; runs inside Cloudflare Durable Objects | Distribution released as `ravm-v0.7.0` (milestone RAVM M7): the actors of several shards send to each other, link and monitor each other over channels that apply every record once and in order whatever is lost between them, a registry in D1 says which shard has a name, and a root actor started from outside without a name is placed on a shard that has room; code loading and host calls come next (M8) |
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

Each component is released on its own, with tags of the form `<component>-v<version>`. The latest is [`ravm-v0.7.0`](https://github.com/lukmanha083/agentexes/releases/tag/ravm-v0.7.0): distribution. On top of the shard in a Durable Object of `ravm-v0.6.0`, a namespace is several shards. A message to an actor of another shard is a record of a channel between the two: it is never applied twice and always in the order it was sent, also when a call between the objects fails, comes twice or late and when either shard loses its memory. What a durable actor sent arrives whatever is lost; what a volatile actor sent may be lost with the memory of its shard, if it had not arrived. Links, monitors and exit signals cross shards in the same way, and a supervisor may have a child in another shard. A channel has its limits, and a shard that is not reached is waited for. A registry in D1 says which shard is asked for a name, and a root actor started from outside without a name is placed on a shard that has room. A simulation of several shards with a network that loses, repeats and delays is replayed natively, in Wasm and in Durable Objects with the same result, and what a message between two shards costs on Cloudflare is measured. A source language, and code that is loaded and upgraded while actors run, are not there yet.
