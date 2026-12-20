// Has a shard compute for a long time in one event, slice after slice with
// room for other events between them, and asks its object
// for other things meanwhile, to see what the adapter does when its
// object is moved to another isolate and the write of the old one is
// refused (docs/ravm/platform.md §6.4, §12; specification §12.5).
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run moved -- [REDUCTIONS] [--save[=AS]]
//
// The shard runs a durable actor that never ends its turn, with a turn
// that may take REDUCTIONS (150,000,000 without one, some seconds), and
// commits when the turn is ended at its ceiling. The pump runs it for an
// event that waits until nothing is runnable. With --save the result is
// also written to results/moved.json, or to results/AS.json.
import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

const given = process.argv.slice(2);
const as = saving(given, "moved");
const reductions = given.find((word) => /^[0-9]+$/.test(word)) ?? "150000000";
const [load, open, spawn] = transcript("spin", reductions);

const call = (shard, name, input = "") => ask(`${shard}/call/${name}`, bytes(input));

const shard = named("moved");
const result = { ...(await about()), reductions: Number(reductions) };
try {
  for (const step of [load, open]) {
    const answered = await call(shard, step.call, step.input);
    if (answered.result < 0) throw new Error(`${step.call} was refused: ${answered.result}`);
  }
  result.rows_before = (await ask(`${shard}/rows`)).sha256;

  // The spawn is answered when it is committed, which the first slice
  // does. Then the event that waits for the shard to come to rest, and
  // what the object answers meanwhile: an instance that knows of no
  // shard is another memory.
  const began = Date.now();
  let running = true;
  let ended_ms = Infinity;
  const run = ask(`${shard}/give/spawn`, bytes(spawn.input))
    .then(() => ask(`${shard}/settle`))
    .finally(() => {
      running = false;
      ended_ms = Date.now() - began;
    });
  // Handled at once, and thrown again where it is awaited below.
  run.catch(() => {});
  const others = [];
  while (running) {
    await new Promise((done) => setTimeout(done, 250));
    if (!running) break;
    const asked = Date.now() - began;
    const status = await call(shard, "status");
    others.push({ asked_ms: asked, answered_ms: Date.now() - began, result: status.result });
  }
  result.run = await run;
  result.run_ms = ended_ms;
  // −2 is `bad_state`: an instance that was not activated answered.
  // Only what was answered while the slices ran is counted: afterwards the
  // instance has been dropped, and what answers knows of no shard either.
  const meanwhile = others.filter((other) => other.answered_ms < ended_ms);
  result.others = meanwhile.length;
  result.first_other_memory_ms = meanwhile.find((other) => other.result === -2)?.asked_ms ?? null;
  result.others_answered_by_the_shard = meanwhile.filter((other) => other.result >= 0).length;

  // What is there afterwards, and that the next instance recovers.
  result.rows_after = (await ask(`${shard}/rows`)).sha256;
  result.status_after = (await call(shard, "status")).result;
  for (const step of [load, open]) result[`${step.call}_again`] = (await call(shard, step.call, step.input)).output;
  result.status_recovered = (await call(shard, "status")).output;
} finally {
  await ask(`${shard}/clear`);
}

console.log(JSON.stringify(result, null, 2));
await keep(as, result);
