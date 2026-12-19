# agentexes — project guide

agentexes is a monorepo; `docs/README.md` maps its components. The only active component is RAVM, a BEAM-inspired actor VM in Rust, targeting Cloudflare Durable Objects through Wasm. Its design is in `docs/ravm/specification.md` and `docs/ravm/contracts/`; tooling and policies for the whole repository are in `docs/engineering_setup.md`. These are the source of truth: code follows them, or the same change updates them.

State: milestones M0 (contracts), M1 (bytecode toolchain, all of it in `ravm-format`), M2 (the sequential VM) and M3 (actors and the scheduler, both in `ravm-core`), M4 (the standard library, in `ravm-std`) and M5 (persistence, in `ravm-core` and `ravm-host`) are done; the latest release is `ravm-v0.5.0`. M6a (platform validation) is done too, without a release: the twelve platform facts of specification §18 are measured, and what was decided from them is in `docs/ravm/platform.md` §11. M6 (Wasm and the Durable Object) is next; its GitHub milestone is "RAVM M6 Wasm and Durable Object". `ravm-host` holds the SQLite store and the native host since M5; `ravm-cf` is still empty.

M6a tested the platform facts of specification §18 with the experiments Worker in `cloudflare/experiments/` (TypeScript, outside the Cargo workspace and CI, deployed by hand). How to run it and what was found are in `docs/ravm/platform.md`: a new experiment is a file in `src/experiments/` and a line in its `index.ts`, checked with `npm run check` (which first builds the runtime for Wasm, the example `isolate` of `ravm-std`, into `src/runtime/`), and a result the documents rely on is kept in `results/`. Its experiment `commit` replays what a shard asks of its store, from `src/experiments/writes.json`: a change to what the shard writes needs that file written again (`cargo run --release -p ravm-core --example writes > cloudflare/experiments/src/experiments/writes.json`). `writes-pending.json` beside it is the same through the store that keeps the open transaction in memory, and is written again with it (the same command with `-- pending`). Never write an account id, a token or the address of a deployment into the repository.

## Rules

- `ravm-format` and `ravm-core` are `no_std` + `alloc` and must build for `wasm32-unknown-unknown`. No clocks, threads, I/O, randomness or hash-map iteration in them.
- No `unsafe` (workspace lint). No panics on untrusted input: return errors.
- Terms are immutable. No instruction mutates an existing heap object.
- Every input-sized loop in a built-in charges reductions and can resume.
- New dependencies: declared in `[workspace.dependencies]` and justified in `docs/engineering_setup.md` §4.2 first.

## Commands

| Command | Purpose |
|---|---|
| `cargo fmt --all` | Format |
| `cargo lint` | Clippy, warnings are errors |
| `cargo test --workspace` | Native tests |
| `cargo wasm-check` / `cargo wasm-test` | Core crates on Wasm (needs `wasmtime`) |
| `cargo run --release -p ravm-core --example simulate -- 0 2000` | Replays seeded event logs, over a store and without one, and with shards that are lost, and prints a digest of each commit sequence; with `--target wasm32-wasip1` the output must be the same |
| `cargo run --release -p ravm-std --example supervise -- 0 2000` | Injects seeded faults into supervision trees, the loss of the shard among them, and checks each tree after them; prints digests in the same way |

Benchmarks: `cargo bench -p ravm-core` (Criterion, native), and `cargo bench -p ravm-host` for persistence over the SQLite file. What a reduction costs is measured by `cargo run --release -p ravm-core --example calibrate` (add `--target wasm32-wasip1` for Wasm); a change to a charge needs `docs/ravm/calibration.md` and specification §9.3 updated with it. What persistence costs is measured by `calibrate -- durable` over the store in memory and by `cargo run --release -p ravm-host --example persist` over the file; the workloads of both are `crates/ravm-core/benches/workloads/durable.rs`, which `ravm-host` includes.

Fuzz targets live in `fuzz/`, a separate workspace that needs a nightly compiler; how to run one is in `docs/engineering_setup.md` §6.2. They run nightly in CI and are not part of the checks before a pull request, but a change to a decoder, the validator, the assembler or the interpreter is worth a short run, and a change to the shard a run of `shard_run` and of the two simulations above (CI runs those on every pull request, as the check "Simulation").

The semantic suite is `crates/ravm-core/tests/suite/`: RASM programs whose `func` lines say what they must do. A new instruction or error needs a case there; `tests/semantic.rs` fails if an instruction other than `HOST_CALL` is missing. Cases of `actors.rasm` run as actors of a shard. `crates/ravm-core/examples/actors/` holds RASM examples that `tests/examples.rs` runs and the benchmarks measure; `tests/charges.rs` pins what the actor instructions charge.

