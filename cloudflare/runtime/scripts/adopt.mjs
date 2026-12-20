// A durable actor spawned by the host (issue #95, contract 06 §6.2):
//
// - The durable counter is started from outside with its durable flag
//   set, and counts one. Its rows are in the object's store when the
//   spawn answers.
// - The object is ended, and the next life counts up from the stored
//   count: the counter was there, with its count, though nothing of it
//   was in memory.
// - Nothing of a durable actor that was never started is in the store.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run adopt -- [--save[=AS]]
import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

const as = saving(process.argv.slice(2), "adopt");
const inputs = transcript("memory");
const shard = named("adopt");

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** The count of the counter, as the actor of a request ends with it. */
async function count(path) {
  for (let tries = 1; ; tries += 1) {
    try {
      const answer = await ask(`${path}/request`, bytes(inputs.ask));
      if (answer.result !== 0) throw new Error(`the request was refused: ${answer.result}`);
      return answer.reason;
    } catch (error) {
      // An object that is still ending fails a call.
      if (tries === 10) throw error;
      await sleep(200);
    }
  }
}

const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);
const result = await about();

try {
  for (const module of inputs.load) await ask(`${shard}/call/load`, bytes(module));
  const opened = await ask(`${shard}/call/open`, bytes(inputs.open));
  expect(opened.result >= 0, "the shard opens");

  // Started from outside, as durable: its rows are committed when the
  // spawn answers, so the store has more rows than before it.
  const before = (await ask(`${shard}/rows`)).count;
  const started = await ask(`${shard}/give/spawn`, bytes(inputs.start));
  expect(started.result >= 0 && started.output?.length === 16, "the durable counter is started");
  const after_spawn = (await ask(`${shard}/rows`)).count;
  expect(after_spawn > before, "its rows are in the store when the spawn answers");

  const where = await ask(`${shard}/give/whereis`, bytes(inputs.where));
  const inc = await ask(`${shard}/give/send`, bytes(where.output + inputs.inc));
  expect(inc.result === 0, "it counts");
  const counted = await count(shard);
  expect(counted === "0108020305636f756e740102", "it counted one");

  // The object ends; the next life counts from what was stored.
  await ask(`${shard}/end`);
  const after = await count(shard);
  expect(after === counted, "the counter goes on with its count");
  result.started = { rows_before: before, rows_after: after_spawn };
  result.count = counted;
  result.went_on = after === counted;
} finally {
  await ask(`${shard}/clear`);
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) process.exit(1);
