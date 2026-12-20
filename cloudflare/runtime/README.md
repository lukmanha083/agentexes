# The runtime Worker (RAVM M6)

A Worker with a Durable Object over SQLite that runs one shard: the runtime as a Wasm module (`crates/ravm-cf`, contract 07) and, written by hand in TypeScript, what that module imports.

| File | What it is |
|---|---|
| `src/store.ts` | The imports of contract 07 §4 over the object's SQLite: the tables of contract 06 §2.4, and a commit in one `transactionSync` |
| `src/module.ts` | One instance of the module, and its exports as a host calls them |
| `src/shard.ts` | The Durable Object: it holds the instance, runs it in slices with room for other events between them (the pump, specification §9.5), arms the alarm for its timers, activates it again in a later life, and drops it when it has failed |
| `src/index.ts` | The door until the gateway is there: an input, a request or one call of the boundary for each request |
| `scripts/replay.mjs` | Replays the calls of the durable counter on a shard and holds every answer and the rows against the runtime without Wasm |
| `scripts/moved.mjs` | Has a shard compute while its object is asked for other things, to see what the adapter does when the object is moved and a write is refused |
| `scripts/pump.mjs` | Times a request beside an actor that never ends its turn, and ends the object at every step of a request to see that nothing was answered for a transaction that was lost |
| `scripts/sim.mjs` | Replays event logs of the simulation in an object and holds them against the native run |
| `scripts/timers.mjs` | Measures timeouts of 1 ms to 1 s in memory and out of it, brings a shard back with an alarm after a minute, and has an alarm find nothing due |
| `scripts/adopt.mjs` | Starts a durable actor from outside, ends its object, and has the next life count from what was stored |
| `scripts/modules.mjs` | Keeps a module in R2, gives it to a shard that runs and to one before its opening, and has a shard go on with it after its object ended |
| `scripts/memory.mjs` | Fills a shard until it refuses, and has one whose memory grew give it back by ending its object |
| `scripts/door.mjs` | What the scripts share |
| `results/` | Results that `docs/ravm/platform.md` relies on |

How to deploy and run it, and what was found, are in [`docs/ravm/platform.md`](../../docs/ravm/platform.md) §12 to §17.

It is not part of the Cargo workspace or of CI, and it is deployed by hand until the pipeline is there. No account id, token or address of a deployment belongs in this folder: `.runtime.env` and `.dev.vars` are ignored by git.