What a shard writes to its store (contract 06 §5, §6) is in `ravm-core`'s `shard.rs`, through the trait of `store.rs`; `Shard::open` activates a shard over one (06 §7.1). `tests/store.rs` spells the rows out, `tests/recovery.rs` what a shard is when it is built again from them (06 §7, §9.3), and `tests/passive.rs` what holds of an actor that is dropped from memory and loaded again (06 §8); the simulation and the fuzz target `shard_run` run over the in-memory store and compare it with the shard after every step (`Shard::check_stored`). A new write, or a change to what the shard holds of an actor, needs that check and the test changed with it, and a run of both. `tests/crash.rs` loses a shard at every write of a transaction and holds the losses against each other (06 §6.4, §7.4; the machinery is in `tests/common/sim.rs`: a replay with lives, `drive`, `sweep`), and `ravm-host`'s `tests/simulation.rs` does it over the SQLite file: a change to when the shard commits, or to what a recovery does, is worth a run of both. The shard keeps nothing of an actor that is not in memory (06 §8.3), and a recovery loads none that has nothing to do (06 §7): `actors`, `live`, `names`, `named` and `timers` hold what is in memory, and the rest is asked of the store. So an actor is loaded by `Shard::present` before anything is done with it: code of the shard that looks an actor up by its serial for another's sake calls that first, asks `Shard::alive` whether there is one, and `Shard::known` for the holder of a name. `tests/recovery.rs` counts what a recovery reads, which must not grow with the actors that wait, and `tests/crash.rs` holds a replay that loads every actor at every step against one that loads none before it is needed: a change to what is loaded when is worth a run of both. The fuzz workspace is not built by the commands above: a change to `Config`, `Exit`, `Progress` or to the shard's public functions is made in `fuzz/fuzz_targets/shard_run.rs` too (`cd fuzz && cargo +nightly fuzz build`).

`ravm-core`'s `pending.rs` is a store over a store that keeps the open transaction in memory and gives it to the store below at the commit (contract 06 §2.4): what the Durable Object adapter puts over the object's database. `tests/pending.rs` holds it against a store that takes every write at once, and runs the crash tests over it; a change to it, or to the trait, is worth a run of that.

`ravm-host` (`std`, native only) has the store in a SQLite file (`sqlite.rs`, contract 06 §2.4) and the native host that runs one shard over it (`native.rs`, the program `ravm-host`). What every store must do is `ravm_core::conformance`, run against the in-memory store by `ravm-core`'s `tests/store.rs` and against the file by `ravm-host`'s `tests/sqlite.rs`: a change to the trait of `store.rs` or to what an operation means is made there and in both stores. `ravm-host`'s `tests/simulation.rs` replays logs of the simulation over the file and over memory and compares them, so a change to the shard's writes is worth a run of it too. Its `examples/durable_counter.rasm` and `idle_actors.rasm` are the examples of durable actors, which `tests/examples.rs` runs over both stores and the benchmarks measure.

`tests/continuation.rs` covers the stored form of a durable actor (contract 06 §4). Its program, `tests/continuation.rasm`, is also that of the fuzz target `continuation_restore`, and the test fails when the target's seeds are not current: a change to the layout or to that program needs them written again (`cargo test -p ravm-core --test continuation -- --ignored`).

The standard library is RASM in `crates/ravm-std/rasm/`, one file for each module, assembled by the crate's build script; what its functions take and give follows `docs/ravm/library-conventions.md`. Its suite is `crates/ravm-std/tests/suite/`, in the manner of the semantic suite: a new exported function needs a case there, and `tests/library.rs` fails without one. `crates/ravm-std/examples/` holds RASM examples that `tests/examples.rs` runs and the benchmarks of `ravm-core` measure. `tests/supervision.rs` is the fault-injection suite over supervision trees (`tests/common/tree.rs`): a change to `supervisor`, `server`, `call` or `timer`, or to how the shard ends actors, is worth a run of it and of the `supervise` example.

## Workflow

`main` is protected: branch → pull request → four CI checks green → squash-merge.

Branch names set the type label: `feat/…` → `feature`, `fix/…` → `fix`, `chore/…` → `chore`. Other labels come from changed paths (`.github/labeler.yml`): documents get `design`, workflow files get `ci`. Code changes must use `feat/` or `fix/`; a branch with another prefix (such as `m0/` for contract documents) is fine when its paths already give it a type label. Assign each pull request to its milestone.

Before opening or updating a pull request:

1. Run the `/simplify` skill on the changed code (not on documents or tests): it may only change how the code is written, never what it does or what it charges.
2. Run the commands above.
3. Run a local CodeRabbit review against `main`: `coderabbit review --agent --base main -c CLAUDE.md` (or `/coderabbit:code-review --base main`). Fix real findings; note rejected ones in the PR description. If the review allowance is used up, say in the PR description that the local review was skipped and continue: the local review is not a prerequisite for opening or updating a pull request.
4. After pushing, CodeRabbit reviews the pull request on GitHub. Address its comments, or reply with the reason when declining.

CodeRabbit limits: included reviews are counted per developer over a rolling hour (5 at setup time), and reviews in other repositories use the same allowance. Check what is left with `coderabbit usage`. Never pass `--use-credits` (it bills extra) unless the user asks.
