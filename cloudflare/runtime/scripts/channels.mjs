// Shards that send to each other in Durable Objects (contract 08 §11,
// specification §10.2, docs/ravm/platform.md §23). Three shards of this
// run alone, with the actors of `modules/far.rasm`: gathers that are fed
// numbers from another shard and end at one that is not the next, and
// actors that monitor a prey of another shard or are linked with it.
// What they say at the end is held against what the runtime without Wasm
// gave for the same (`transcript -- channels COUNT`).
//
// - `carry`: the calls between the shards are made to fail, to lose
//   their answer, to come twice and to bring a batch late, by a list of
//   faults from the seed for each shard, and the objects are ended
//   meanwhile.
// - `outbox`: a shard commits messages for another while none of its
//   calls is made, and its object is ended. Nothing is asked of it
//   after: its alarm brings it back, and its next life sends.
//   Then a shard that is not in memory is sent a batch as the first
//   event of its life, and nothing is asked of it either.
// - `cut`: a shard reaches another by none of its calls for some
//   seconds (specification §10.4): its records stay, it says since when
//   the other was not reached, and when the calls go through again
//   everything arrives, once.
// - `cost`: what a message between two shards costs, without faults: the
//   time, the calls, and the rows each side wrote.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run channels -- [carry] [outbox] [cut] [cost] [SEED] [--save[=AS]]
//
// Without a part, all of them. An actor learns the Pid of an actor of
// another shard in a message, and a host has none to give: the script
// sends the first in a batch of a shard of its own, the herald, through
// the door (`POST /shard/NAME/deliver`).
import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

const given = process.argv.slice(2);
const as = saving(given, "channels");
const parts = ["carry", "outbox", "cut", "cost"].filter((part) => given.includes(part));
const doing = (part) => parts.length === 0 || parts.includes(part);
const seed = Number(given.find((word) => /^[0-9]+$/.test(word)) ?? Date.now() % 1_000_000);

/** How many numbers a gather is fed. */
const COUNT = 400;
const inputs = transcript("channels", String(COUNT));
const FAULTS = ["lose", "forget", "twice", "late"];

/** How far the clock of an object may be from this one's. */
const CLOCKS_MS = 10_000;

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** Numbers from the seed, each below `below`. */
let state = BigInt(seed) + 0x9e3779b97f4a7c15n;
function below(n) {
  state = (state * 6364136223846793005n + 1442695040888963407n) & 0xffffffffffffffffn;
  return Number((state >> 33n) % BigInt(n));
}

/** A request to the door that is made again when it fails: an object
 *  that was ended fails the calls that were under way. Each try has a
 *  minute, and all of them two. */
async function again(path, body, tries = 20) {
  const until = Date.now() + 120_000;
  for (let tried = 1; ; tried += 1) {
    try {
      return await ask(path, body, 60_000);
    } catch (error) {
      if (tried === tries || Date.now() >= until) throw error;
      await sleep(100 * tried);
    }
  }
}

/** Three shards of this run, opened, each told which object is which
 *  shard; the herald is a shard of the table that has no object. */
async function shards() {
  const base = named("far");
  const paths = [1, 2, 3].map((index) => `${base}-${index}`);
  const table = Object.fromEntries(paths.map((path, at) => [at + 1, path.slice("/shard/".length)]));
  table[inputs.herald] = `${base.slice("/shard/".length)}-herald`;
  for (const [at, path] of paths.entries()) {
    for (const module of inputs.load) await ask(`${path}/call/load`, bytes(module));
    const opened = await ask(`${path}/call/open`, bytes(inputs.open[at]));
    if (opened.result < 0) throw new Error(`open was refused: ${opened.result}`);
    await ask(`${path}/peers`, JSON.stringify(table));
  }
  return { paths, told: [0, 0, 0] };
}

async function clear({ paths }) {
  for (const path of paths) await again(`${path}/clear`).catch(() => {});
}

/** Spawns from outside in the shard at `at`: the serial. */
async function spawn(net, at, input) {
  const spawned = await again(`${net.paths[at]}/give/spawn`, bytes(input));
  if (spawned.result < 0) throw new Error(`a spawn was refused: ${spawned.result}`);
  return new DataView(bytes(spawned.output).buffer).getBigUint64(0, true);
}

