# The runtime Worker (RAVM M6)

A Worker with a Durable Object over SQLite that runs one shard: the runtime as a Wasm module (`crates/ravm-cf`, contract 07) and, written by hand in TypeScript, what that module imports.

| File | What it is |
|---|---|
| `src/store.ts` | The imports of contract 07 §4 over the object's SQLite: the tables of contract 06 §2.4, and a commit in one `transactionSync` |
| `src/module.ts` | One instance of the module, and its exports as a host calls them |
| `src/shard.ts` | The Durable Object: it holds the instance, runs it in slices with room for other events between them (the pump, specification §9.5), arms the alarm for its timers, activates it again in a later life, and drops it when it has failed. It carries the channels to other shards (contract 08 §11): after a commit it gives each channel's batch to the object of its shard through one stub, and gives the answer back to the module; a batch of another shard is answered when it is applied and committed |
| `src/index.ts` | The door, for the scripts: an input, a request or one call of the boundary for each request |
| `src/gateway.ts` | The gateway (specification §10.7): a request from outside by a name, to the shard its slot is on, held against the key it carries, and a start or a request through an entry of the deployment (contract 09 §2.6, §8) |
| `src/calls.ts` | What the object does with a request of an actor to the host (contract 09 §9.4): fetch, R2 and D1 by the bindings of the Worker, and the resources of a deployment as the shard is given them |
| `src/registry.ts` | The registry in D1 (specification §10.3): the namespace, its shards, its slot table, its modules, its deployments, and its resources, entries and keys (contract 09 §2, §8); what the gateway reads of it, and how a deployment is written |
| `migrations/` | The schema of the registry, which a release applies before its deploy. A migration only adds |
| `src/terms.ts` | The JSON form of terms (contract 02 §10) |
| `src/http.ts` | The bodies and the answers that the door and the gateway share |
| `scripts/replay.mjs` | Replays the calls of the durable counter on a shard and holds every answer and the rows against the runtime without Wasm |
| `scripts/moved.mjs` | Has a shard compute while its object is asked for other things, to see what the adapter does when the object is moved and a write is refused |
| `scripts/pump.mjs` | Times a request beside an actor that never ends its turn, and ends the object at every step of a request to see that nothing was answered for a transaction that was lost |
| `scripts/sim.mjs` | Replays event logs of the simulation in an object and holds them against the native run |
| `scripts/plans.mjs` | Replays plans of the simulation of several shards, each shard an object and the script the network between them, against the native run |
| `scripts/timers.mjs` | Measures timeouts of 1 ms to 1 s in memory and out of it, brings a shard back with an alarm after a minute, and has an alarm find nothing due |
| `deployment.json` | What a deployment has: its shards with their parameters, its slot table, the modules the shards are given, and the resources and the entries (contract 09 §2). The bootstrap writes it to the registry |
| `scripts/bootstrap.mjs` | Writes `deployment.json` to the registry, opens the shards the registry then has, and gives them their resources and the release of the deployment, its modules through R2: once for a deployment, before it takes requests, and again for its next release |
| `scripts/place.mjs` | Fills the small shard through the gateway and sees the next root actor without a name start elsewhere; asks and stops actors by their addresses |
| `scripts/names.mjs` | Starts tallies under names of two shards: a name is found from outside in the shard of its slot, and one registered in another shard is not |
| `scripts/registry.mjs` | Holds the registry against `deployment.json`, has deployments that are none refused, and moves the slot of a name to another shard and back, with the gateway asked until it follows |
| `scripts/release.mjs` | Finds or makes the database of the Worker's registry and applies its migrations, puts the runtime on a Worker, bootstraps it, checks the gateway through it, and rolls back when a step fails (`docs/engineering_setup.md` §7) |
| `scripts/gateway.mjs` | Starts a durable counter through the gateway, asks and counts it up from outside, ends its object, and has the next life count on; holds the refusals of the gateway against what they are, and times a request through the gateway and through the door |
| `scripts/terms.mjs` | Checks the JSON form of terms against the conformance vectors of contract 02 §3.2, in both directions, with no Worker |
| `scripts/adopt.mjs` | Starts a durable actor from outside, ends its object, and has the next life count from what was stored |
| `scripts/modules.mjs` | Keeps a module in R2, gives it to a shard that runs and to one before its opening, and has a shard go on with it after its object ended |
| `scripts/follow.mjs` | Has shards of its own come to a release of the registry by themselves, also ended in the middle of it, and writes the deployment with two modules more to see its shards come to that release with a request of the gateway (`npm run follow`; `platform.md` §35) |
| `scripts/releases.mjs` | Registers modules as releases, has what is none refused, gives a shard two releases, and has its actors each answer with the module of the release it was started in, side by side and after the object ended; has a release no actor is of taken away from a shard with its module, and an actor that calls a closure of that module wait for it while the object fetches it (`npm run releases`; `platform.md` §34, §35.4) |
| `scripts/memory.mjs` | Fills a shard until it refuses, and has one whose memory grew give it back by ending its object |
| `scripts/conformance.mjs` | Runs the semantic suite, the suite of the standard library, the cases across shards (two objects for each) and the examples of durable actors in objects, each case held against the runtime without Wasm by every call |
| `scripts/losses.mjs` | Has a shard lose its memory by an abort, a move, a reset, being left idle and a deploy, while a client counts a counter up, and holds what was answered against what the next life has |
| `scripts/clients.mjs` | Has eight clients use durable tallies at once through the gateway, each by a scenario from a seed, also with the shard lost and a deploy in the middle, and holds what they saw against each other and the tallies at the end; with `--upgrade` a release is rolled out meanwhile (`scripts/rollout.mjs` writes it), every ledger is asked to go to it and a chain of durable actors after them (`platform.md` §36) |
| `scripts/channels.mjs` | Has three shards send to each other, with the calls between them made to fail, lose their answer, come twice and late and their objects ended, and holds what arrived against the runtime without Wasm; ends an object with an outbox that is not empty; cuts the calls of a shard and mends them; has shards moved, left idle and reset with records for each other; drives a channel to its limit; measures what a message between two shards costs, how many a second a channel carries and how long an exit takes across shards; and, beside a deploy, has two shards send to each other while they are replaced |
| `scripts/hosts.mjs` | Has actors ask the host for objects of a bucket, statements of a database and requests to a service, holds their replies against the services and the runtime without Wasm, has a service fail and be slow, ends the object at every step of a request, and measures a call of each kind, the immediate ones too |
| `scripts/light.mjs` | Says which parts of the remote suite a change does not call for, and whether the conformance run is a sample, from the paths that changed, for the pipeline (`--without=` and `--sample=` of `release.mjs` and `remote.mjs`; `platform.md` §32) |
| `scripts/containers.mjs` | Has actors make requests of a Container through a capability (`src/vessel.ts`, the image of `container/`): the object of the shard ended while a request is under way, an instance ended and started anew, what a start and a call take (`npm run containers`; `platform.md` §31) |
| `scripts/handover.mjs` | Has a Container that is given the files of the sandbox of its name (`src/files.ts`) put and read files of 1, 10 and 100 MiB through the Worker, started for it and after it slept, and with `--real` the whole way from a command of a sandbox to the Container and back (`npm run handover`; `platform.md` §33) |
| `scripts/sandbox.mjs` | Has actors run commands in a sandbox and read and write its files through a capability, against the stand-in of the Worker (`src/stand.ts`): the sandbox lost under a call, the object of the shard ended while a command runs, no command run twice, and what a call takes. `--binding=SANDBOX --real` asks the sandbox's own class, of the Worker `agentexes-sandbox`, with the commands of a shell (`npm run sandbox`; `platform.md` §30) |
| `scripts/keys.mjs` | Has keys that allow some of the gateway refused beyond that, a keeper granted a bucket by its entry, with its capability in its next life, and the resource taken away and declared again |
| `modules/` | Modules of the deployment that are no example of a crate: `tally.rasm`, which the clients count on, `ledger.rasm` and `ledger2.rasm`, the tally of two releases that the clients count on while one is rolled out, `far.rasm`, the actors of the test of the channels, `calls.rasm`, the actor of the host calls, `keeper.rasm`, the keeper of the test of the keys, and `versions.rasm`, the keepers of the test of the releases |
| `scripts/measure.mjs` | Measures what a shard holds and costs in an object: turns of actors that hold little and much, messages between actors, the bytes of an actor in memory and in the store, how many actors a shard takes, and a mailbox at its limits |
| `scripts/remote.mjs` | The remote suite of the pipeline: the conformance run, the replay with the checks of a store, logs of the simulation, the object ended at every step of a request, the clients and the losses, with one result |
| `scripts/door.mjs` | What the scripts share: the door, the transcript, the replay of a tape, a result kept |
| `results/` | Results that `docs/ravm/platform.md` relies on |

How to deploy and run it, and what was found, are in [`docs/ravm/platform.md`](../../docs/ravm/platform.md) §12 to §29.

It is not part of the Cargo workspace or of CI, and the deploy workflow releases it (`docs/engineering_setup.md` §7). No account id, token or address of a deployment belongs in this folder: `.runtime.env` and `.dev.vars` are ignored by git.
