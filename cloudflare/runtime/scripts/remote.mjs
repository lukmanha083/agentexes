// The remote suite: what a deployment must pass before it is kept
// (docs/engineering_setup.md §7), run against it from outside, with one
// result. Its parts are scripts of this folder, each of which holds a
// Durable Object against the runtime without Wasm:
//
//   conformance   the semantic suite, the suite of the standard library
//                 and the examples of durable actors (specification §15)
//   replay        the checks of a store, and the calls of the durable
//                 counter with what each cost
//   sim           event logs of the simulation, with instances that are
//                 lost and a store that fails
//   plans         plans of the simulation of several shards, each shard
//                 an object and this script the network between them:
//                 batches lost, twice, late and into a cut, and shards
//                 lost meanwhile (the exit criterion of M7)
//   pump          the object ended at every write and commit of a request:
//                 no answer for a transaction that was lost
//   clients       eight clients at once through the gateway, each a
//                 scenario from a seed, and what they saw held against
//                 each other; then again with the shard lost meanwhile:
//                 its object ended and, with RUNTIME_WORKER, the Worker
//                 deployed anew in the middle; and once more with a
//                 release rolled out meanwhile, every ledger asked to go
//                 to it, and a chain of a thousand durable actors after
//                 them (the exit criterion of M8)
//   names         a name started through the gateway is on the shard of
//                 its slot and found there; one registered in another
//                 shard is not found from outside
//   place         root actors without a name go to the fullest shard that
//                 has room, and elsewhere from its mark on; they are
//                 reached by their addresses
//   channels      three shards that send to each other, with calls that
//                 fail, lose their answer, come twice and bring a batch
//                 late, and objects that are ended meanwhile; an object
//                 ended with an outbox that is not empty; shards moved,
//                 left idle and reset with records for each other; a
//                 channel at its limit; and what a message between two
//                 shards costs, and an exit told across them
//   releases      modules registered as releases, a shard given two of
//                 them, and its actors each on the release it was
//                 started in, also after the object was ended
//   follow        shards that come to a release of the registry by
//                 themselves, also ended in the middle of it, and the
//                 shards of the deployment that come to its next
//                 release with a request of the gateway
//   keys          callers with keys that allow some of the gateway, a
//                 root actor that gets its capabilities by an entry and
//                 has them in its next life, and a resource that the
//                 deployment takes away
//   quotas        a key and a namespace over their quotas are refused by
//                 the gateway, many at once too, host calls over theirs
//                 are answered and not made, and the count holds when
//                 the object of the counter or of a shard is ended
//   overload      a shard that is held overloaded refuses what the
//                 gateway asks and nothing else, another shard answers
//                 meanwhile, and a shard given four times what it does
//                 answers or refuses, and is as before afterwards
//   trace         a request through the gateway is followed from the
//                 trace of its shard, and messages across two shards
//                 from the traces of both; the trace is there in the
//                 next life of an object, and gone when it is off
//   sandbox       commands and files of a sandbox through a capability,
//                 against the stand-in of the Worker: the sandbox lost
//                 under a call, the object of the shard ended while a
//                 command runs, and no command run twice
//   containers    requests of a Container through a capability: the
//                 object of the shard and the instance ended under a
//                 request, what a start takes, and what a call takes
//   sandbox-real  the same commands and files in sandboxes of the
//                 sandbox's own Worker, and what a call takes
//   handover      a Container given the files of the sandbox of its
//                 name: files of 1, 10 and 100 MiB put and read through
//                 the Worker, an instance started and one that slept,
//                 and the whole way from a command of a sandbox to the
//                 Container and back
//   deploy        with RUNTIME_WORKER, beside the losses: two shards
//                 that send to each other while the deploy of the losses
//                 replaces them, each in its own time
//   losses        the shard loses its memory in each way that was found,
//                 an abort, a move, a reset, being left idle and, with
//                 RUNTIME_WORKER, a deploy, and counts on from its last
//                 commit (some eight minutes with the deploy)
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run remote -- [--without=PART,…] [--sample=N] [--save]
//
// Every part is run, also after one that failed. With --save the result
// is kept as results/remote.json, and those of the conformance run, of
// the clients and of the losses as results/conformance.json,
// clients.json, clients-lose.json, clients-upgrade.json, plans.json, names.json, place.json, channels.json, channels-deploy.json, hosts.json, releases.json, follow.json, keys.json, quotas.json, overload.json, trace.json, sandbox.json, containers.json, sandbox-real.json, handover.json and losses.json. The clients need the
// deployment's shard open with its modules (`npm run bootstrap`).
import { spawn, spawnSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { about, keep } from "./door.mjs";
import { named, PARTS as NAMES } from "./light.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const save = process.argv.includes("--save");
/** `--sample=N`: the conformance run with N of its cases (`conformance.mjs`). */
const sample = process.argv.filter((word) => word.startsWith("--sample="));

/** The seeds of the simulation that are replayed: the first, and how
 *  many. Seed 0 has the longest log of the first twenty. */
const SEEDS = ["0", "5"];

/** The losses of a shard that are run: all of them where there is a
 *  Worker to deploy anew (`RUNTIME_WORKER`, which a release gives), and
 *  without the deploy otherwise. */
const LOSSES = ["abort", "move", "reset", "idle", ...(process.env.RUNTIME_WORKER ? ["deploy"] : [])];

const PARTS = [
  ["conformance", ["conformance.mjs", ...sample, ...(save ? ["--save"] : [])]],
  ["replay", ["replay.mjs", "--check"]],
  ["sim", ["sim.mjs", ...SEEDS]],
  ["plans", ["plans.mjs", "0", "3", ...(save ? ["--save"] : [])]],
  ["pump", ["pump.mjs", "lost"]],
  ["clients", ["clients.mjs", ...(save ? ["--save"] : [])]],
  ["clients-lose", ["clients.mjs", "--lose", ...(save ? ["--save"] : [])]],
  ["clients-upgrade", ["clients.mjs", "--upgrade", ...(save ? ["--save"] : [])]],
  ["names", ["names.mjs", ...(save ? ["--save"] : [])]],
  ["place", ["place.mjs", ...(save ? ["--save"] : [])]],
  ["channels", ["channels.mjs", ...(save ? ["--save"] : [])]],
  ["hosts", ["hosts.mjs", ...(save ? ["--save"] : [])]],
  ["releases", ["releases.mjs", ...(save ? ["--save"] : [])]],
  ["follow", ["follow.mjs", ...(save ? ["--save"] : [])]],
  ["keys", ["keys.mjs", ...(save ? ["--save"] : [])]],
  ["quotas", ["quotas.mjs", ...(save ? ["--save"] : [])]],
  // At a small size: one load, for three seconds.
  ["overload", ["overload.mjs", "--seconds=3", "--times=4", ...(save ? ["--save"] : [])]],
  ["trace", ["trace.mjs", "--rounds=5", ...(save ? ["--save"] : [])]],
  ["sandbox", ["sandbox.mjs", ...(save ? ["--save"] : [])]],
  ["containers", ["containers.mjs", ...(save ? ["--save"] : [])]],
  ["sandbox-real", ["sandbox.mjs", "--binding=SANDBOX", "--real", ...(save ? ["--save=sandbox-real"] : [])]],
  ["handover", ["handover.mjs", "--real", ...(save ? ["--save"] : [])]],
  ["losses", ["losses.mjs", ...LOSSES, ...(save ? ["--save"] : [])]],
];

/** The parts a caller leaves out (`--without=PART,…`, or `all`): what
 *  the change does not call for (`scripts/light.mjs`). */
const without = process.argv.filter((word) => word.startsWith("--without=")).flatMap((word) => named(word) ?? [null]);
if (without.includes(null) || PARTS.map(([name]) => name).join() !== NAMES.join()) {
  console.error(`no such part, or the parts of scripts/light.mjs are not these: ${process.argv.slice(2).join(" ")}`);
  process.exit(2);
}

const result = { ...(await about()), parts: {}, without };
for (const [name, [script, ...words]] of PARTS) {
  if (without.includes("all") || without.includes(name)) continue;
  const began = Date.now();
  console.log(`\n== ${name}`);
  // Beside the losses, whose deploy replaces every object of the Worker:
  // shards that send to each other from before it until after.
  const beside =
    name === "losses" && LOSSES.includes("deploy")
      ? spawn(process.execPath, [join(here, "channels.mjs"), "deploy", ...(save ? ["--save=channels-deploy"] : [])], { cwd: join(here, ".."), stdio: "inherit" })
      : null;
  const besides = beside === null ? null : new Promise((done) => beside.on("error", () => done(1)).on("close", done));
  const ran = spawnSync(process.execPath, [join(here, script), ...words], { cwd: join(here, ".."), stdio: "inherit" });
  result.parts[name] = { passed: ran.status === 0, seconds: Math.round((Date.now() - began) / 1000) };
  if (beside !== null) {
    // Losses that failed may have deployed nothing: it is not waited
    // for a new version that does not come.
    if (ran.status !== 0) beside.kill();
    result.parts.deploy = { passed: (await besides) === 0, seconds: Math.round((Date.now() - began) / 1000) };
  }
}
result.passed = Object.values(result.parts).every((part) => part.passed);
console.log(`\n${JSON.stringify(result, null, 2)}`);
if (save) await keep("remote", result);
if (!result.passed) process.exit(1);