/** The herald tells the actor `serial` of the shard at `at` the Pid of
 *  the actor `of` of the shard at `shard`: one record of its channel,
 *  given again until it is answered. */
async function tell(net, at, serial, shard, of) {
  net.told[at] += 1;
  const { batch } = transcript("herald", String(at + 1), String(net.told[at]), String(serial), String(shard + 1), String(of));
  for (let tried = 1; ; tried += 1) {
    const answer = await again(`${net.paths[at]}/deliver`, bytes(batch));
    if (answer.result === 0) return;
    if (tried === 40) throw new Error(`the herald's batch was refused: ${answer.result}`);
    await sleep(100);
  }
}

/** Starts the actor `actor` and what sends to it, the n-th of them. */
async function start(net, actor, nth) {
  const counted = actor.name.startsWith("w");
  const serial = await spawn(net, actor.at, actor.spawn);
  const other = await spawn(net, actor.from, counted ? inputs.prey : nth % 2 === 0 ? inputs.feed : inputs.burst);
  if (!counted) {
    await tell(net, actor.from, other, actor.at, serial);
    return null;
  }
  await tell(net, actor.at, serial, actor.from, other);
  return other;
}

/** Ends the prey `serial` of the shard at `at` with a message. */
async function stop(net, at, serial) {
  const input = new Uint8Array(8 + inputs.stop.length / 2);
  new DataView(input.buffer).setBigUint64(0, serial, true);
  input.set(bytes(inputs.stop), 8);
  const sent = await again(`${net.paths[at]}/give/send`, input);
  if (sent.result < 0) throw new Error(`a prey was not sent to: ${sent.result}`);
}

/** What the actor says now, as a request that asks it ends with it. */
async function said(net, actor) {
  const answer = await again(`${net.paths[actor.at]}/request`, bytes(actor.said));
  return answer.reason ?? `refused: ${answer.result}`;
}

/** Asks the actors until each says what the runtime without Wasm gave,
 *  or `ms` have passed: what each said last where it differs. */
async function arrived(net, actors, ms) {
  const until = Date.now() + ms;
  const differs = {};
  for (const actor of actors) {
    for (;;) {
      const last = await said(net, actor);
      if (last === inputs.expected[actor.name]) break;
      if (Date.now() >= until) {
        differs[actor.name] = { said: last, expected: inputs.expected[actor.name] };
        break;
      }
      await sleep(250);
    }
  }
  return differs;
}

/** What the actors say that is not what the runtime without Wasm gave,
 *  asked once: for the end, when nothing is under way, so that what came
 *  twice after an actor first said the right thing is seen. */
async function settled(net, actors) {
  const differs = {};
  for (const actor of actors) {
    const last = await said(net, actor);
    if (last !== inputs.expected[actor.name]) differs[actor.name] = { said: last, expected: inputs.expected[actor.name] };
  }
  return differs;
}

/** Waits until no shard has anything for another, and gives what the
 *  channels of each memory did. */
async function drained(net, ms = 60_000) {
  const until = Date.now() + ms;
  for (;;) {
    const watched = [];
    const pending = [];
    for (const path of net.paths) {
      await again(`${path}/settle`);
      watched.push(await again(`${path}/watch`));
      // The channels that hold records, as the shard itself names them:
      // two numbers of what it dropped, and four bytes for each.
      const named = bytes((await again(`${path}/call/channels`)).output);
      let at = 0;
      for (let numbers = 0; numbers < 2; numbers += 1) while (named[at++] >= 0x80);
      pending.push((named.length - at) / 4);
    }
    if (pending.every((count) => count === 0) || Date.now() >= until) {
      return {
        pending,
        dropped: watched.map((watch) => `${watch.channels.dropped}+${watch.channels.rejected}`),
        carried: watched.map((watch) => watch.carried),
        written: watched.map((watch) => watch.written),
      };
    }
    await sleep(500);
  }
}

const result = { ...(await about()), seed, count: COUNT };
const wrong = [];

