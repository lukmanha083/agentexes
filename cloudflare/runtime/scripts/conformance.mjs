// Runs the conformance suites in Durable Objects: the semantic suite of
// `ravm-core` and the suite of the standard library, each case an actor
// in a shard of its own, as a host of the boundary runs them (`cargo
// run -p ravm-wasmtime --example transcript -- conformance`). Every
// call of a case must answer as the runtime without Wasm did, whose
// answers the tape holds: there the case ended as its line says, or no
// tape was printed. Then the cases across shards, each in two objects
// with this script carrying their batches. After them the examples of durable actors of
// `ravm-host`, the counter and the actors that wait: the lives of one
// shard each, with its object ended between them, and its rows. This
// is the exit criterion of M6 (specification §15), with the same cases
// through the module in Wasmtime (`ravm-wasmtime`'s `tests/wasm.rs`).
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run conformance -- [FILTER] [--sample=N[:SEED]] [--save[=AS]]
//
// With FILTER, the cases whose `SUITE FILE:FUNCTION` holds that text.
// With --sample, N of the cases of the suites, chosen by SEED (the
// Worker of a release, so that a pull request has the same cases at
// every push and one that failed is run again; else the day), and
// every example: every case runs
// through the same module in Wasmtime in CI, and an object adds its
// store to that, so a preview runs some of them and staging all
// (`scripts/light.mjs`; `platform.md` §32).
import { createHash } from "node:crypto";

// The calls of one instance are one request: a case of a suite has one,
// an example one for each life. The object of a case is cleared after,
// and a case whose request failed is run again in another (`held`).
import { about, held, heldAcross, keep, saving, transcript } from "./door.mjs";

/** How many cases are run at once. */
const AT_ONCE = 8;

const given = process.argv.slice(2);
const as = saving(given, "conformance");
const filter = given.find((word) => !word.startsWith("--")) ?? "";
const sampled = given.find((word) => word.startsWith("--sample="));
const [, count, seed = process.env.RUNTIME_WORKER ?? new Date().toISOString().slice(0, 10)] = /^--sample=([1-9][0-9]*)(?::([^:]+))?$/.exec(sampled ?? "") ?? [];
if (sampled !== undefined && count === undefined) {
  console.error("--sample=N[:SEED], with N from 1");
  process.exit(2);
}
const sample = count === undefined ? null : Number(count);

const { modules, suites, across, examples } = transcript("conformance");
// The cases across shards are a suite too, each a tape of two shards
// with a Durable Object for each (`crates/ravm-wasmtime/tests/suite/`).
suites.push({ name: "across", cases: across, shards: 2 });
// The examples of durable actors, each a tape of the lives of one shard
// with its rows, are cases of a suite of their own.
suites.push({ name: "examples", cases: examples });

/** The bytes of a step: those of the module it names, or its own. */
const input = (step) => (step.module === undefined ? step.input : modules[step.module]);

if (!suites.some((suite) => suite.cases.some((one) => `${suite.name} ${one.name}`.includes(filter)))) {
  console.error(`no case is named ${filter}`);
  process.exit(2);
}

// The cases of a sample: those whose names, hashed with the seed, come
// first. The examples are the lives of durable actors, and all run.
const chosen =
  sample === null
    ? null
    : new Set(
        suites
          .filter((suite) => suite.name !== "examples")
          .flatMap((suite) => suite.cases.map((one) => `${suite.name} ${one.name}`))
          .filter((name) => name.includes(filter))
          .map((name) => [createHash("sha256").update(`${seed} ${name}`).digest("hex"), name])
          .sort()
          .slice(0, sample)
          .map(([, name]) => name),
      );
const wanted = (suite, one) => `${suite.name} ${one.name}`.includes(filter) && (chosen === null || suite.name === "examples" || chosen.has(`${suite.name} ${one.name}`));

const result = { ...(await about()), ...(sample === null ? {} : { sample, seed }), suites: {}, differ: [] };
const began = Date.now();
for (const suite of suites) {
  const cases = suite.cases.filter((one) => wanted(suite, one));
  let next = 0;
  let calls = 0;
  const differ = [];
  await Promise.all(
    Array.from({ length: AT_ONCE }, async () => {
      while (next < cases.length) {
        const one = cases[next];
        next += 1;
        calls += one.steps.length;
        const { differences } = await (suite.shards === undefined ? held : heldAcross)("conformance", one.steps, input);
        if (differences.length > 0) differ.push(`${suite.name} ${one.name}: ${differences[0]}`);
      }
    }),
  );
  differ.sort();
  result.suites[suite.name] = { cases: cases.length, calls, same: cases.length - differ.length };
  result.differ.push(...differ);
  console.log(`${suite.name}: ${cases.length - differ.length} of ${cases.length} cases the same as the native run, ${calls} calls`);
}
for (const line of result.differ.slice(0, 20)) console.error(line);
result.seconds = Math.round((Date.now() - began) / 1000);
result.same_as_the_native_run = result.differ.length === 0;
await keep(as, result);
if (result.differ.length > 0) process.exit(1);
