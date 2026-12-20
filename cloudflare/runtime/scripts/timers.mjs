// The time of a shard in a Durable Object (specification §9.6,
// docs/ravm/platform.md §14):
//
// - `near`: requests that wait for 1 ms to 1 s in a shard that is in
//   memory, each answered when its timeout fires. What was asked is held
//   against what the object took, by its clock and at the caller.
// - `far`: the same timeouts out of memory. A durable actor that adds
//   one to the counter after them is started, and the object is ended
//   as soon as that is committed; the alarm activates the shard in the
//   next life, and its record says how late it fired. A timeout shorter
//   than the object takes to end fires in the life that ends, and its
//   record is lost with it: then only the count says that it fired.
// - `minute`: a durable actor with a timeout of a minute, its object
//   ended and nothing asked of it after; then the count.
// - `stale`: an alarm armed for a shard that has nothing due, and the
//   transaction after it lost: the alarm activates the shard, finds
//   nothing, and arms none.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run timers -- [near] [far] [minute] [stale] [--save[=AS]]
//
// Without a part, all of them.
import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

const given = process.argv.slice(2);
const as = saving(given, "timers");
const parts = ["near", "far", "minute", "stale"].filter((part) => given.includes(part));
const doing = (part) => parts.length === 0 || parts.includes(part);

const inputs = transcript("timers");
const TIMEOUTS = Object.keys(inputs.wait).map(Number);
/** How many requests `near` makes for each timeout. */
const TIMES = 5;

/** The end of the reason `timeout`, the atom's name in hexadecimal. */
const TIMEOUT = Buffer.from("timeout").toString("hex");

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const middle = (numbers) => numbers.toSorted((a, b) => a - b)[numbers.length >> 1];
const tenth = (number) => Math.round(number * 10) / 10;

/** Loads the modules and opens the shard; the object keeps what it was
 *  opened with, and activates itself from it in a later life. */
async function activate(shard) {
  for (const module of inputs.load) await ask(`${shard}/call/load`, bytes(module));
  const opened = await ask(`${shard}/call/open`, bytes(inputs.open));
  if (opened.result < 0) throw new Error(`open was refused: ${opened.result}`);
}

async function spawn(shard, input, end = false) {
  const spawned = await ask(`${shard}/give/spawn${end ? "?end" : ""}`, bytes(input));
  if (spawned.result !== undefined && spawned.result < 0) throw new Error(`a spawn was refused: ${spawned.result}`);
  return spawned;
}

/** The count of the counter, as a request that asks it ends with it. */
async function count(shard) {
  for (let tries = 1; ; tries += 1) {
    try {
      const answer = await ask(`${shard}/request`, bytes(inputs.ask));
      if (answer.result !== 0) throw new Error(`the request was refused: ${answer.result}`);
      return answer.reason;
    } catch (error) {
      // An object that is still ending fails a call.
      if (tries === 10) throw error;
      await sleep(100);
    }
  }
}

/** A shard with the counter, and its count before anything else. */
async function counter(of) {
  const shard = named(of);
  await activate(shard);
  await spawn(shard, inputs.counter);
  return { shard, zero: await count(shard) };
}

/** Waits for an alarm of another memory than `memory` that ended an
 *  actor, or failed: what the object says of it. */
async function rung(shard, memory, until) {
  for (;;) {
    const watched = await ask(`${shard}/watch`);
    if (watched.memory !== memory) {
      const found = watched.rung.find((rung) => rung.ended > 0 || rung.failed !== undefined);
      if (found !== undefined) return { ...found, memory: watched.memory };
    }
    if (Date.now() > until) return null;
    await sleep(50);
  }
}

const result = await about();
let wrong = 0;

if (doing("near")) {
  const shard = named("near");
  try {
    await activate(shard);
    const near = [];
    for (const ms of TIMEOUTS.filter((ms) => ms <= 1000)) {
      const answers = [];
      for (let time = 0; time < TIMES; time += 1) {
        const began = performance.now();
        const answer = await ask(`${shard}/request`, bytes(inputs.wait[ms]));
        const client = performance.now() - began;
        if (answer.result !== 0) throw new Error(`a request was refused: ${answer.result}`);
        answers.push({ ...answer, client });
      }
      const late = answers.map((answer) => answer.ms - ms);
      near.push({
        asked_ms: ms,
        in_the_object_median_ms: middle(answers.map((answer) => answer.ms)),
        late_least_ms: Math.min(...late),
        late_most_ms: Math.max(...late),
        at_the_client_median_ms: tenth(middle(answers.map((answer) => answer.client))),
        slices_median: middle(answers.map((answer) => answer.slices)),
        lives: new Set(answers.map((answer) => answer.memory)).size,
      });
      // Every request ends with `timeout`, and none before its time.
      const reasons = new Set(answers.map((answer) => `${answer.how} ${answer.reason}`));
      if (reasons.size !== 1 || !answers[0].reason?.endsWith(TIMEOUT) || Math.min(...late) < 0) wrong += 1;
    }
    result.near = near;
  } finally {
    await ask(`${shard}/clear`);
  }
  console.log(JSON.stringify(result.near, null, 2));
}