if (doing("carry")) {
  const net = await shards();
  try {
    /** What the channels of the memories that are gone did. */
    const sum = { calls: 0, failed: 0, refused: 0, answered: 0, taken: 0, turned_away: 0 };
    const add = (carried) => Object.keys(sum).forEach((key) => (sum[key] += carried[key]));
    let faults = 0;
    /** Gives the shard at `at` faults for its next calls. */
    const fault = async (at) => {
      const list = Array.from({ length: 6 + below(6) }, () => FAULTS[below(FAULTS.length)]);
      faults += list.length;
      await again(`${net.paths[at]}/network`, JSON.stringify(list));
    };
    /** Ends the object of the shard at `at`, with what it has under
     *  way, and gives its next life faults of its own. */
    const end = async (at) => {
      add((await again(`${net.paths[at]}/watch`)).carried);
      await again(`${net.paths[at]}/end`);
      await fault(at);
    };
    for (const at of net.paths.keys()) await fault(at);
    const preys = [];
    let ended = 0;
    for (const [nth, actor] of inputs.actors.entries()) {
      const prey = await start(net, actor, nth);
      if (prey !== null) preys.push([actor.from, prey]);
      if (below(3) === 0) {
        await end(below(3));
        ended += 1;
      }
    }
    for (let round = 0; round < 8; round += 1) {
      await sleep(50 + below(300));
      await end(below(3));
      ended += 1;
    }
    for (const [at, serial] of preys) await stop(net, at, serial);
    const first = await arrived(net, inputs.actors, 120_000);
    const rest = await drained(net);
    const differs = { ...first, ...(await settled(net, inputs.actors)) };
    rest.carried.forEach(add);
    result.carry = { faults, ended, differs, pending: rest.pending, dropped: rest.dropped, carried: sum };
    if (Object.keys(differs).length > 0) wrong.push(`carry: ${JSON.stringify(differs)}`);
    if (rest.pending.some((count) => count > 0)) wrong.push(`carry: channels are left with records: ${rest.pending}`);
    if (rest.dropped.some((count) => count !== "0+0")) wrong.push(`carry: messages were dropped: ${rest.dropped}`);
    if (sum.failed === 0 || sum.answered === 0) wrong.push(`carry: no call failed, or none was answered: ${JSON.stringify(sum)}`);
  } finally {
    await clear(net);
  }
}

if (doing("outbox")) {
  const net = await shards();
  try {
    const [actor] = inputs.actors;
    await ask(`${net.paths[actor.from]}/network`, JSON.stringify(["hold"]));
    await start(net, actor, 0);
    await again(`${net.paths[actor.from]}/settle`);
    const before = await ask(`${net.paths[actor.from]}/watch`);
    const held = await said(net, actor);
    const { ended } = await ask(`${net.paths[actor.from]}/end`);
    const began = Date.now();
    // Nothing is asked of the sender from here on.
    const differs = await arrived(net, [actor], 120_000);
    result.outbox = {
      calls_before: before.carried.answered,
      waiting_before: before.channels.peers.length,
      said_before: held,
      ended,
      arrived_after_ms: Date.now() - began,
      differs,
    };
    if (before.carried.answered !== 0 || before.channels.peers.length === 0) wrong.push("outbox: the sender did not hold its records");
    if (held === inputs.expected[actor.name]) wrong.push("outbox: everything had arrived before the object was ended");
    if (Object.keys(differs).length > 0) wrong.push(`outbox: ${JSON.stringify(differs)}`);
  } finally {
    await clear(net);
  }
}

// A shard that is not in memory, with an actor to recover, is sent a
// batch as the first event of its life: nothing is asked of it, and the
// sender is answered without waiting for a call to be given up.
if (doing("outbox")) {
  const net = await shards();
  try {
    const [actor] = inputs.actors;
    const gather = await spawn(net, actor.at, actor.spawn);
    const feeder = await spawn(net, actor.from, inputs.feed);
    await again(`${net.paths[actor.at]}/settle`);
    await again(`${net.paths[actor.at]}/end`);
    const began = Date.now();
    await tell(net, actor.from, feeder, actor.at, gather);
    let answered = 0;
    while (answered === 0 && Date.now() - began < 20_000) {
      await sleep(50);
      answered = (await again(`${net.paths[actor.from]}/watch`)).carried.answered;
    }
    const ms = Date.now() - began;
    const differs = await arrived(net, [actor], 120_000);
    result.asleep = { answered_after_ms: ms, differs };
    if (answered === 0 || ms > 10_000) wrong.push(`asleep: the sender was not answered in time: ${ms} ms`);
    if (Object.keys(differs).length > 0) wrong.push(`asleep: ${JSON.stringify(differs)}`);
  } finally {
    await clear(net);
  }
}

