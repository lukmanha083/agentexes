# agentexes — Engineering Setup, Dependencies and CI/CD

**Date:** 14 December 2026
**Status:** Current as of release `ravm-v0.8.0` (RAVM milestone M8). Applies to the whole repository. Companion to `ravm/specification.md`.

---

## 1. What exists now

| Item | File | State |
|---|---|---|
| Cargo workspace, nine crates | `Cargo.toml`, `crates/*` | `ravm-format` holds terms, RTF, the module format, the instruction table, the code validator and the RASM assembler (M1, released as `ravm-v0.1.0`); `ravm-core` holds the arena, the interpreter and the collector (M2, released as `ravm-v0.2.0`) and the shard with its actors and scheduler (M3, released as `ravm-v0.3.0`); `ravm-std` holds the standard library, written in RASM (M4, released as `ravm-v0.4.0`); `ravm-core` also holds persistence, and `ravm-host` the store in a SQLite file and the native host (M5, released as `ravm-v0.5.0`); `ravm-cf` holds the runtime as a Wasm module, the boundary of contract 07, and `ravm-wasmtime` the host that runs it in Wasmtime (M6, released as `ravm-v0.6.0`); the channels between shards are in `ravm-core`, with their calls in `ravm-cf` (M7, released as `ravm-v0.7.0`); the host calls, the capabilities and the releases are in `ravm-core`, with their calls in `ravm-cf` (M8, released as `ravm-v0.8.0`) |
| Pinned toolchain | `rust-toolchain.toml` | Rust 1.99.1, with `rustfmt`, `clippy` and both Wasm targets |
| Lint policy | `[workspace.lints]` in `Cargo.toml` | `unsafe` forbidden everywhere |
| Command aliases, Wasm test runner | `.cargo/config.toml` | |
| Dependency audit policy | `deny.toml` | |
| CI | `.github/workflows/ci.yml` | Four required checks on every pull request |
| Fuzz targets | `fuzz/` | A workspace of its own; see §6.2 |
| Nightly fuzzing | `.github/workflows/fuzz.yml` | Not a required check |
| Benchmarks | `crates/ravm-core/benches/`, `.github/workflows/bench.yml` | Criterion; see §6.3 |
| Dependency updates | `.github/dependabot.yml` | Weekly |
| Git repository | — | `github.com/lukmanha083/agentexes`, public for now |
| GitHub settings and templates | `SECURITY.md`, `.github/` | See §6.4 |
| Licence | `LICENSE` | AGPL-3.0-only (MIT up to the release `ravm-v0.8.0`) |
| Edge runtime (second component) | `edge/`, `docs/edge/`, `crates/edge-*` | ESP32 firmware and its test containers, each a workspace of its own (Xtensa toolchain, `build-std`, `unsafe` FFI), with their own `[lints]`, lock files and `deny.toml`; WAMR as a submodule (`.gitmodules`). Setup and status in `edge/README.md`. What runs on a laptop is in the workspace, under its rules: `edge-core` (the image store, over a flash the firmware supplies, tested with power cuts at every byte; a running container's handles, timers, pins, events, compute time and exit codes; the manifest of contract C1 with its rules, in the data model of C3 §2; and the grants a manifest makes, as each host call asks them), `edge-proto` (the development channel's request signing and announcement), both of which the firmware also builds on, and `edge-cli` (the `edge` command, with the JSON form of a manifest; its JSON reader is written by hand, as the CBOR of `edge-core` is) |
| Sandbox (third component) | `sandbox/` | A Linux user space for an agent's shell commands, in a Durable Object: a Cargo workspace of its own with its guide, documents and Worker, which is deployed by hand. Its one dependency is `libm` (floating point without `std`, for the emulator), declared in its own `[workspace.dependencies]` |
| Sandbox CI | `.github/workflows/sandbox.yml` | Runs when `sandbox/` changes; see §6.1 |
| Memory (fourth component) | `memory/` | TeslaDB, the memory of the agents: a Worker and a Durable Object in TypeScript, with its documents, tests and `package-lock.json`, deployed by hand. At run time it needs only `@anthropic-ai/sdk`, to read events out of messages |
| Memory CI | `.github/workflows/memory.yml` | Runs when `memory/` changes; see §6.1 |
| Time series (fifth component) | `timeseries/` | A time-series database: a Cargo workspace of its own, with a core that is `no_std` and has no dependency, a store in a SQLite file (`rusqlite`, §4.2), the core as a Wasm module, the bench that chose the layout, and a Worker in TypeScript with its own `package-lock.json`, whose dependencies are tools only. Its module reads what a device sends with `edge-core` of the root workspace. Not deployed |
| Time series CI | `.github/workflows/timeseries.yml` | Runs when `timeseries/`, `crates/edge-core/` or contract C6 changes; see §6.1 |
| Gateway of the devices | `edge/gateway/` | A Worker in TypeScript with its own `package-lock.json`, whose dependencies are tools only, over the Wasm module of `crates/edge-link-cf`. Not deployed |
| Gateway CI | `.github/workflows/gateway.yml` | Runs when `edge/gateway/`, `crates/edge-link*`, `crates/edge-core/`, the Worker of the time series or contract C6 changes; see §6.1 |
| Edge CI | `.github/workflows/edge.yml` | Runs when `edge/`, `crates/edge-core` or `crates/edge-proto` changes; see §6.1 |

Not created yet, on purpose: the Cloudflare project and deploy workflow (M6).

## 2. Local machine

Everything CI runs can be run locally. What a development machine needs:

| Need | How | Required |
|---|---|---|
| Rust, through `rustup` | `rustup` reads `rust-toolchain.toml` and installs Rust 1.99.1 with `rustfmt`, `clippy` and both Wasm targets. A distribution's own `rust` package does not provide the Wasm targets | Yes |
| `wasmtime` | A package, `mise`, or the upstream installer. Runs `cargo wasm-test` | For the Wasm tests |
| Nightly toolchain and `cargo-fuzz` | `rustup toolchain install nightly --profile minimal` and `cargo install cargo-fuzz --locked`. The pinned toolchain stays the default | For fuzzing (§6.2) |
| `cargo-deny` | `cargo install cargo-deny --locked` | No: the audit runs in CI |
| `cargo-mutants` 27.1 | `cargo install cargo-mutants --locked`. A tool that is run, not a dependency of a crate | For the mutation run (§6.5) |
| CodeRabbit CLI | See §8 | For the local review |
| `espup`, `ldproxy`, `espflash`, and `uv` for `esptool` | `cargo install espup ldproxy espflash`, then `espup install --targets esp32 --toolchain-version 1.100.0.0`; ESP-IDF is downloaded by the first build. See `edge/README.md` | For the edge firmware only |
| Node.js 22.19 or later, and a Cloudflare account | `npm ci` in `cloudflare/experiments/` installs `wrangler` and `typescript` at the versions of its lock file | Only to run the experiments of M6a (§7.1) |

## 3. Crates

| Crate | `no_std` | Depends on | First used |
|---|---|---|---|
| `ravm-format` | Yes | — | M1 |
| `ravm-core` | Yes | `ravm-format`; to measure the library, `ravm-std` (a development dependency) | M2 |
| `ravm-host` | No | `ravm-core`, `ravm-format`; `rusqlite`, `getrandom` | M5 |
| `ravm-std` | Yes | `ravm-format`; to build it, `ravm-format` again (its assembler); to test it, `ravm-core` | M4 |
| `ravm-cf` | No | `ravm-core`, `ravm-format`, `ravm-std` | M6 |
| `ravm-wasmtime` | No | `ravm-cf`, `ravm-core`, `ravm-format`; `wasmtime`; for its tests, `ravm-host` | M6 |

`ravm-host` (since M5) holds the store of a shard in a SQLite file (`sqlite`) and the native host, which runs one shard over such a file and goes on at the next start where it was (`native`, and the program `ravm-host`). Its tests run the conformance checks of a store (`ravm_core::conformance`, which every adapter runs: contract 06 §2.4) against the file, replay logs of the simulation of `ravm-core` over the file and over memory and compare commit sequences and rows, also across the loss of the shard's memory, stop and start the host on `examples/counter.rasm` and, with the clock, the random bytes and the log granted (contract 09 §4.1), on `examples/watch.rasm`, and run the examples of durable actors (`examples/durable_counter.rasm`, `examples/idle_actors.rasm`) over both stores. They write their files under Cargo's directory for test files.

