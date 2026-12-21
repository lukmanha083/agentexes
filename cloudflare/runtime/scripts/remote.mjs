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
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run remote -- [--save]
//
// Every part is run, also after one that failed. With --save the result
// is kept as results/remote.json, and that of the conformance run as
// results/conformance.json.
import { spawnSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { about, keep } from "./door.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const save = process.argv.includes("--save");

/** The seeds of the simulation that are replayed: the first, and how
 *  many. Seed 0 has the longest log of the first twenty. */
const SEEDS = ["0", "5"];

const PARTS = [
  ["conformance", ["conformance.mjs", ...(save ? ["--save"] : [])]],
  ["replay", ["replay.mjs", "--check"]],
  ["sim", ["sim.mjs", ...SEEDS]],
];

const result = { ...(await about()), parts: {} };
for (const [name, [script, ...words]] of PARTS) {
  const began = Date.now();
  console.log(`\n== ${name}`);
  const ran = spawnSync(process.execPath, [join(here, script), ...words], { cwd: join(here, ".."), stdio: "inherit" });
  result.parts[name] = { passed: ran.status === 0, seconds: Math.round((Date.now() - began) / 1000) };
}
result.passed = Object.values(result.parts).every((part) => part.passed);
console.log(`\n${JSON.stringify(result, null, 2)}`);
if (save) await keep("remote", result);
if (!result.passed) process.exit(1);
