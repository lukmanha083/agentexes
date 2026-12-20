# The runtime Worker (RAVM M6)

A Worker with a Durable Object over SQLite that runs one shard: the runtime as a Wasm module (`crates/ravm-cf`, contract 07) and, written by hand in TypeScript, what that module imports.

| File | What it is |
|---|---|
| `src/store.ts` | The imports of contract 07 §4 over the object's SQLite: the tables of contract 06 §2.4, and a commit in one `transactionSync` |
| `src/module.ts` | One instance of the module, and its exports as a host calls them |
| `src/shard.ts` | The Durable Object: it holds the instance, and drops it when it has failed |
| `src/index.ts` | The door until the gateway is there: one call of the boundary for each request |
| `scripts/replay.mjs` | Replays the calls of the durable counter on a shard and holds every answer and the rows against the runtime without Wasm |
| `scripts/moved.mjs` | Has a shard compute while its object is asked for other things, to see what the adapter does when the object is moved and a write is refused |
| `results/` | Results that `docs/ravm/platform.md` relies on |

How to deploy and run it, and what was found, are in [`docs/ravm/platform.md`](../../docs/ravm/platform.md) §12.

It is not part of the Cargo workspace or of CI, and it is deployed by hand until the pipeline is there. No account id, token or address of a deployment belongs in this folder: `.runtime.env` and `.dev.vars` are ignored by git.
