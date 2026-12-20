// The memory of a shard in a Durable Object (specification §7.6,
// docs/ravm/platform.md §15):
//
// - `full`: actors that each hold a list of some 80,000 words are
//   spawned until the shard refuses one. The object must refuse, and not
//   be reset: the same memory answers before and after the refusal. A request, which
//   is a spawn, is refused too, and so is a message, so that room comes
//   back when actors end by themselves: these end after ten seconds, and
//   then a request is answered.
// - `restart`: as many of them are spawned as make the Wasm memory grow
//   far past what the shard held when it was opened, and then all of
//   them are ended. The object must end itself to give the memory back,
//   and go on at its last commit: the counter is there with its count,
//   in a new memory that is smaller.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run memory -- [full] [restart] [--save[=AS]]
//
// Without a part, both.
import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

const given = process.argv.slice(2);
const as = saving(given, "memory");
const parts = ["full", "restart"].filter((part) => given.includes(part));
const doing = (part) => parts.length === 0 || parts.includes(part);

const inputs = transcript("memory");
/** The result of a spawn that the shard has no room for (contract 07
 *  §3.7). */
const SYSTEM_LIMIT = -5;
/** How many hogs `restart` spawns: some 50 MiB. */
const HOGS = 64;

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const mib = (bytes) => Math.round((bytes / (1 << 20)) * 10) / 10;

/** Loads the modules, opens the shard, spawns the counter and has it
 *  count one, so that a counter made again from nothing would differ. */
async function activate(shard) {
  for (const module of inputs.load) await ask(`${shard}/call/load`, bytes(module));
  const opened = await ask(`${shard}/call/open`, bytes(inputs.open));
  if (opened.result < 0) throw new Error(`open was refused: ${opened.result}`);
  const counter = await ask(`${shard}/give/spawn`, bytes(inputs.counter));
  if (counter.result < 0) throw new Error(`the counter was refused: ${counter.result}`);
  // `main` spawns the counter, which takes its name when it has run.
  let where = await ask(`${shard}/give/whereis`, bytes(inputs.where));
  for (let tries = 1; where.output?.length !== 16 && tries < 20; tries += 1) {
    await sleep(100);
    where = await ask(`${shard}/give/whereis`, bytes(inputs.where));
  }
  if (where.output?.length !== 16) throw new Error(`the counter has no name: ${where.result}`);
  const inc = await ask(`${shard}/give/send`, bytes(where.output + inputs.inc));
  if (inc.result < 0) throw new Error(`inc was refused: ${inc.result}`);
}

/** The count, as a request that asks the counter ends with it. */
async function count(shard) {
  for (let tries = 1; ; tries += 1) {
    try {
      const answer = await ask(`${shard}/request`, bytes(inputs.ask));
      if (answer.result !== 0) throw new Error(`the request was refused: ${answer.result}`);
      return answer.reason;
    } catch (error) {
      // An object that is still ending fails a call.
      if (tries === 10) throw error;
      await sleep(200);
    }
  }
}

const result = await about();
let wrong = 0;

if (doing("full")) {
  const shard = named("full");
  try {
    await activate(shard);
    const counted = await count(shard);
    const before = await ask(`${shard}/watch`);
    const hogs = [];
    let refused = null;
    while (refused === null) {
      if (hogs.length > 1_000) throw new Error("no spawn was refused");
      const answer = await ask(`${shard}/give/spawn`, bytes(inputs.hold_for));
      if (answer.result < 0) refused = answer.result;
      else hogs.push(answer.output);
    }
    const spawned = hogs.length;
    const after = await ask(`${shard}/watch`);
    const request_when_full = (await ask(`${shard}/request`, bytes(inputs.ask))).result;
    const message_when_full = (await ask(`${shard}/give/send`, bytes(hogs[0] + inputs.stop))).result;
    // The hogs end by themselves.
    await sleep(11_000);
    const counted_after = await count(shard);
    const last = await ask(`${shard}/watch`);
    result.full = {
      spawned,
      refused_with: refused,
      held_mib: mib(after.held),
      memory_mib: mib(after.memory_bytes),
      memory_at_open_mib: mib(after.base),
      same_memory: before.memory === after.memory,
      // With the hogs gone, the object may have ended itself.
      memory_after_they_ended_mib: mib(last.memory_bytes),
      request_when_full,
      message_when_full,
      answered_after_they_ended: counted_after === counted,
    };
    const f = result.full;
    const refusals = [refused, request_when_full, message_when_full];
    if (refusals.some((refusal) => refusal !== SYSTEM_LIMIT) || !f.same_memory || !f.answered_after_they_ended) {
      wrong += 1;
    }
  } finally {
    await ask(`${shard}/clear`);
  }
  console.log(JSON.stringify(result.full, null, 2));
}

if (doing("restart")) {
  const shard = named("restart");
  try {
    await activate(shard);
    const counted = await count(shard);
    const opened = await ask(`${shard}/watch`);
    const hogs = [];
    for (let hog = 0; hog < HOGS; hog += 1) {
      const answer = await ask(`${shard}/give/spawn`, bytes(inputs.hold));
      if (answer.result < 0) throw new Error(`a hog was refused: ${answer.result}`);
      hogs.push(answer.output);
    }
    const grown = await ask(`${shard}/watch`);
    // Every hog is ended: what is alive is the counter again.
    const began = Date.now();
    for (const serial of hogs) await ask(`${shard}/give/send`, bytes(serial + inputs.stop));
    // The object ends itself when nothing waits for it: nothing is
    // asked of it but what it says of its memory, until it is another.
    let after = null;
    for (const until = Date.now() + 30_000; after === null && Date.now() < until; ) {
      await sleep(250);
      const watched = await ask(`${shard}/watch`);
      if (watched.memory !== grown.memory && watched.open) after = watched;
    }
    const ended_after_ms = after === null ? null : Date.now() - began;
    const counted_after = await count(shard);
    const last = await ask(`${shard}/watch`);
    result.restart = {
      hogs: HOGS,
      memory_at_open_mib: mib(opened.memory_bytes),
      grown_memory_mib: mib(grown.memory_bytes),
      grown_held_mib: mib(grown.held),
      restarted: after !== null,
      seen_after_ms: ended_after_ms,
      memory_after_mib: after === null ? null : mib(last.memory_bytes),
      held_after_mib: after === null ? null : mib(last.held),
      // The count as the request's actor ended with it: one, as `inc`
      // made it before the hogs.
      count: counted,
      went_on: counted_after === counted,
    };
    if (!result.restart.restarted || !result.restart.went_on || last.memory_bytes >= grown.memory_bytes) wrong += 1;
  } finally {
    await ask(`${shard}/clear`);
  }
  console.log(JSON.stringify(result.restart, null, 2));
}

await keep(as, result);
if (wrong > 0) process.exit(1);