// The network between two shards is cut, and mended.
if (doing("cut")) {
  const net = await shards();
  try {
    const [actor] = inputs.actors;
    const from = net.paths[actor.from];
    const cut = Date.now();
    await ask(`${from}/network`, JSON.stringify(["cut"]));
    await start(net, actor, 0);
    await again(`${from}/settle`);
    // Long enough for calls to fail, and to be made again.
    await sleep(4_000);
    const during = await again(`${from}/watch`);
    const held = await said(net, actor);
    const stalled = during.channels.stalled.find(({ peer }) => peer === actor.at + 1);
    if (stalled === undefined || stalled.failures < 2 || stalled.since < cut - CLOCKS_MS || stalled.since > Date.now() + CLOCKS_MS) {
      wrong.push(`cut: the sender does not say that the other shard is not reached: ${JSON.stringify(during.channels.stalled)}`);
    }
    if (during.carried.answered !== 0) wrong.push("cut: a call was answered through the cut");
    if (held === inputs.expected[actor.name]) wrong.push("cut: everything had arrived through the cut");
    // Mended: the sender is told nothing, and calls again by itself.
    await ask(`${from}/network`, JSON.stringify([]));
    const mended = Date.now();
    const early = await arrived(net, [actor], 120_000);
    const ms = Date.now() - mended;
    const rest = await drained(net);
    const differs = { ...early, ...(await settled(net, [actor])) };
    const after = await again(`${from}/watch`);
    result.cut = {
      cut_ms: mended - cut,
      calls_failed: during.carried.failed,
      stalled,
      said_during: held,
      arrived_after_ms: ms,
      stalled_after: after.channels.stalled,
      pending: rest.pending,
      dropped: rest.dropped,
      differs,
    };
    if (Object.keys(differs).length > 0) wrong.push(`cut: ${JSON.stringify(differs)}`);
    if (after.channels.stalled.length > 0) wrong.push(`cut: a channel is still said to be stalled: ${JSON.stringify(after.channels.stalled)}`);
    if (rest.pending.some((count) => count > 0)) wrong.push(`cut: channels are left with records: ${rest.pending}`);
    if (rest.dropped.some((count) => count !== "0+0")) wrong.push(`cut: messages were dropped: ${rest.dropped}`);
  } finally {
    await clear(net);
  }
}

if (doing("cost")) {
  result.cost = {};
  // A feed sends each number in a turn of its own, a burst all in one.
  for (const [nth, how] of ["feed", "burst"].entries()) {
    const net = await shards();
    try {
      const actor = inputs.actors[nth];
      const first = await drained(net);
      const began = Date.now();
      await start(net, actor, nth);
      const early = await arrived(net, [actor], 120_000);
      const ms = Date.now() - began;
      const rest = await drained(net);
      const differs = { ...early, ...(await settled(net, [actor])) };
      const [from, to] = [actor.from, actor.at];
      const wrote = (at, field) => rest.written[at][field] - first.written[at][field];
      result.cost[how] = {
        messages: COUNT + 1,
        ms,
        calls: rest.carried[from].calls,
        batch_bytes: rest.carried[from].bytes,
        sender: { rows_written: wrote(from, "rows_written"), rows_read: wrote(from, "rows_read"), commits: wrote(from, "commits") },
        receiver: { rows_written: wrote(to, "rows_written"), rows_read: wrote(to, "rows_read"), commits: wrote(to, "commits") },
      };
      if (Object.keys(differs).length > 0) wrong.push(`cost ${how}: ${JSON.stringify(differs)}`);
    } finally {
      await clear(net);
    }
  }
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) process.exit(1);
