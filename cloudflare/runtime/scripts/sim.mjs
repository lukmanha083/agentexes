// Replays event logs of the simulation in a Durable Object: for each
// seed its log with durable actors, and that log with instances that
// are lost and a store that fails among its events, as a host of the
// boundary can give them (`cargo run -p ravm-wasmtime --example
// transcript -- sim durable SEED`). Every call must answer as the
// runtime without Wasm did, the imports must have been asked for the
// same transactions, and the rows at the end must be the same: these
// are what the digest of the native run is a digest of.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run sim -- [FIRST [COUNT]] [--save[=AS]]
//
// Without numbers, the seeds 0 to 19. The calls of one instance are one
// request, and the object is ended where the log loses its instance
// (`held` of door.mjs, which replays a log again if a request failed).
import { about, held, keep, saving, transcript } from "./door.mjs";

const given = process.argv.slice(2);
const as = saving(given, "sim");
const [first = 0, count = 20] = given.filter((word) => /^[0-9]+$/.test(word)).map(Number);

const result = { ...(await about()), first, count, seeds: [] };
let differs = 0;
for (let seed = first; seed < first + count; seed += 1) {
  const noted = { seed };
  for (const log of ["durable", "crashing"]) {
    const steps = transcript("sim", log, String(seed));
    const { differences, lives } = await held(`sim-${log}-${seed}`, steps);
    noted[log] = { calls: steps.length, lives, same: differences.length === 0 };
    for (const line of differences.slice(0, 5)) console.error(`seed ${seed} ${log}: ${line}`);
    differs += differences.length;
  }
  result.seeds.push(noted);
  console.log(
    `${seed}: ${["durable", "crashing"].map((log) => `${log} ${noted[log].calls} calls, ${noted[log].lives} lives, ${noted[log].same ? "the same" : "DIFFERS"}`).join("; ")}`,
  );
}
result.same_as_the_native_run = differs === 0;
console.log(differs === 0 ? "the same as the native run" : `${differs} differences`);
await keep(as, result);
if (differs > 0) process.exit(1);
