# agentexes

An open-source platform for running long-lived, supervised software agents on Cloudflare, built in layers. Everything lives in this one repository.

| Component | What it is | Status |
|---|---|---|
| **RAVM** — Rust Actor Virtual Machine | A bytecode VM for lightweight, immutable, supervised actors, inspired by the Erlang BEAM; runs inside Cloudflare Durable Objects | Code loading and host calls released as `ravm-v0.8.0` (milestone RAVM M8): a program reaches what is outside its shard by host calls, each through a capability (fetch, R2, D1, a sandbox, a Container), a shard runs the actors of several releases side by side, and an actor goes to another release while it is sent to, without a message lost; hardening comes next (M9) |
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

Each component is released on its own, with tags of the form `<component>-v<version>`. The latest is [`ravm-v0.8.0`](https://github.com/lukmanha083/agentexes/releases/tag/ravm-v0.8.0): code loading and host calls. On top of the shards of `ravm-v0.7.0`, a program reaches what is outside its shard by host calls, each through a capability that a deployment declares and grants: the time, random bytes and the log at once, and a request (fetch, R2, D1, a sandbox, a Container) as an effect of its turn that is answered by one reply, which a durable actor gets also when its shard loses its memory under the request, and which is not made twice when it may be made once. A key of the gateway says what its holder may ask. A shard holds its modules by their identities and a release says which module a name means: actors of several releases run side by side, an actor goes to another release when it is asked to (`code_change`), a shard comes to the release of its deployment by itself and takes away the releases no actor is of. The conformance cases of host calls and releases give the same natively, in Wasmtime and in Durable Objects, clients use ledgers through the gateway while a release is rolled out with objects ended and a deploy in the middle and no message is lost, and what a host call of each kind and an upgrade cost on Cloudflare is measured. A source language, quotas and the procedure for upgrading the runtime itself are not there yet.
