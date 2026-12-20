// Replays a transcript of calls on a shard of the Worker and holds every
// answer against it: the calls a host makes to run the durable counter,
// with what the runtime without Wasm answered and the rows it left
// (`cargo run -p ravm-wasmtime --example transcript`). The same calls
// must give the same bytes in a Durable Object (contract 07 §5).
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run replay -- [--check] [--save[=AS]]
//
// It prints what each call cost: the rows the database counted as written
// and read, which is what is billed. With --check the checks of a store
// are run first, in an object of their own. With --save the result is
// also written to results/replay.json, or to results/AS.json, which is
// kept in the repository (docs/ravm/platform.md §12).
import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

const given = process.argv.slice(2);
const as = saving(given, "replay");
const steps = transcript();

const result = { ...(await about()), steps: [] };
if (given.includes("--check")) {
  result.check = await ask("/check");
  console.log("the checks of a store:", result.check.holds ? "hold" : result.check.said);
}

// A shard of this run alone, whose storage is deleted afterwards.
const shard = named("replay");
const differs = [];
try {
  for (const [at, step] of steps.entries()) {
    const noted = { call: step.call };
    if (step.call === "end") {
      noted.ended = (await ask(`${shard}/end`)).ended;
    } else if (step.call === "rows") {
      const rows = await ask(`${shard}/rows`);
      Object.assign(noted, rows);
      if (rows.count !== step.count || rows.sha256 !== step.sha256) {
        differs.push(`step ${at}: ${rows.count} rows ${rows.sha256}, and not ${step.count} rows ${step.sha256}`);
      }
    } else {
      const query = step.call === "advance" ? `?now=${step.now}` : "";
      const answered = await ask(`${shard}/call/${step.call}${query}`, bytes(step.input ?? ""));
      const { output, ...cost } = answered;
      Object.assign(noted, cost);
      if (answered.ended !== undefined) differs.push(`step ${at}: ${step.call} ended the instance: ${answered.ended}`);
      // A call that gives bytes returns their length; one that was refused
      // gives none, as one that has nothing to give does.
      if (step.output === undefined ? answered.result !== step.result : answered.result < 0 || output !== step.output) {
        differs.push(`step ${at}: ${step.call} gave ${answered.result} ${output}, and not ${step.result ?? ""} ${step.output ?? ""}`);
      }
    }
    result.steps.push(noted);
  }
} finally {
  await ask(`${shard}/clear`);
}

result.same_as_the_transcript = differs.length === 0;
for (const step of result.steps) {
  const cost = step.rows_written === undefined ? "" : `${step.rows_written} written, ${step.rows_read} read, ${step.commits} commits`;
  console.log(`${step.call.padEnd(8)} ${cost}${step.ended ? ` (${step.ended})` : ""}${step.sha256 ? `${step.count} rows` : ""}`);
}
for (const line of differs) console.error(line);
console.log(differs.length === 0 ? "the same as the transcript" : `${differs.length} differences`);

await keep(as, result);
if (differs.length > 0 || result.check?.holds === false) process.exit(1);