if (doing("far")) {
  const { shard, zero } = await counter("far");
  try {
    const far = [];
    let counted = zero;
    for (const ms of TIMEOUTS.filter((ms) => ms <= 1000)) {
      const { memory } = await ask(`${shard}/watch`);
      const began = performance.now();
      const ended = await spawn(shard, inputs.later[ms], true);
      if (ended.ended === undefined) throw new Error(`the object did not end: ${JSON.stringify(ended)}`);
      const found = await rung(shard, memory, Date.now() + 5_000);
      const client = performance.now() - began;
      // Without a record in the next life, whether the alarm is still
      // armed, asked before the count, which activates the shard too.
      const left = found === null ? (await ask(`${shard}/watch`)).armed : null;
      const now = await count(shard);
      const row = {
        asked_ms: ms,
        // Where the alarm fired: in the next life, or not seen. Without
        // a record, whether an alarm was still armed there is all that
        // is known; none armed is also what an alarm never armed gives.
        fired_in: found !== null ? "the next life" : "not seen",
        alarm_left: found === null ? left !== null : null,
        activated: found?.activated ?? null,
        late_ms: found === null || found.due < 0 ? null : found.fired - found.due,
        seen_at_the_client_ms: found === null ? null : Math.round(client),
        armed_after: found?.armed ?? null,
        counted: now !== counted,
      };
      if (found?.failed !== undefined) row.failed = found.failed;
      far.push(row);
      const bad = found !== null && (!row.activated || row.failed !== undefined || (row.late_ms !== null && row.late_ms < 0));
      if (!row.counted || bad) wrong += 1;
      counted = now;
    }
    result.far = far;
    // What `far` cannot say: a timeout whose alarm was not seen counted
    // all the same, which the request that read the count can do alone.
    const unseen = far.filter((row) => row.fired_in === "not seen").map((row) => row.asked_ms);
    result.far_inconclusive = unseen;
    if (unseen.length > 0) console.error(`far: inconclusive for ${unseen.join(", ")} ms: no alarm was seen in the next life`);
  } finally {
    await ask(`${shard}/clear`);
  }
  console.log(JSON.stringify(result.far, null, 2));
}

if (doing("minute")) {
  const { shard, zero } = await counter("minute");
  try {
    const { memory } = await ask(`${shard}/watch`);
    const ended = await spawn(shard, inputs.later[60_000], true);
    if (ended.ended === undefined) throw new Error(`the object did not end: ${JSON.stringify(ended)}`);
    // Nothing is asked of the object until the minute is past.
    await sleep(65_000);
    const found = await rung(shard, memory, Date.now() + 30_000);
    const now = await count(shard);
    result.minute = {
      activated: found?.activated ?? null,
      late_ms: found === null || found.due < 0 ? null : found.fired - found.due,
      armed_after: found?.armed ?? null,
      counted: now !== zero,
      ...(found?.failed === undefined ? {} : { failed: found.failed }),
    };
    // The alarm, and not a later request, brought the shard back.
    const m = result.minute;
    if (!m.counted || m.activated !== true || m.failed !== undefined || m.late_ms === null || m.late_ms < 0) wrong += 1;
  } finally {
    await ask(`${shard}/clear`);
  }
  console.log(JSON.stringify(result.minute, null, 2));
}

if (doing("stale")) {
  const { shard, zero } = await counter("stale");
  try {
    // The alarm, for a time when nothing is due, and the transaction
    // after it lost at its first write: the object ends there.
    await ask(`${shard}/ring?in=2000`);
    const { memory } = await ask(`${shard}/watch`);
    await ask(`${shard}/fuse?writes=0&cut`);
    let refused = false;
    try {
      await spawn(shard, inputs.later[60_000]);
    } catch {
      refused = true;
    }
    // An alarm that ends no actor is not what `rung` waits for.
    let found = null;
    for (const until = Date.now() + 30_000; found === null && Date.now() < until; ) {
      await sleep(250);
      const watched = await ask(`${shard}/watch`);
      if (watched.memory !== memory && watched.rung.length > 0) found = { ...watched.rung.at(-1), armed_now: watched.armed };
    }
    const now = await count(shard);
    result.stale = {
      lost: refused,
      activated: found?.activated ?? null,
      due: found?.due ?? null,
      slices: found?.slices ?? null,
      ended: found?.ended ?? null,
      armed_after: found?.armed ?? null,
      armed_when_seen: found?.armed_now ?? null,
      counted: now !== zero,
      ...(found?.failed === undefined ? {} : { failed: found.failed }),
    };
    const s = result.stale;
    if (!s.lost || !s.activated || s.due !== -1 || s.ended !== 0 || s.armed_after !== null || s.counted) wrong += 1;
  } finally {
    await ask(`${shard}/clear`);
  }
  console.log(JSON.stringify(result.stale, null, 2));
}

await keep(as, result);
if (wrong > 0) process.exit(1);
