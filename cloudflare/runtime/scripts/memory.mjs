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
// - `shapes`: when the object gives its memory back, and what that
//   costs (`platform.md` §41), over shapes of load, each in a shard of
//   its own that a client asks its durable counter meanwhile:
//   `spike`, volatile actors that hold lists and are all ended: the
//   object ends itself; `bystander`, the same with one left alive: it
//   does not, while that one lives, and does when it has ended;
//   `durable`, durable actors that wait and are dropped from memory: it
//   ends itself, and they are all there; `binaries`, volatile actors
//   that hold binaries; `ceiling`, a memory past the ceiling with
//   volatile actors alive, which is ended with them.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run memory -- [full] [restart] [shapes] [--save[=AS]]
//
// Without a part, all.
import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

const given = process.argv.slice(2);
const as = saving(given, "memory");
const parts = ["full", "restart", "shapes"].filter((part) => given.includes(part));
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
async function activate(shard, open = inputs.open) {
  for (const module of inputs.load) await ask(`${shard}/call/load`, bytes(module));
  const opened = await ask(`${shard}/call/open`, bytes(open));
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

if (doing("shapes")) {
  /** One shape: `actors` of `spawn` in a shard opened with `open`,
   *  then `then`, which is given their serials and says which are
   *  left, and whether the object is to end itself after it. */
  const shape = async (name, { open = inputs.open, spawn, actors, then, ends }) => {
    const shard = named(name);
    const said = { shape: name };
    /** A client that asks the counter, one request after another. */
    const client = { requests: 0, failed: 0, longest_ms: 0, stop: false };
    const asks = async (how) => {
      while (!client.stop) {
        const began = performance.now();
        try {
          const answer = await ask(`${shard}/request`, bytes(inputs.ask), 20_000);
          // An actor that ended otherwise than the first did not answer.
          if (answer.result !== 0 || answer.how !== how) client.failed += 1;
        } catch {
          client.failed += 1;
        }
        client.requests += 1;
        client.longest_ms = Math.max(client.longest_ms, Math.round(performance.now() - began));
        await sleep(50);
      }
    };
    let asking = Promise.resolve();
    try {
      await activate(shard, open);
      const counted = await count(shard);
      asking = asks((await ask(`${shard}/request`, bytes(inputs.ask))).how);
      const serials = [];
      for (let nth = 0; nth < actors; nth += 1) {
        const answer = await ask(`${shard}/give/spawn`, bytes(spawn));
        if (answer.result < 0) throw new Error(`the actor ${nth} was refused: ${answer.result}`);
        serials.push(answer.output);
      }
      const grown = await ask(`${shard}/watch`);
      Object.assign(said, { actors, grown_memory_mib: mib(grown.memory_bytes), grown_held_mib: mib(grown.held), volatile: grown.volatile });
      /** Watches until the memory is another, for `ms`: what it is then. */
      const another = async (from, ms) => {
        for (const until = Date.now() + ms; Date.now() < until; ) {
          await sleep(250);
          const watched = await ask(`${shard}/watch`).catch(() => null);
          if (watched !== null && watched.memory !== from.memory && watched.open) return watched;
        }
        return null;
      };
      const began = Date.now();
      const left = await then({ shard, serials, grown, another, said });
      const after = left.after !== undefined ? left.after : await another(grown, ends ? 30_000 : 8_000);
      const last = await ask(`${shard}/watch`);
      Object.assign(said, {
        restarted: after !== null,
        seen_after_ms: after === null ? null : Date.now() - began,
        memory_after_mib: mib(last.memory_bytes),
        held_after_mib: mib(last.held),
        actors_after: last.fill?.actors ?? null,
        went_on: (await count(shard)) === counted,
      });
      if (said.restarted !== ends || !said.went_on || (left.alive !== undefined && said.actors_after !== left.alive)) wrong += 1;
    } finally {
      client.stop = true;
      await asking;
      Object.assign(said, { client_requests: client.requests, client_failed: client.failed, client_longest_ms: client.longest_ms });
      await ask(`${shard}/clear`).catch(() => undefined);
    }
    // A request that fails is one the client must make again: none may.
    if (said.client_failed > 0) wrong += 1;
    console.log(JSON.stringify(said));
    return said;
  };
  const stop = (shard, serial) => ask(`${shard}/give/send`, bytes(serial + inputs.stop));
  const stopAll = async ({ shard, serials }) => {
    for (const serial of serials) await stop(shard, serial);
    return { alive: 1 };
  };
  result.shapes = [];
  // A spike that ends: every actor of it is ended.
  result.shapes.push(await shape("spike", { spawn: inputs.hold, actors: HOGS, then: stopAll, ends: true }));
  // A shard that stays large, and then a spike with one actor left: the
  // object does not end while a volatile actor lives.
  result.shapes.push(
    await shape("bystander", {
      spawn: inputs.hold,
      actors: HOGS,
      ends: true,
      then: async ({ shard, serials, grown, another, said }) => {
        said.restarted_while_all_lived = (await another(grown, 4_000)) !== null;
        const [bystander, ...rest] = serials;
        for (const serial of rest) await stop(shard, serial);
        const early = await another(grown, 8_000);
        const kept = await ask(`${shard}/watch`);
        Object.assign(said, { restarted_with_one_alive: early !== null, memory_with_one_alive_mib: mib(kept.memory_bytes), held_with_one_alive_mib: mib(kept.held) });
        // It is there, and ends when it is told.
        said.bystander_told = (await stop(shard, bystander)).result;
        if (said.restarted_while_all_lived || said.restarted_with_one_alive || said.bystander_told < 0) wrong += 1;
        return { alive: 1 };
      },
    }),
  );
  // Durable actors that wait are dropped from memory after ten
  // seconds, and the object ends itself: they are all there afterwards.
  result.shapes.push(
    await shape("durable", {
      open: inputs.open_soon,
      spawn: inputs.keep,
      actors: 250,
      ends: true,
      then: async () => ({ alive: 251 }),
    }),
  );
  // Large binaries.
  result.shapes.push(await shape("binaries", { spawn: inputs.swell, actors: 40, then: stopAll, ends: true }));
  // Past the ceiling the object ends itself with what is alive.
  result.shapes.push(
    await shape("ceiling", {
      spawn: inputs.hold,
      actors: HOGS,
      ends: true,
      // The mark when they are all there: one set before would end
      // the object while they are spawned.
      then: async ({ shard, grown, another }) => {
        await ask(`${shard}/mark?floor=${32 << 20}&ratio=2&ceiling=${48 << 20}`);
        return { alive: 1, after: await another(grown, 30_000) };
      },
    }),
  );
}

await keep(as, result);
if (wrong > 0) process.exit(1);
