# agentexes documentation

agentexes is one repository holding several components. Each component has its own folder here; documents at this level apply to the whole repository.

## Whole repository

| Document | Content |
|---|---|
| [engineering_setup.md](engineering_setup.md) | Toolchain, dependency policy, CI/CD, GitHub settings, code review |

## Components

| Component | Folder | Documents | Status |
|---|---|---|---|
| RAVM — the actor virtual machine | [ravm/](ravm/) | [specification.md](ravm/specification.md), [contracts/](ravm/contracts/README.md), [rasm.md](ravm/rasm.md), [library-conventions.md](ravm/library-conventions.md), [calibration.md](ravm/calibration.md), [platform.md](ravm/platform.md), [rattle-research.md](ravm/rattle-research.md) (research for the source language), [planted-faults.md](ravm/planted-faults.md) (what the mutation run found) | M1 (bytecode toolchain) released as `ravm-v0.1.0`, M2 (sequential VM) as `ravm-v0.2.0`, M3 (actors and scheduler) as `ravm-v0.3.0`, M4 (standard library) as `ravm-v0.4.0`, M5 (persistence) as `ravm-v0.5.0`, M6 (Wasm and the Durable Object) as `ravm-v0.6.0`, M7 (distribution) as `ravm-v0.7.0`, M8 (code loading and host calls) as `ravm-v0.8.0`; M6a (platform validation) was done before M6, without a release; M9 (hardening) next |
| edge — Wasm containers on microcontrollers, a fleet of devices for RAVM | [edge/](edge/), code in [`/edge`](../edge/README.md) | [contracts/](edge/contracts/README.md) (C1–C6), [gateway.md](edge/gateway.md) (the gateway of the devices), [research.md](edge/research.md) (Toit's architecture as the model) | Contracts drafted; firmware runs WAMR containers on an ESP32, `edge run` pushes one over Wi-Fi (Edge M4, first part), and `edge install` keeps one in the image store across restarts (Edge M1, first part); the gateway of the devices ([`/edge/gateway`](../edge/gateway/README.md)) takes telemetry, run locally only |
| sandbox — a Linux user space for an agent's shell commands, in a Durable Object | code and documents in [`/sandbox`](../sandbox/README.md) | [specification.md](../sandbox/docs/sandbox/specification.md), [internals.md](../sandbox/docs/sandbox/internals.md), [office-tools.md](../sandbox/docs/sandbox/office-tools.md) | Runs BusyBox, bash, git, jq and Python; its Worker is deployed by hand. Moved here on 26 December 2026 as a Cargo workspace of its own, with its own CI checks; RAVM reaches it through a capability (RAVM M8) |
| memory — TeslaDB, the memory of the agents, in a Durable Object | code and documents in [`/memory`](../memory/README.md) | [tesladb.md](../memory/docs/tesladb.md), [research.md](../memory/research.md) | A prototype: facts with their history, talks, runs, skills, rules for what an agent may do, and an MCP server; its Worker is deployed by hand. Moved here on 26 December 2026, with its own CI checks. The library for agents on RAVM waits for M8 |
| timeseries — a time-series database for the readings of devices, for a Durable Object | code and documents in [`/timeseries`](../timeseries/README.md) | [README.md](../timeseries/README.md), [research.md](../timeseries/research.md) (the plan, and the tests that chose the layout) | Write, read a range, summaries, delete, over a SQLite file and in a Durable Object, which was measured on Cloudflare once and is not deployed; RAVM reaches it by host calls after M8 |
| Durable workflow engine | — | — | Planned; starts after RAVM M8 |
| Agent harness | — | — | Planned; follows the workflow engine |

## Rules for adding a component

- Design documents go in `docs/<component>/`.
- Rust crates go in `crates/`, flat, with the component name as prefix.
- GitHub milestones are prefixed with the component name, for example `RAVM M0`.
- Releases are tagged `<component>-v<version>`, for example `ravm-v0.1.0` (see [engineering_setup.md](engineering_setup.md) §9.2).
- A folder or crate is created when the component has real content, not before.