`ravm-cf` (since M6) is the runtime as a Wasm module: a `cdylib` for `wasm32-unknown-unknown` that exports and imports exactly what contract 07 says, and a library beside it, so that what is behind the exports is tested natively. `runtime` is what the exports do, over bytes; `host` is the imports as a trait and the store made of those that are a store's, which the shard uses under `ravm_core::pending`; `abi`, which is built for Wasm only, is the exports and imports themselves (§5.1). It uses `std`, for the allocator and the one instance it holds, and no platform API: the module imports the store, and random bytes and the log for the immediate host calls (contract 09 §9.2), and nothing else. Its tests run the runtime over a host whose store is in memory (`tests/runtime.rs`: the layouts, what is refused, what leaves the shard and when, and that the rows are those of a shard without the boundary), and build the module and read its import and export sections (`tests/module.rs`), which also holds the bound on its size. Running the module in a host is the Wasmtime host's (#126).

`ravm-wasmtime` (since M6) is the host that runs the module of `ravm-cf` in Wasmtime (specification §12.4): it confirms that the Wasm build does what the native one does, and is the first user of the boundary of contract 07 from outside it. `backing` is what the module imports, over any store of `ravm_core::store`, with random bytes that follow from a seed; `wasm` compiles the module, calls its exports and answers its imports, none of which traps; `native` is the same runtime without Wasm (`ravm_cf::runtime`) over the same imports, which a run through the module is held against. Both are a `Boundary`, the exports as a host calls them. It is a crate of its own, and no feature of `ravm-host`: every command of the workspace builds and checks it without a flag, and `ravm-host` and `ravm-cf` stay free of Wasmtime. Its tests (`tests/wasm.rs`) build the module with the profile `wasm-release` and run it over the store in memory and over the SQLite file: the checks of a store, the examples of durable actors, logs of the simulation and logs with losses, plans of two and of more shards with a network between them (over files too), the loss of an instance at every write, and every case of the semantic suite, of its host calls (`hosts.rasm`, in a shard that is given resources) and of the suite of the standard library as a host of the boundary runs it (`tests/common/conformance.rs`), each held against the runtime without Wasm (§6.3).

`ravm-std` holds no Rust besides the list of its modules. Its sources are RASM files in `crates/ravm-std/rasm/`, which its build script assembles and validates into module files: a source that does not assemble fails the build with its file and line. Its tests (`tests/library.rs`) run the cases of `tests/suite/` as actors of a shard and require a case for every exported function.

`ravm-format` holds the formats and the toolchain: its term type is an owned tree and its RTF decoder runs in one call. Since M3 `ravm-core` has its own decoder that writes into an actor's arena, charges reductions and can resume. The two must accept and reject exactly the same inputs; the fuzz target `rtf_arena` compares them (§6.2).

`ravm-format` and `ravm-core` are `no_std` (with `alloc`). That is a design guard, not a size trick: without `std` the core cannot read a clock, touch a file, spawn a thread or use a randomly seeded hash map. The determinism promised in the specification (§9.7) is enforced by the compiler.

## 4. Dependency policy

### 4.1 Rules

1. **The core stays nearly dependency-free.** Every dependency of `ravm-format` or `ravm-core` ships in the Wasm binary, counts against the bundle limit and is part of the attack surface.
2. **Each dependency needs a reason written in this file** before it is added.
3. **Core dependencies must be `no_std`** and must build for `wasm32-unknown-unknown`.
4. **No iteration over hash maps in the core.** Use `BTreeMap` or an explicit ordered structure. If a hash map is ever needed for speed, it uses a fixed hasher and is never iterated.
5. **Versions are declared once**, in `[workspace.dependencies]`. Crates opt in with `name.workspace = true`.
6. `Cargo.lock` is committed. CI uses `--locked`.
7. Licences, advisories, yanked crates and sources are checked by `cargo-deny` on every pull request.

### 4.2 Catalogue

| Dependency | Version | Used by | From | Reason |
|---|---|---|---|---|
| `thiserror` | 2.0 | all | M1 | Error type derivation; works without `std` |
| `sha2` | 0.11 | `ravm-format`, `edge-proto`, `edge-core` | M1 | Module identity hash (SHA-256); pure Rust, `no_std`, without its default features. A host may use the platform's own SHA-256 instead. Since Edge M4 also under the HMAC that signs a request of the edge development channel (edge contract C5 §8.3): the HMAC itself is fifteen lines in `edge-proto`, checked against RFC 4231, and not a dependency. Since Edge M1 also the digest of an image in the device's store (`edge-core`, edge contract C4 §2) |
| `proptest` | 1.12 | dev, all | M1 | Property tests (encodings, collector, preemption). Used with only its `std` feature: the `fork` and `timeout` features need processes, which the Wasm test run does not have |
| `libfuzzer-sys` | 0.4 | `fuzz/` only | M1 | Fuzzing the decoder, validator, RTF and assembler. Declared in `fuzz/Cargo.toml`, not in the catalogue: `fuzz/` is a workspace of its own, because it needs a nightly compiler |
| `criterion` | 0.8 | dev, benches | M2 | Benchmarks kept as regressions |
| `rusqlite` | 0.44 | `ravm-host`, `timeseries-sqlite`, `timeseries-bench` | M5 | The store of a native shard in a SQLite file (contract 06 §2.4). With two features and not its defaults: `bundled`, which compiles the SQLite that `libsqlite3-sys` carries (3.55) into the binary, so that every machine and CI run the same engine and none needs a library installed, at the cost of a C compiler at build time; and `cache`, which keeps prepared statements, since every operation of the store is one. Not the default `ffi-sqlite-wasm-rs`: the adapter is native only. In the workspace `timeseries/` it is the native store of the time-series database and the engine of its bench. Licences: `rusqlite` and `libsqlite3-sys` are MIT, SQLite itself is in the public domain, and what they bring (`bitflags`, `smallvec`, `hashlink` with `hashbrown` and `foldhash`, the two `fallible-*` iterators, and at build time `cc`, `pkg-config`, `vcpkg`) is MIT or Apache-2.0, `foldhash` Zlib: all on the list of `deny.toml` |
| `getrandom` | 0.4 | `ravm-host` | M8 | The random bytes the native host gives `random.bytes` (contract 09 §4.1), from the operating system: bytes fit for secrets are not written by hand, and the standard library has no stable call for them. MIT or Apache-2.0. It was in the lock file already, through `wasmtime` |
| `ed25519-dalek` | 3.0 | dev, `edge-link`; `edge/firmware` | Edge M5 | The signatures of the cloud link (contract C6 §2). In the workspace only the example `device`, which stands for a device against the real gateway, has it; in the firmware because the mbedTLS of ESP-IDF has no Ed25519, and it fits (`docs/edge/device-link.md` §9). Without its default features. Its SHA-512 is `sha2` 0.11, which the firmware builds in its small form (`sha2_backend_soft="compact"` in `edge/firmware/.cargo/config.toml`), or the image outgrows its slot. BSD-3-Clause |
| `embedded-svc` | 0.29 | `edge/firmware` only | Edge M5 | The HTTP client's calls over the connection of `esp-idf-svc`, which has it already but does not give them out in this form. With `std` for its errors. MIT or Apache-2.0 |
| `wasmtime` | 51.0 | `ravm-wasmtime` | M6 | Runs the module of `ravm-cf` natively, to hold the Wasm build against the native one (specification §12.4). With three features and not its defaults: `runtime` and `cranelift`, to compile and run a module, and `std`. Not the component model, WASI, async, the cache, the pooling allocator, profiling or `wat`: the module has plain exports and imports (contract 07, H1) and is given as bytes. It brings about eighty crates, Cranelift among them, into the builds of the workspace, and into no build of the module or of `ravm-host`. Licence: Apache-2.0 with the LLVM exception. The program `wasmtime` that `cargo wasm-test` runs (§2) is installed apart and may be of another version |
| `esp-idf-svc`, `log`, `embuild` | 0.54, 0.4, 0.33 | `edge/firmware` only | Edge | ESP-IDF from Rust (Wi-Fi, GPIO, NVS, the event loop), logging, and the build of ESP-IDF itself. Declared in `edge/firmware/Cargo.toml`, a workspace of its own, as `fuzz/` is |
| `libc` | =0.2.191 | `edge/firmware` only | Edge | Pinned, not chosen: 0.2.192 removed `flock` for ESP-IDF, which `esp-idf-sys` 0.39 still uses. The pin goes when `esp-idf-sys` releases a fix |
| WAMR (C, a submodule) | 2.4.6 | `edge/firmware` only | Edge | The Wasm runtime of the device: an interpreter and AOT loader small enough for an ESP32, with an ESP-IDF component. Apache-2.0 WITH LLVM-exception. Why WAMR: `docs/edge/research.md` |
| `worker` | — | — | — | Not used: the module has plain exports and imports, and the Durable Object's side is TypeScript written by hand (contract 07, H1) |

Written by hand rather than imported: LEB128, the term encoding, the arena and collector, the interpreter loop. These are the product.

State at `ravm-v0.8.0`: `ravm-format` uses `thiserror`, `sha2` and (for tests) `proptest`. Since M2 `ravm-core` uses `thiserror` and `proptest` as well. `criterion` is used by the benchmarks of `ravm-core` since M2, as a development dependency for native targets only. Since M4 `ravm-core` has `ravm-std` as a development dependency, for the benchmarks and the calibration of the library's examples: no cycle, since `ravm-std` is bytecode and needs `ravm-core` only for its own tests. Since M5 `ravm-host` uses `rusqlite` and `thiserror`, the latter with `std`. Its benchmark of persistence over the SQLite file uses `criterion`, as a development dependency. Since M6 `ravm-wasmtime` uses `wasmtime`; `ravm-cf` uses nothing beyond the crates of the workspace. M7 added no dependency. Since M8 `ravm-host` uses `getrandom`.

### 4.3 Settled choice

Module hashes use SHA-256, not BLAKE3 (`ravm/contracts/03-module-format.md` §3): it is what R2 checksums, Web Crypto and standard tools provide, and hashing speed does not matter for files of at most 1 MiB.

## 5. Code rules enforced by tooling

| Rule | Enforced by |
|---|---|
| No `unsafe` | `unsafe_code = "forbid"`, with one exception (§5.1) |
| No warnings | `RUSTFLAGS=-D warnings` in CI |
| Formatting | `cargo fmt --check` |
| No `unwrap`, `todo!`, `dbg!` left in | Clippy lints |
| Public items documented | `missing_docs`, and `cargo doc` with warnings as errors |
| Core has no platform access | `no_std`, plus the `wasm32-unknown-unknown` build |

If the arena later needs `unsafe` for performance, that is a recorded decision for one module, with the lint relaxed only there.

### 5.1 The one exception: the exports and imports of the Wasm module

Rust (edition 2024) has a function exported under its own name only by `#[unsafe(no_mangle)]`, and the functions of a host declared only in an `unsafe extern` block. Both are counted as `unsafe` code by the lint, and a Wasm module without them exports and imports nothing. So `ravm-cf` does not take the lints of the workspace as they are: its `Cargo.toml` repeats them with `unsafe_code = "deny"`, and its module `src/abi.rs`, and no other, allows it.

The exception is for those two declarations and nothing else:

- **No pointer is read or written through.** Bytes cross the boundary without it (contract 07 §2): the host is given the address of a buffer the module owns (a `Vec<u8>`) and writes there, and the module reads its own buffer. For an import the module gives the address and length of a slice of its own, and the host reads or fills it. The imports are declared `safe fn`, so calling them needs no `unsafe` block, and there is none in the crate.
- **No `static mut`.** The one instance is in a `thread_local!` with a `RefCell`; an export that is called while another is under way is refused, and does not find the instance borrowed twice.
- **The same in `timeseries-cf`** of the workspace `timeseries/`: its `src/abi.rs`, and no other file, for the same two declarations and under the same rules; `cargo wasm-lint` there sees it.
- **The same in `edge-link-cf`**, which has exports and no imports: its `src/abi.rs`, and no other file. The gateway's CI runs Clippy over it for Wasm.
- **What is behind the exports is not in that file.** `runtime.rs` and `host.rs` are under `deny`, as the rest of the workspace is under `forbid`.

`cargo lint` runs natively and does not see `abi.rs`, which is built for Wasm only: CI runs Clippy over `ravm-cf` for `wasm32-unknown-unknown` as well (§6.1).

## 6. Continuous integration

### 6.1 On every push to `main` and every pull request

| Job | Steps | Catches |
|---|---|---|
| **lint** | `cargo fmt --check`; `cargo lint`; `cargo doc` | Style, Clippy findings, broken or missing docs |
| **test** | `cargo test --workspace --locked` | Native behaviour |
| **wasm** | `cargo wasm-check`, which also builds `ravm-cf`; Clippy over `ravm-cf` for `wasm32-unknown-unknown`; `cargo wasm-test` (under Wasmtime) | Platform dependencies in the core; native/Wasm differences |
| **Sandbox** (`sandbox.yml`, only when `sandbox/` changes; not required) | In the sandbox's own workspace: fmt, Clippy, the tests in release mode with the BusyBox they embed (fetched and checked against a SHA-256), the build for `wasm32-unknown-unknown`, and the tests of its Worker's code under Node | A sandbox that no longer builds or passes its tests |
| **Memory** (`memory.yml`, only when `memory/` changes; not required) | `npm ci`, the types of the bindings, the type check, and the tests in the runtime of Workers | A memory that no longer builds or passes its tests |
| **Time series** (`timeseries.yml`, only when `timeseries/`, `crates/edge-core/` or contract C6 changes; not required) | In its own workspace: fmt, Clippy, the tests in release mode, the build of its core and its module for `wasm32-unknown-unknown` with Clippy over the module, `cargo deny check` over its lock file, and the type check and tests of its Worker in the runtime of Workers | A database that no longer builds or passes its tests |
| **Gateway** (`gateway.yml`, only when what it is made of changes; not required) | Clippy over `edge-link-cf` for `wasm32-unknown-unknown`, the build of its module and that of the time series, the type check, and the tests in the runtime of Workers. The Rust tests of `edge-link` are in **test** | A gateway that no longer builds, or lets in or loses what it should not |
| **Edge firmware** (`edge.yml`, only when `edge/`, `crates/edge-core` or `crates/edge-proto` changes; not required) | fmt, Clippy and build of every container in `edge/guests/` and of `edge/firmware`; the app image against a 1.5 MiB budget; the flashable image as an artifact. The esp toolchain is installed by `espup`, whose download is checked against a SHA-256 | A firmware that no longer builds, or outgrows its slot |
| **Edge dependencies** (`edge.yml`) | `cargo deny check` over the firmware's lock file, with `edge/firmware/deny.toml` | The same as **deny**, for the firmware |
| **deny** | `cargo deny check`, for the workspace and for `fuzz/` | Vulnerable, yanked, wrongly licensed or off-registry dependencies |

The **test** job also runs the module in Wasmtime (`ravm-wasmtime`, §3), and so needs the target `wasm32-unknown-unknown`. It builds the module of `ravm-cf` with the profile `wasm-release`, reads what it imports and exports, and fails when it is larger than the bound in `crates/ravm-cf/tests/module.rs` (800,000 bytes; `ravm/platform.md` §8.1).

The **wasm** job is the important one. It runs the same test suite in WebAssembly from the first line of VM code, long before anything is deployed, so "native and Wasm behave identically" is checked continuously instead of discovered at M6.

### 6.2 Fuzzing

`fuzz/` holds the fuzz targets, built with `cargo-fuzz` and libFuzzer. Each target feeds arbitrary input to one entry point of `ravm-format` or `ravm-core` and fails on a panic, on a hang, or when a stated property does not hold:

| Target | Input is read as | Property, beyond "returns without panicking" |
|---|---|---|
| `rtf_decode` | An RTF document, in each context | A document that decodes encodes back to the same bytes |
| `rtf_arena` | One byte that chooses a slice size and how full the atom table is, then an RTF document, in each context | The arena decoder of `ravm-core`, run in slices, accepts and rejects what the one-call decoder does, with the same error; an accepted term encodes from the arena to the same bytes; a rejected document leaves no words in the arena and no atoms in the table |
| `module_decode` | A module file | An accepted module is rebuilt byte for byte from its tables, and from its disassembly |
| `code_validate` | One function body and its handler table, inside a fixed module | An accepted body survives disassembly; the validator copes with unchecked handler bounds |
| `rasm_assemble` | RASM text | An assembled module decodes again and survives disassembly |
| `shard_run` | Four bytes that choose a shard's configuration, a count, that many events of two bytes, then a module file | The exported functions of an accepted module run as actors under the events (spawn, send, kill, collect, name, time, a batch of another shard with records of every kind, an answer to what the shard holds for that one, a second release declared and an actor asked to go there, run). After every event and every slice the shard agrees with itself (`Shard::check`) and its store holds it (`Shard::check_stored`), no actor ends with a fault of the runtime, and a second replay of the same log, by a shard without a store, gives the same actors beginning and ending and the same reductions in every slice. A third replay loses the shard's memory after half of the events and goes on with a shard that recovers from the same store, under the same checks |
| `interp_run` | Three bytes that choose a slice size, a memory limit and whether to collect, then a module file | Every function of an accepted module, given small integers as arguments, runs without a runtime fault and inside its memory limit. Run in one piece and in slices with collections it ends the same way; a result term is compared by a bounded digest (its first 4,096 parts, 64 bytes of each binary), and runs that need more than 20,000 reductions are not compared |
| `batch_deliver` | One byte that chooses a shard's slice and whether it has a store, then a batch of another shard (contract 08 §5) | What the decoder reads is read the same when it is written again. What is written again and still fits a batch has the same positions. A shard with three actors that takes the batch applies it under its checks (`Shard::check`, `Shard::check_stored`), whatever its records say and whomever they name; given the same batch again it holds what it held, since every record is at or below the mark; and no actor runs again; and over a store, the shard that is built again from the rows takes it too |
| `continuation_restore` | One byte that chooses a slice size, then a continuation (contract 06 §4.2) for the program `crates/ravm-core/tests/continuation.rasm` | The decoder ends with a process or an error however its work is cut; what it accepts, the encoder writes again byte for byte |

Run one locally, from `fuzz/`:

```sh
mkdir -p corpus/rtf_decode
cargo +nightly fuzz run rtf_decode corpus/rtf_decode seeds/rtf_decode -- -max_total_time=60
```

Without `-max_total_time` a run continues until it finds a failure or is interrupted.

`fuzz/seeds/` is committed: a few valid inputs per target to start from. The seeds of `interp_run` are the modules of the semantic suite (`crates/ravm-core/tests/suite/`); after changing the suite, write them again with `RAVM_WRITE_SEEDS=$PWD/fuzz/seeds/interp_run cargo test -p ravm-core --test semantic -- --ignored`. The seeds of `shard_run` are the world of the simulation and the actors of the suite, each under a short log, under one that loses shards and under one that asks actors to go to another release: `RAVM_WRITE_SEEDS=$PWD/fuzz/seeds/shard_run cargo test -p ravm-core --test simulation -- --ignored`. The seeds of `continuation_restore` are continuations of a durable actor of `tests/continuation.rs`, which fails when they are not current: `cargo test -p ravm-core --test continuation -- --ignored` writes them again. The seeds of `batch_deliver` are batches of the simulation of several shards, one for each sequence of kinds of record: `RAVM_WRITE_SEEDS=$PWD/fuzz/seeds/batch_deliver cargo test -p ravm-core --test network -- --ignored`, after a change to the records of contract 08 or to the world of `tests/common/net.rs`. `fuzz/corpus/` (what the fuzzer has learned) and `fuzz/artifacts/` (failing inputs) are not.

`fuzz.yml` runs every target for **300 seconds each night**, starting from the corpus the previous night saved. A failure uploads the failing input as an artefact; the fix goes in with that input turned into a unit test. The workflow also runs for 30 seconds per target on a pull request that changes `fuzz/` or the workflow itself, to show that the targets still build. It is not a required check.

"The fuzzer runs clean for a fixed period" in a milestone's exit criteria means: every target, 300 seconds, no failure.

### 6.3 Simulation, benchmarks, and what later milestones add

**Deterministic simulation** (since M3; specification §9.7). A seed gives a shard configuration and an event log: spawns, messages, kills, requests to collect, names, time, and runs of shard slices, over a world of some twenty kinds of actor (`crates/ravm-core/tests/common/sim.rs`). Since M8 two logs of three end with actors that call the host (contract 09): they read the clock, draw random bytes and write to the log, through a host whose bytes follow from a seed (`ravm_core::host::Seeded`), and what they draw is no part of what they come to, so a commit sequence does not depend on it. One log of four also has actors that ask the host for an object and run a statement (contract 09 §3.4), durable where the log's actors are, and events for what a host does with a request: it says that it makes one, and gives a result. A request the host was given and one it is told to drop are part of the commit sequence. The log `sim::requests()` is made of these for the tests that lose a shard at every write: requests that are answered, time out, are begun and left, and end with their actor. The configuration is drawn so that faults happen: slices of one reduction, turns that reach their ceiling, mailboxes that fill, memory that runs out. Replaying a log gives its **commit sequence**: every actor that began or ended and how, every actor slice with its reductions, and what each event came to. After every event and every slice the replay checks that the shard agrees with itself. Since M5 the shard of a replay runs over the store that holds everything in memory, and after every event and every slice what the store holds is compared with the shard, row by row (`Shard::check_stored`; contract 06 §3). Over a store the shard also drops durable actors that wait from its memory and loads them when they are needed (contract 06 §8): how many it keeps and after how long it drops one follow the seed and are not drawn, since nothing of it may be seen, so the replay without a store, which drops none, must give the same commit sequence. A seed has a second log, the same with two in five of its spawns made durable (`sim::generate_durable`); the first is as it was before there were stores, so its commit sequence is too.

- `cargo test -p ravm-core --test simulation` replays 60 logs twice and compares, kills a turn after each of its actor slices of one reduction (so between any two of its instructions) and aborts it at each ceiling from 40 to 699 reductions, and checks each time that it left nothing, and runs programs whose result does not depend on the schedule under any slices and collections. It replays each log with durable actors also by a shard without a store, which must give the same commit sequence and the same continuation of every durable actor, and lets the store fail at one write after another, which must leave it as its last transaction did. It ends a shard's life after each event of a log and activates it again over its store, and no serial of the first life may be issued in the second. It ends the life of a shard with durable actors at points of its log and recovers it twice from the same rows: after every piece of the recovery the store must hold the shard, without lost actors the rows must be as they were, and both lives must give the same commit sequence for the rest of the log. It is part of `cargo test --workspace` and of `cargo wasm-test`.
- `cargo run --release -p ravm-core --example simulate -- FIRST COUNT [EVERY]` prints one line per seed: the seed, a digest of its commit sequence and the sequence's length, and the same two of its log with durable actors. The output is the same on every platform. It replays each log over a store and without one, and ends at a seed whose two commit sequences differ. Then come the losses of a shard, below: the digest and the length of the commit sequence of the log with losses and how many shards it lost, and the digest of the second lives of a shard lost after every commit and how many there were, for one seed in `EVERY` (every seed without it). Last come the plans of several shards, below: the digest and the length of the commit sequences of the seed's tied plan for two shards and for five, and of its wild plan for three, for one seed in `EVERY` as well.
- The job **Simulation** in `ci.yml` runs that program natively and in Wasm and compares the two outputs byte for byte: 2,000 seeds on every pull request, and each night 100,000 seeds that no earlier night had, of which one in 25 has its shard lost after every commit. A night is ten jobs side by side, "Simulation (0)" to "(9)", each with 10,000 seeds of its own and 2,000 through the boundary: natively the 100,000 take an hour and a half and in Wasm two, and as one job no night came to compare the two (#196). A part took 19 to 33 minutes when a night was tried, and has an hour. `gh workflow run ci.yml -f night=true` runs a night by hand on `main`, with the seeds of night 0; on another branch the input does nothing, since a night leaves out the jobs that are the required checks of a pull request. It is not a required check yet.
- **Through the boundary** (since M6; specification §12.4). `cargo run --release -p ravm-wasmtime --example boundary -- native FIRST COUNT` replays the logs with durable actors, and those with losses, as a host of contract 07 can give them, by the runtime without Wasm; with the file of the module in place of `native`, by the module in Wasmtime. A host has no Pid to give and cannot kill, collect or name an actor, so an event is turned into what the boundary has (`crates/ravm-wasmtime/tests/common/mod.rs`): a spawn on a Pid is a spawn of a stand-in actor that is that Pid, any other Pid is a number, and the three events a host cannot make are `ravm_status`, `ravm_persist` and `ravm_whereis`. Since M8 every instance is given the resources of the world before it is opened (`ravm_resources`), an actor that is started with resources is a `ravm_start`, and the two events of the host of a request are `ravm_begun` and `ravm_result` of one of the requests `ravm_take` gave that instance: a result for a request that is made once at most is given only after `ravm_begun` and a `ravm_persist` that left nothing open (contract 09 §9.4). The commit sequence is every result and output of the calls, what `ravm_take` gave after each, and for each instance how many reads and commits its imports saw with a digest of every transaction it gave, how many random bytes it was asked for and how many lines of the log it took. Since M7 it also replays the plans of several shards (above) with every shard an instance behind the boundary, and the batches and answers carried by the calls of contract 08 §10 (`tests/common/across.rs`): a tied plan of two shards and of five, and a wild one of three, for the seeds that lose the shard after every commit. A host has no Pid to give, and an actor learns of one of another shard in a message, so the first comes in a batch too, of a shard that is the replay's own (the **herald**): an actor that is to be started on a Pid is a stand-in that waits for a message, and the herald sends it what it was to be started on, and gives its records again to an instance that was lost with them. A host cannot kill an actor, so a prey is sent what it ends with. What `ravm-core` holds of the channels is not held again here; the two sides are compared, and the `gather` of a tied plan still ends the run when it is sent what is not the next. The job **Simulation** runs both and compares the outputs: 2,000 seeds on a pull request, 20,000 each night.

**The loss of a shard at every step of a commit** (since M5; contract 06 §6.4, §7.4; the exit criterion of M5). A replay **with lives** goes on after its shard is lost: the process is lost between two events, or the store fails at a write and the shard stops, and the next shard is activated over what was committed and recovers, under the same checks. A seed has a third log, that with durable actors and such faults after some of its events (`sim::generate_crashing`). After a loss the events of such a log are about the actors there are then, since a later life issues serials far above those a log names (06 §6.3). What a loss leaves is the shard as of its last committed transaction (06 §7.4). Three things are held against that:

1. **The checks of the replay, in every life**: after every event and every slice of a shard that recovered, the shard agrees with itself and its store holds it, as in the first life. A state from which a shard cannot go on fails here.
2. **Wherever between two commits a shard is lost, the rows it leaves, the run that follows and the rows at its end are the same.** A host that gives again what was not committed (`sim::drive`) makes the runs comparable, and `sim::sweep` loses a shard at one write after another and holds the losses against each other. This is true of any shard over a store whose transactions are whole and whose recovery is the same each time; it is what catches a store that keeps half a transaction, and it does not by itself say that a shard commits in the right place.
3. **What durable actors come to does not depend on where a shard was lost.** A turn done twice or left out changes a sum, a count or a number of answers.

A loss is at an operation that writes: a read that fails stops a shard too (06 §9.1), and is not injected yet.

- `cargo test -p ravm-core --test crash` loses the shard of three logs at every one of their writes, the commits among them, and at each commit also as it returns, which must leave the rows of a loss after it; loses a second shard at every write of its activation and its recovery; and runs durable actors whose ends say whether a turn was done twice or left out (a sum over spawned actors, a count of timeouts, messages there and back) with the shard lost at each write, and lost again at some of those that follow: what they come to is what they come to without a loss. A store that commits in the middle of a transaction, put in the place of the right one, is caught. And a replay in which every actor is loaded after each step gives the commits of the one in which an actor is loaded when it is needed: a recovery loads none that has nothing to do (contract 06 §7.3), and when an actor is loaded can be seen by nobody. It is part of `cargo wasm-test`, apart from the store that commits in the wrong place: what catches it is a panic of the replay, which is caught natively only.
- `cargo test -p ravm-host --test simulation` does it over the SQLite file: the logs with losses give the commit sequences and leave the rows they do over memory, a shard lost at a write leaves in the file what it leaves in memory, and a process that is killed while a transaction is open (the test starts itself again as the process to kill) leaves nothing of it. The transactions of these logs are small, so what was not committed has mostly not reached the file when the process dies: SQLite's own recovery from a journal is not what this tries.
- `simulate` replays the log with losses of every seed, and loses the shard of the log with durable actors after every event that committed something, each time with a second shard that recovers and takes the events that were still to come: every other time while it recovers.
- The fuzz target `shard_run` loses shards and lets the store fail where its input says.

**Several shards and the network between them** (since M7; contract 08; the exit criterion of M7, specification §15). A seed gives a **plan** (`crates/ravm-core/tests/common/net.rs`): what is done to each of several shards, each a replay with lives over a store of its own, and what the network does with their batches and answers. A batch is asked of its sender and is under way; one that is under way is carried, also after a later one and more than once, or lost; the answer to it is under way in the same manner, and is given, given twice or lost. The network between two shards is cut for a time, some forty of its steps, in which every batch and answer that is carried between them is lost, and is mended (issue #169): what is sent meanwhile waits in its channel, and what was made in the cut arrives after it. That a channel at its limit ends its senders is held by the tests of the limit (`tests/channels.rs`, `tests/far.rs`), not by the cut. A plan is replayed in Durable Objects too, each shard an object, from the tape of its calls (`transcript -- plan`, `npm run plans`; `ravm/platform.md` §27). A shard is lost between two steps or at a write while batches for it are under way. The network is a host as contract 08 has one: it lets no answer out that the shard has not committed. Three things are held:

1. **The checks of each replay**, after every step of every shard, in every life.
2. **What a host can see of a channel**, after every step: a batch is in the order of its positions, begins above what its sender was answered, leaves out nothing an earlier batch of the same life held, and a position says the same record whenever it is shown; the mark a receiver answers never goes back and is nothing it was not given; a sender that was given an answer holds no row of `outbox` at or below it; and when everything has come to rest no shard holds a record or a row for another.
3. **What was applied, and how often**, which only an actor can say. A **tied** plan has a world of its own, whose actors count what reaches them. A `gather` takes the numbers of one `feed` and ends at one that is not the next, which is a message applied twice, left out or out of order; at the end it says how many it took, which is all of them when its feed was durable, or was volatile in a shard that was never lost. A `hunter` or a `watcher` says how many `'EXIT'` or `'DOWN'` it was sent: one when its prey is gone at the end (one or two when it linked or monitored twice), none while it is there. A prey that a `sniper` whose turn committed sent an exit signal is gone. Of the actors of a pair or a hunt, either may be durable or volatile and in any shard, the same one too.

A **wild** plan has the world of the simulation of one shard, with Pids of every shard among the arguments and the limits of a channel drawn so that turns end with `outbox_full`: nothing is known of what its actors come to, and the first two are what holds.

- `cargo test -p ravm-core --test network` replays 60 seeds of four kinds of plan twice and compares, and counts what the plans did, so that a network that lost nothing or actors that were never asked would fail it.
- `simulate` replays three plans of every seed (of one in 25 each night), and CI compares the native and the Wasm run with the rest of its output.
- Six faults were planted by hand in `shard.rs` when this was written, and each was found by a seed of that test: a record at the mark applied again, and a mark that never moves (a `gather` was sent what was not the next); positions that do not carry the incarnation, and a number given twice (`Shard::check`); the row of the mark left when the answer comes, and no row deleted at all (`Shard::check_stored`).

What it does not cover: more than one batch under way to one shard at a time as a host with several stubs would give them (the shard takes one, and the plan holds the others); and a name that is registered in another shard.

**Fault injection over supervision trees** (since M4; specification §15). The same replay runs over the standard library (`crates/ravm-std/tests/common/tree.rs`). A seed gives a tree, with every strategy and restart type and supervisors under supervisors, and rounds of faults: actors killed from outside, servers told to fail or to stop, the tree told to shut down, between any two shard slices. After each round the shard is run until nothing is left to do, the tree is asked what it is, and three rules are checked: the tree is one its specifications allow (a `permanent` child has an actor, a `transient` one has one or rests, a `temporary` one has one or has left, all in their order) or it is gone; the actors of the shard are those of the tree and no other; no actor is two children. The rules hold at rest, and do not say whom a fault should have started again: that is asked of one fault at a time.

- `cargo test -p ravm-std --test supervision` runs 400 seeds; does each of four faults to each child of a tree, under each strategy, and compares who has a new actor with what `library-conventions.md` §5.3 says; and for each strategy kills each actor there is after every number of shard slices of a tree's start, of a restart and of a shutdown. Whether a supervisor is right to give up, and how it stops its children, is in the cases of `tests/suite/supervisor.rasm`.
- `cargo run --release -p ravm-std --example supervise -- FIRST COUNT` prints the digest of each seed's commit sequence, and ends with a panic that names the seed if a rule is broken; and the same of the seed's run with lives, with how many trees were lost. The job **Simulation** runs it natively and in Wasm with the seeds of the simulation and compares the outputs.
- A seed's run **with lives** (since M5; `tree::run_lives`) has two in five of the tree's servers as durable actors, a shard that drops actors that wait from its memory, and among the faults the loss of the process and a store that fails. The library's supervisors are volatile, so a loss takes the tree with it, and a fourth rule holds: a tree that is lost leaves nothing. Every durable child ends with the supervisor it was linked with (contract 06 §7.2), and when the shard has recovered no actor is left. The tree is then started again and the three rules hold of it. `cargo test -p ravm-std --test supervision` runs 400 such seeds.

Messages duplicated, lost and reordered between shards are in the simulation since M7, above; what it does not have yet is said there.

`crates/ravm-core/benches/vm.rs` measures the interpreter with Criterion on eight workloads, one per kind of work, and since M3 a shard on four more: sending, spawning, turns that only commit, and a ring of a thousand actors (`benches/workloads/actors.rs`; the first two are the examples of `crates/ravm-core/examples/actors/`, which `tests/examples.rs` runs). Since M4 it measures the standard library on three more, which are its examples (`crates/ravm-std/examples/`, run by that crate's `tests/examples.rs`): calls of a server, a supervisor that starts a child again, and a pool of tasks; for them `ravm-core` has `ravm-std` among its development dependencies. Run it with `cargo bench -p ravm-core`. The same workloads, timed by a plain clock so that they also run in Wasm, give the cost of a reduction: `cargo run --release -p ravm-core --example calibrate`, with `--target wasm32-wasip1` for Wasm. The same program measures how long an actor waits while others never yield, and what an exit costs that many are told of. The results and what follows from them are in `ravm/calibration.md`.

Since M5 the benchmarks measure persistence on six workloads (`benches/workloads/durable.rs`): a message to a durable actor that is committed, with little and with much held, and to a volatile one; a shard activated over a thousand durable actors; those actors dropped from memory; and loaded again. Their programs are the examples of durable actors, `crates/ravm-host/examples/durable_counter.rasm` and `idle_actors.rasm`, which that crate's `tests/examples.rs` runs over both stores. `ravm-core` measures them over the store in memory, as the group `durable` of its benchmark and by `calibrate -- durable`, which runs in Wasm too. `ravm-host` includes the same file and measures them over the SQLite file: `cargo bench -p ravm-host` (the benchmark `store`, with commits that are not synced, so that it measures the shard and the engine and not the runner's disk) and `cargo run --release -p ravm-host --example persist`, which measures with and without the sync and gives the numbers of `ravm/calibration.md` §11. Since M6 the same workloads are measured in a Durable Object by `npm run measure` (`cloudflare/runtime/`, by hand; `ravm/platform.md` §22, `ravm/calibration.md` §12), with their inputs from `transcript -- measure` of `ravm-wasmtime`, which includes that file too.

`bench.yml` runs the benchmarks every night on `main` and keeps the Criterion report as an artefact. Started by hand on another branch, it measures `main` first in the same job and fails if a benchmark is slower by more than a threshold (30% unless another is given): shared runners differ too much from each other to compare one night with the next. It runs the benchmarks of both crates. On a pull request that changes the benchmarks, the examples they measure or the workflow it only builds them. It is not a required check.

| Workflow | Trigger | Content | From |
|---|---|---|---|
| Wasm size job in `ci.yml` | Every pull request | Compressed size of the runtime artefact against a budget | M6 |
| Coverage | Every pull request | `cargo-llvm-cov`, reported, not gating | Later |

### 6.4 GitHub repository settings (applied 14 December 2026)

| Setting | Value |
|---|---|
| Ruleset "Protect main" | Pull request required (no approval, since there is one maintainer); all four CI jobs must pass on an up-to-date branch; linear history; no force-push; no deletion |
| Merging | Squash only; auto-merge allowed; branch deleted after merge |
| Dependabot | Version updates (weekly), alerts, security-fix pull requests. It cannot read the Cargo workspace of `timeseries/`, which has a crate of the root workspace: its versions are raised by hand, in `timeseries/Cargo.toml` and with `cargo update` there; its CI audits the lock file |
| Secret scanning | On, with push protection |
| CodeQL | Default setup, languages `rust` and `actions` |
| Private vulnerability reporting | On; see `SECURITY.md` |
| Milestones | `RAVM M0`–`RAVM M9` and `RAVM M6a`, matching the RAVM specification; other components use their own prefix |
| Templates | Pull request checklist; issue forms for task, bug and design decision |

Workflow: branch → pull request → CI green → squash-merge (auto-merge can be set when opening the PR).

Secret scanning and CodeQL are free because the repository is public. If it becomes private again they need GitHub Advanced Security, which GitHub Pro does not include; the rest stays available under Pro.

Still to do: pin third-party actions to commit hashes (Dependabot keeps them current).

### 6.5 Planted faults (the mutation run)

The checks above say that the code does what the tests ask. They do not say which mistakes would pass unseen. The mutation run measures that: `cargo-mutants` changes the code in one place (a function's body replaced by a value of its type, an operator by another, a comparison by its neighbour), builds the tests and runs them. A fault that a test notices is **caught**. One that no test notices **survives**, and is either a missing test or code whose change nobody can see. A fault that does not compile is not counted, and one whose tests do not end is a **timeout**, which is noticed too. The idea is from the research on Rattle (`ravm/rattle-research.md`), whose authors plant known faults in a copy of their checker.

`cargo-mutants` was chosen because it needs nothing of the code: no dependency, no attribute, no nightly compiler. It is installed on the machine that runs it (§2) and no crate names it.

**What is examined** is in `.cargo/mutants.toml`: the shard and its stores (`shard.rs`, `store.rs` and `pending.rs` of `ravm-core`), the decoders and the validator (`instr.rs`, `module.rs`, `rtf.rs`, `term.rs`, `validate.rs` and `wire.rs` of `ravm-format`), and what is behind the boundary (`runtime.rs` and `host.rs` of `ravm-cf`). A fault is held against the tests of its own crate only, so a fault of the shard that only the standard library's tests would notice counts as surviving.

**The profile `mutants`** (root `Cargo.toml`) builds the tests optimized, so that the simulations take seconds, with `debug-assertions` and `overflow-checks` on: the replay's checks and the overflow of an integer are among what catches a fault.

**How to run it**, one crate at a time, from the root:

```sh
mkdir -p ~/.cache/cargo-mutants-tmp
TMPDIR=$HOME/.cache/cargo-mutants-tmp systemd-run --user --scope \
    -p MemoryMax=16G -p MemorySwapMax=0 -p OOMPolicy=continue -- \
    cargo mutants -p ravm-core -o mutants.out-core -j 3 --timeout 300
```

and the same with `-p ravm-format -o mutants.out-format` and `-p ravm-cf -o mutants.out-cf`, which need no `--timeout`: their tests take seconds. Each crate has a directory of its own, since a run into a directory replaces what the run before it left there. The result is in `mutants.out-core/mutants.out/`: `missed.txt` is the faults that survive, `timeout.txt` those whose tests did not end, and `diff/` what each one changed. `--iterate` leaves out the faults that an earlier run into the same directory caught, which is how a test that was added is tried. The directories `mutants.out*/` are not kept in git.

**The memory limit is not optional.** Some faults make a decoder read without going forward (`Reader::u8` giving a constant, for one), and its test then asks for memory without end: one test process took 55 GB of memory and swap inside its timeout of 20 seconds, and the machine's out-of-memory guard ended the whole terminal session, four times, before the run was put under a limit. `systemd-run --scope` gives the run a group of its own with at most `MemoryMax` and no swap, so the kernel ends the one test that grows, which counts as caught, and `OOMPolicy=continue` keeps `systemd` from stopping the run because of it. `MemoryMax` must be well below the memory the machine has, or the limit is never reached before the machine itself is out of memory: 16G is half of the 30 GB of the machine these runs were made on, and a percentage does as well (`MemoryMax=50%`). `TMPDIR` on a disk matters for the same reason: `cargo-mutants` copies the tree once for each job, without `target/`, and builds in each copy: that is a build of the crate and what it depends on for each job, and `/tmp` is memory on most machines.

**A timeout is not a catch until it is read.** Without `--timeout` the tool allows a test a multiple of what the tests of the unchanged code took, measured before the jobs run side by side. The tests of `ravm-core` take 40 seconds alone and over 100 with five jobs and other work on the machine, so in the first run half of the 100 timeouts were faults whose tests passed, slowly. Hence three jobs and 300 seconds, an idle machine, and a look at each fault in `timeout.txt`: it counts as noticed when it is seen why nothing ends under it.

**A fault in a check needs a test of the check.** `Shard::check` and `Shard::check_stored` are what the tests hold a shard against. A fault that makes one of them accept more passes every test of the shard, since the shard does not bring itself to a state they refuse. They are held against shards and rows broken by hand: the unit tests at the end of `shard.rs`, and `a_row_that_is_not_what_the_shard_holds_is_found` and its like in `tests/store.rs` and `tests/passive.rs`. A new clause of either check gets a line there.

**When it is run.** By hand, after a change that adds much to one of the files above and before a release; never as a check of a pull request, since a run of `ravm-core` takes hours. A fault that survives is read, and then one of three things is done: a test is added, a check is added to `Shard::check_stored` or `Shard::check`, or the fault is written down as harmless with the reason. The counts of the last run and every fault that was argued harmless are in `ravm/planted-faults.md`; a run that is made again writes that document again.

## 7. Continuous deployment (designed now, built at M6)

Nothing is deployed before M6, so there is no deploy workflow yet. The design:

| Environment | Trigger | Target | Gate |
|---|---|---|---|
| **Preview** | Pull request touching `crates/ravm-cf` or `cloudflare/` | A per-PR Worker and DO namespace | CI green |
| **Staging** | Merge to `main` | Staging Worker, staging D1 and R2 | CI green; then the conformance suite runs against the deployed shard |
| **Production** | A version tag | Production Worker | Manual approval; staging green for the same commit, and the whole remote suite ("Full suite") |

Pipeline steps: build the runtime with the `wasm-release` profile → check compressed size → apply D1 migrations → `wrangler deploy` → run the remote conformance and smoke suite → on failure, roll back to the previous Worker version. The Worker binds the class of the sandbox's Worker (`agentexes-sandbox`, `sandbox/worker/`), which is deployed by hand and must be there before a release: every environment binds that one Worker, and the remote suite makes and deletes sandboxes of its own in it (`sb-…`). The Worker has a Container (`cloudflare/runtime/container/`, specification §12.3), whose image `wrangler deploy` builds with Docker and pushes: the token of the pipeline has the permission to edit Containers for it, a release names the Container after its Worker, and the job that removes a preview deletes it. The Worker also binds the bucket of the sandbox's Worker (`FILES`), for the Containers that are given the files of a sandbox: every environment binds that one bucket, and the remote suite puts and deletes files of its own sandboxes in it.

As built (`.github/workflows/deploy.yml`, `cloudflare/runtime/scripts/release.mjs`, `npm run release -- NAME`): a pull request deploys `ravm-runtime-pr-N` and its job for a close deletes it. The suite is run without the parts the change does not call for (`scripts/light.mjs`, `--without=` of a release and of `remote.mjs`; `platform.md` §32): a preview has the conformance run and the channels, which write nine of ten of the suite's rows, only for a change to what they hold, and staging has no suite for a merge that changed nothing of the runtime. A preview is held against the last commit of its branch whose preview passed, when there is one, and not against `main` again; it runs a sample of the cases of the conformance run (`--sample=`), which staging runs in full; and staging runs that alone for a merge whose tree the preview of its pull request passed. A pull request has two previews by itself (the job `preview-limit`): a push after them has none, unless the label `preview` is put on, which asks for one (and for no other by staying there: it is taken off and put on again), and staging then runs, beside the conformance run, what the paths since the last preview that passed call for (`--later=` of `scripts/light.mjs`). The label `full-suite` on a pull request has every push previewed, with the whole suite. The label `no-preview` has none, for a change that staging is to try alone. A version is released from a commit for which the whole suite passed on the staging Worker: the workflow run by hand on `main` (`gh workflow run deploy.yml --ref main`) is that, its check is "Full suite", and the job of a version tag looks for it beside "Staging". A pull request of Dependabot has neither a preview nor its removal: its runs are given no secrets, and the staging run after its merge tries what it changed. Then a merge to `main` deploys `ravm-runtime-staging` under the check run "Staging"; a version tag deploys `ravm-runtime` when that check passed for the same commit, and is on `main`. The workflow builds the module before each release (a local release needs `npm run module` first), and every release checks its compressed size (at most 300,000 bytes; 250,000 until the host calls of M8), finds the D1 database of the Worker's registry by its name or makes it (`ravm-registry` for `ravm-runtime`, and with the same ending for the others: `-staging`, `-pr-N`), and in the same way the database a resource of kind `d1` may name (`ravm-data`, the binding `DATA`; contract 09 §2.1), which has no migrations and which the job for a close deletes with the other, applies the migrations of `cloudflare/runtime/migrations/` it does not have, deploys with a configuration written for the release (the repository's, with the Worker's name and that database, in a file git ignores), sets `RUNTIME_TOKEN` as the Worker's secret, waits until the new address answers, writes `cloudflare/runtime/deployment.json` to the registry, with its resources and entries (contract 09 §2), and gives its shards their resources and their modules and opens them (`npm run bootstrap`; the shards, resources and entries of the file that are for a test, and a slot table that gives a slot to another shard, are written for a preview and staging only; such a table fails a release of production, where it is written by hand first, `ravm/platform.md` §25), runs the gateway check (`npm run gateway`) and the check of the registry (`npm run registry`, which for a preview and staging also moves a slot to another shard and back) against the new address, and rolls back to the version that served before when a step after the deploy fails. A preview and staging are released with `--suite`, which runs the remote suite after the check (`npm run remote`: the conformance suites and the examples of durable actors, the checks of a store, and logs of the simulation, each held against the runtime without Wasm, then eight clients at once through the gateway, also with the shard lost and a deploy in the middle, then names found in the shard of their slot and in no other (`ravm/platform.md` §25), then root actors without a name placed on the fullest shard that has room (`ravm/platform.md` §26), then three shards that send to each other with the calls between them made to fail and their objects ended (`ravm/platform.md` §23), then actors that ask the host for objects, statements and requests, with the object ended at every step of a request (`ravm/platform.md` §28), and then the losses of a shard, among them a deploy of the same Worker in the middle, after each of which a counter must stand at its last commit; `ravm/platform.md` §19 to §21; some ten minutes) and rolls back on its failure too. Production is not: its gate is that suite on staging for the same commit. The job that removes a preview deletes its two databases after its Worker. Not built yet: the check of the stored form in rule 1 below.

**A migration only adds.** The roll back takes the Worker back to the version before and leaves the schema, and after any deploy two versions of the Worker serve for minutes (rule 3 below): so the version before must read and write a database that has the new migration. A migration that adds a table, a column with a default or an index is that. One that takes something away is a release of its own, made when no version that may serve uses what it takes; its file says so in its first line (`-- takes away: …`), and a release refuses a migration with `DROP`, `RENAME`, `DELETE` or `UPDATE` that does not. Nothing takes a migration back: a schema that is wrong is put right by another migration.

Secrets, stored as GitHub environment secrets and never in the repository: `CLOUDFLARE_API_TOKEN` (scoped to Workers, D1, R2 and Containers for this account: a release lists, makes and migrates a database and pushes the image of the Container, and the teardown of a preview deletes its databases and its Container), `CLOUDFLARE_ACCOUNT_ID`, and `RUNTIME_TOKEN`, the bearer token of the runtime's door, which the release sets as the Worker's secret and the gateway check sends. The three environments `preview`, `staging` and `production` each hold all three. The preview's teardown deletes its Worker through the API, so it needs no KV access. A deploy that only replaces the Worker to lose its objects, as the remote suite makes two, leaves the Container as it is (`--containers-rollout=none`).

Two rules specific to RAVM:

1. **A runtime release states which continuation format versions it can read.** The deploy fails if staging holds actors in a format the new build cannot read.
2. **The pipeline releases the actor code of `cloudflare/runtime/deployment.json` and no other.** Its bootstrap writes those modules to the registry as the release of the deployment, the next one when they are other than before, and gives it to every shard; a shard it does not reach comes to it by itself (specification §11; `ravm/platform.md` §35). That is what a deployment needs to take its first request, which for now is the examples the checks run. Other actor code is uploaded to R2 (`POST /modules`) and registered through the admin API: `POST /releases` with the identities of the modules, and `POST /shard/NAME/release` to give a shard one (`ravm/platform.md` §34). **A roll back does not take the release of the deployment back**: the shards keep it. So a module of `deployment.json` that needs something new of the runtime (an instruction, a host function) is added in a release after the one that brought the runtime, as rule 3 has it for what is stored, and not while objects of the runtime before still run, which is about five minutes after its deploy (rule 3): a busy shard of that runtime refuses the module, the bootstrap fails with it, and the release is rolled back with the registry already on the new release; a shard that holds a module its runtime does not take is not activated until the Worker is rolled forward.
3. **Two releases of the runtime run at the same time after a deploy**: Durable Objects that are busy keep the old one for about five minutes (`ravm/platform.md` §9.2). A release reads what the one before it stores and sends; the roll back of the pipeline above is a deploy too, and is possible only while the release before reads what the new one stored. So a release stores nothing the one before it cannot read until the remote suite has passed and the release is kept: a new stored form is turned on afterwards, by the level of the deployment and not by a deploy (§7.2).

### 7.1 Platform validation (step M6a)

The 12 platform facts that were not confirmed (specification §18) were tested on Cloudflare before the DO adapter is built, with a small experiments Worker in `cloudflare/experiments/`: TypeScript, one Durable Object class over SQLite, one experiment for each request. It is deployed by hand with `wrangler` and answers only a request that carries the deployment's token; it is outside the Cargo workspace, and no check of a pull request deploys it or needs an account. Its tools are `wrangler` and `typescript`, development dependencies of that folder alone (`package.json`, with a lock file; Dependabot does not update them: the Worker is a tool for M6a that is run by hand, and its updates are not worth the runs of CI they cost), which no crate sees. How it is run, the form of a result and what was found are in `ravm/platform.md`; the results are written into the specification and the contracts, and M6a is done.

### 7.2 The upgrade of the runtime

The rule is contract 10 §6: a build reads every form up to its newest level and writes those of the level its deployment is at. The level of a deployment is in its registry (the table `levels`; 1 without a row), and a build says its levels itself (`ravm_levels`; `npm run levels` prints them for the module that is built, with the build, the first bytes of the SHA-256 of the module). Nearly every release brings no level, and for it the procedure is the first step alone.

| Step | What is done | By | Rollback |
|---|---|---|---|
| **1. Deploy** | The build is deployed with the deployment at its level. Before the deploy a release asks the module for its levels and the registry for the level, and deploys nothing if the build cannot run at it; after it, it tells the registry the build (`POST /level` with `build`, `oldest`, `newest`), which is when the versions of the deployment changed | `npm run release`, which the pipeline runs | A deploy of the build before, as any: both write the same forms. The pipeline's own roll back of a failed release is this |
| **2. Wait** | Until no shard runs the build before: 15 minutes from the deploy (**Proposed**; `wait_ms` of the note, for a test), and no shard that said its build since then saying another. `GET /level` shows the level, the deploys and what each shard last said | | As step 1 |
| **3. Keep** | `POST /level` with `{"build", "keep": true}`. Refused before step 2 holds, for a build that is not the one deployed last, and by a Worker that serves another build: a release that was rolled back leaves its build noted and not served, and the same build noted again before it is kept starts the time of step 2 anew | By hand, the key of the deployment | **None from here.** A build that does not run to the newest level of the build that is kept is refused by the registry and by a release before it deploys, though the level is still the old one |
| **4. Turn on** | `POST /level` with `{"level": N}`: the next level, which the build that is kept runs at. Refused when the build is not kept, when a shard that reported since the deploy cannot run at it, for a level that is not the next, and for a lower one | By hand | **None.** A build that cannot run at the level is refused by the registry (`POST /level` answers 409) and by a release before it deploys ("the build cannot run at the level of the deployment: nothing is deployed"). What is wrong with the new build is put right by another build of the same levels |
| **5. The shards follow** | Each shard is told the level with the next request of the gateway or batch of a shard, ends its instance when it is settled, and is opened at the level. It costs a shard its memory and its volatile actors, once. A shard that is asked nothing stays at its level and writes what every build reads | By itself | |

- **A release that brings a level is rehearsed first** (contract 10 §6.5): `npm run upgrade` in `cloudflare/runtime/` does the steps with a build that has a level of its own (the feature `rehearsal` of `ravm-core`, which no release has: `npm run module -- --rehearsal`), under the clients of `npm run clients` and with the objects of the shards ended in the middle of each, rolls back after step 1, and holds every refusal of the table. Without `RUNTIME_WORKER` it runs against a Worker of its own under `wrangler dev`, over a state of its own; the workflow "Rehearsal" (`.github/workflows/rehearsal.yml`, by hand) releases `ravm-runtime-rehearsal`, rehearses on it (`npm run release -- NAME --rehearsal`), and removes it with its databases and its Containers. **A deployment that was raised for a rehearsal is not kept**: its level does not go back.
- **A roll back after step 4 is not made, and a roll back of the pipeline cannot be one**: a release that fails its checks is rolled back before its build is kept, since keeping is by hand and after the suite.
- CI runs the tests of the shard and of the boundary with the level of the rehearsal too (`cargo test -p ravm-core -p ravm-cf --features ravm-core/rehearsal,ravm-cf/rehearsal`): a shard at the first level writes nothing of a later one, and a store that was committed at a level is not opened below it.

## 8. Code review with CodeRabbit

CodeRabbit (Essentials plan) reviews every change twice: locally before the pull request, and on GitHub after it.

| Where | How | Configured by |
|---|---|---|
| Local, by Claude Code | `coderabbit review --agent --base main -c CLAUDE.md`, or the `/coderabbit:code-review` command from the `coderabbit` Claude Code plugin | `CLAUDE.md` |
| Local, by hand | `coderabbit review --base main` | — |
| GitHub pull request | Automatic once, when a non-draft PR to `main` is opened (`incremental_review: false`); a later push is not reviewed until `@coderabbitai review` is commented, so the fixes of a review round are pushed together, as one push, and the review asked for once. Drafts are not reviewed; if no review starts when a draft is marked ready, comment `@coderabbitai review` | `.coderabbit.yaml` |

Repository configuration:

| File | Content |
|---|---|
| `.coderabbit.yaml` | Schema V3; assertive profile; guidelines read from `CLAUDE.md` and this document; Clippy, actionlint, zizmor, gitleaks, OSV-Scanner, markdownlint and yamllint enabled |
| `.coderabbit/instructions/*.md` | Review rules per path: core crates, host and adapters, docs, CI |
| `.coderabbit/pre-merge-checks/*.md` | Warnings: specification kept in sync, dependency policy |

The CodeRabbit check is **not** a required status check: included reviews are limited per developer per rolling hour, and a rate-limited review must not block merging. Its findings are handled in the pull request conversation instead.

Machine setup: CodeRabbit CLI 0.9.9 in `~/.local/bin` (`coderabbit update` needs `TMPDIR` on the home filesystem on this machine, because `/tmp` is a separate mount); signed in as `lukmanha083`; Claude Code plugin `coderabbit@claude-plugins-official`.

## 9. Labels and releases

### 9.1 Labels

Every pull request carries a component label and a type label. They are applied automatically by `.github/workflows/labeler.yml` from `.github/labeler.yml`. Dependabot pull requests are labelled by Dependabot itself (`.github/dependabot.yml`), and a pull request from a fork is labelled by running the workflow by hand, again after each push that changes which paths it touches: `gh workflow run labeler.yml -f pr=<number>`. A manual run adds path-based labels only; it removes nothing, and a fork's `feature`, `fix` or `chore` label is added by hand.

| Kind | Label | Applied when |
|---|---|---|
| Component | `ravm` | Changes under `crates/ravm-*`, `fuzz/`, `cloudflare/` or `docs/ravm/` |
| Component | `edge` | Changes under `edge/`, `crates/edge-*` or `docs/edge/`, or to `.github/workflows/edge.yml` |
| Component | `sandbox` | Changes under `sandbox/`, or to `.github/workflows/sandbox.yml` |
| Component | `memory` | Changes under `memory/`, or to `.github/workflows/memory.yml` |
| Component | `timeseries` | Changes under `timeseries/`, or to `.github/workflows/timeseries.yml` |
| Component | `repo` | Changes to `.github/`, CodeRabbit config, root files (including `Cargo.lock`), top-level docs |
| Type | `design` | Changes under `docs/` |
| Type | `ci` | Changes to workflows, labeler, release or Dependabot config |
| Type | `deps` | Changes to `Cargo.lock`, `fuzz/Cargo.lock` or a `package-lock.json` under `cloudflare/` or `memory/`; any Dependabot branch |
| Type | `feature` | Branch name starts with `feat/` |
| Type | `fix` | Branch name starts with `fix/` |
| Type | `chore` | Branch name starts with `chore/` |

For pull requests from this repository's own branches, labels are kept in step automatically: when a later push makes a rule stop matching, its label is removed. Labels not named in `.github/labeler.yml` are never touched. Code changes use a `feat/` or `fix/` branch, so every pull request gets a type label from either its branch name or its paths. A new component adds its own component label and a block in `.github/labeler.yml`. Issue labels `bug` and `adr` come from the issue forms.

### 9.2 Releases

| Rule | Detail |
|---|---|
| One release per finished milestone | Made when the milestone's exit criteria in the component's specification are met |
| Tag format | `<component>-v<version>`, for example `ravm-v0.1.0`. The prefix lets components release independently |
| RAVM versions | M1 → `ravm-v0.1.0`, M2 → `ravm-v0.2.0`, and so on. Fixes between milestones raise the patch number |
| M0 | Documents only: tagged `ravm-m0` as the design baseline, with no version number |
| `1.0.0` | Means the bytecode, module and term formats are frozen. Not before RAVM runs on Cloudflare (M6) |
| Release notes | Generated by GitHub from merged pull requests, grouped by type label (`.github/release.yml`) |
| Publishing | A git tag and a GitHub Release. Crates are not published to crates.io (`publish = false`) |

Releases so far:

| Tag | Date | Milestone | Content |
|---|---|---|---|
| `ravm-m0` | 14 December 2026 | RAVM M0 | The five contracts; no code |
| `ravm-v0.1.0` | 14 December 2026 | RAVM M1 | `ravm-format`: terms, RTF, module format, instruction table, code validator, RASM assembler and disassembler; fuzz targets |
| `ravm-v0.2.0` | 15 December 2026 | RAVM M2 | `ravm-core`: arena, term operations, interpreter for one process, copying collector; semantic suite, interpreter fuzz target, benchmarks and the reduction calibration |
| `ravm-v0.3.0` | 16 December 2026 | RAVM M3 | `ravm-core`: the shard, turns with commit and rollback, messages and both receive forms, timeouts, exits, links, monitors, names; the arena's RTF codec; deterministic simulation compared natively and in Wasm; actor examples, benchmarks and charges |
| `ravm-v0.4.0` | 17 December 2026 | RAVM M4 | `ravm-std`: the library's conventions; `lists`, `maps` and `binary`; `call` and `server`; `supervisor`; `task` and `timer`; the library suite, fault injection over supervision trees compared natively and in Wasm, examples, benchmarks and what the library costs |
| `ravm-v0.5.0` | 18 December 2026 | RAVM M5 | `ravm-core`: the store's trait and the store in memory, durable actors and their continuations, the commit of a turn, recovery, passivation and loading on demand; `ravm-host`: the store in a SQLite file and the native host; what every store must do; shards lost at every write of a transaction, in memory and over the file; examples, benchmarks and what persistence costs |
| `ravm-v0.6.0` | 23 December 2026 | RAVM M6 | `ravm-cf`: the runtime as a Wasm module and the boundary of contract 07; `ravm-wasmtime`: the host that runs the module in Wasmtime, held against the runtime without Wasm; `cloudflare/runtime/`: the Worker that runs a shard in a Durable Object over its SQLite, the pump, alarm timers, modules from R2, the gateway, and the release pipeline with previews, staging and the remote suite; conformance on three hosts, the losses of a shard, several clients at once, what a shard holds and costs in an object; the mutation run |
| `ravm-v0.7.0` | 25 December 2026 | RAVM M7 | `ravm-core`: channels between shards with messages, links, monitors, exit signals and exits as records applied once and in order, their limits, and a shard that is not reached; `ravm-cf` and `ravm-wasmtime`: the calls of the boundary for a batch; `cloudflare/runtime/`: the object carries its channels, the registry in D1 with its slot table, names found in the shard of their slot, root actors placed where there is room; the simulation of several shards with a network between them, natively, in Wasm and in Durable Objects; the cases across shards; what a channel carries and costs on Cloudflare |
| `ravm-v0.8.0` | 30 December 2026 | RAVM M8 | `ravm-core`: host calls through capabilities, immediate ones and requests that are an effect of a turn and answered by one reply, releases with actors of several side by side, `REBIND` and the `code_change` of a server, an actor that waits for a module, and releases taken away; `ravm-cf` and `ravm-wasmtime`: the calls of the boundary for resources, requests and releases; `cloudflare/runtime/`: the object as a host of fetch, R2, D1, a sandbox and a Container, the files of a sandbox handed to a Container, resources, entries and keys of a deployment, releases in the registry, a shard that follows the release of its deployment; the conformance cases of host calls and releases on three hosts, an upgrade under load with objects ended and a deploy in the middle, what a host call and an upgrade cost on Cloudflare |

To cut a release:

1. Check that every issue in the milestone is closed and that `main` is green.
2. In one pull request, set `version` in `[workspace.package]` to the new version, refresh the lock files (`Cargo.lock`, `fuzz/Cargo.lock`, and `timeseries/Cargo.lock` and `edge/firmware/Cargo.lock`, which have crates of the workspace too), and update the status lines: `README.md`, `CLAUDE.md`, `docs/README.md`, §1 and the table above in this file, and the roadmap in the component's specification.
3. After it is merged, create the release from `main`, naming the component's previous tag:

   ```
   gh release create ravm-v0.2.0 --title "RAVM 0.2.0 — sequential VM" --generate-notes --notes-start-tag ravm-v0.1.0
   ```

4. Close the milestone.

`--notes-start-tag` makes the notes cover only what changed since the previous release. Notes include pull requests from every component merged in that range; the component labels show which is which.
