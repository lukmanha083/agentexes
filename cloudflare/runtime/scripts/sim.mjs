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
// request, and the object is ended where the log loses its instance.
import { about, ask, keep, saving, shard as named, transcript } from "./door.mjs";

const given = process.argv.slice(2);
const as = saving(given, "sim");
const [first = 0, count = 20] = given.filter((word) => /^[0-9]+$/.test(word)).map(Number);

const SAME = ["result", "output", "reads", "commits", "given"];

const result = { ...(await about()), first, count, seeds: [] };
let differs = 0;
for (let seed = first; seed < first + count; seed += 1) {
  const noted = { seed };
  for (const log of ["durable", "crashing"]) {
    const steps = transcript("sim", log, String(seed));
    const shard = named(`sim-${log}-${seed}`);
    const differences = [];
    let lives = 0;
    try {
      // One instance after another: the steps to each `end`, and the
      // rows after the last.
      for (let at = 0; at < steps.length; ) {
        let to = at;
        while (to < steps.length && steps[to].call !== "end" && steps[to].call !== "rows") to += 1;
        const life = steps.slice(at, to);
        const answers = await ask(
          `${shard}/script`,
          JSON.stringify(life.map(({ call, input, now, writes }) => ({ call, input, now, writes }))),
        );
        lives += 1;
        for (const [nth, step] of life.entries()) {
          const answer = answers[nth];
          if (step.call === "fuse") continue;
          if (answer === undefined || answer.error !== undefined) {
            differences.push(`step ${at + nth}: ${step.call} ${answer?.error ?? "was not reached"}`);
            break;
          }
          for (const field of SAME) {
            // A call that gave bytes is held by them, and its result is
            // their length.
            if (field === "result" && step.output !== undefined) {
              const length = step.output.length / 2;
              if (answer.result !== length) {
                differences.push(`step ${at + nth}: ${step.call} result ${answer.result}, and not ${length} bytes`);
              }
              continue;
            }
            if (step[field] !== undefined && step[field] !== answer[field]) {
              differences.push(`step ${at + nth}: ${step.call} ${field} ${answer[field]}, and not ${step[field]}`);
            }
          }
        }
        if (steps[to]?.call === "end") await ask(`${shard}/end`);
        if (steps[to]?.call === "rows") {
          const rows = await ask(`${shard}/rows`);
          if (rows.count !== steps[to].count || rows.sha256 !== steps[to].sha256) {
            differences.push(`${rows.count} rows ${rows.sha256}, and not ${steps[to].count} rows ${steps[to].sha256}`);
          }
        }
        at = to + 1;
      }
    } finally {
      await ask(`${shard}/clear`);
    }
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
