// Replays plans of the simulation of several shards in Durable Objects
// (`ravm-core`'s `tests/common/net.rs`; docs/engineering_setup.md §6.3):
// each shard of a plan is an object, and the network between them is
// this script, which gives a shard the batches and the answers of the
// others as the plan has them: lost, twice, late, into a cut, and with
// shards that lose their memory meanwhile. Every call must answer as the
// runtime without Wasm did (`cargo run -p ravm-wasmtime --example
// transcript -- plan tied SEED SHARDS`), and the rows of every shard at
// the end must be the same. That is the exit criterion of M7 in objects
// (specification §15): what was sent is applied once and in its order.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run plans -- [FIRST [COUNT]] [--save[=AS]]
//
// Without numbers, the seeds 0 to 9. A seed has a tied plan, whose
// actors say what reached them and how often, of two shards and of
// three, and a wild one of three. The calls between the objects
// themselves, with faults, are `npm run channels`.
import { about, heldAcross, keep, saving, transcript } from "./door.mjs";

const given = process.argv.slice(2);
const as = saving(given, "plans");
const [first = 0, count = 10] = given.filter((word) => /^[0-9]+$/.test(word)).map(Number);

/** The plans of a seed: the kind, and how many shards. */
const PLANS = [
  ["tied", 2],
  ["tied", 3],
  ["wild", 3],
];

if (!Number.isSafeInteger(first + count)) {
  console.error("the seeds are numbers below 2^53");
  process.exit(2);
}

const result = { ...(await about()), first, count, seeds: [] };
const began = Date.now();
let differs = 0;
for (let seed = first; seed < first + count; seed += 1) {
  const noted = { seed, plans: [] };
  for (const [kind, shards] of PLANS) {
    const steps = transcript("plan", kind, String(seed), String(shards));
    const { differences, lives, requests } = await heldAcross(`plan-${kind}-${seed}`, steps);
    const carried = (call) => steps.filter((step) => step.call === call).length;
    noted.plans.push({ kind, shards, calls: steps.length, requests, lives, batches: carried("deliver"), answers: carried("acked"), same: differences.length === 0 });
    for (const line of differences.slice(0, 5)) console.error(`seed ${seed} ${kind} ${shards}: ${line}`);
    differs += differences.length;
  }
  result.seeds.push(noted);
  console.log(
    `${seed}: ${noted.plans.map((plan) => `${plan.kind} of ${plan.shards} ${plan.calls} calls, ${plan.lives} lives, ${plan.batches} batches, ${plan.same ? "the same" : "DIFFERS"}`).join("; ")}`,
  );
}
result.seconds = Math.round((Date.now() - began) / 1000);
result.same_as_the_native_run = differs === 0;
console.log(differs === 0 ? "the same as the native run" : `${differs} differences`);
await keep(as, result);
if (differs > 0) process.exit(1);
