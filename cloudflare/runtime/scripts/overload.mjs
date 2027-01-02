// Overload (contract 10 §3, docs/ravm/platform.md §38): a shard whose
// actors wait long for a slice is relieved of new work from outside,
// and of nothing else.
//
// - A shard is held overloaded by an actor of the priority `max` that
//   computes, beside one of the priority `normal` that so gets no
//   slice. While that lasts, a request, a send and a start through the
//   gateway are answered `503` `overloaded` with `Retry-After: 1`, and
//   make no row; a placement goes to another shard; what the key with
//   `admin` asks at the door is taken, and so is `{upgrade, Release}`
//   through the gateway, which ends the two.
// - Another shard answers meanwhile as it does otherwise.
// - When the load is gone the shard answers again, within the time the
//   gateway goes by what it was told, and a tally on it has what was
//   added by the requests that were answered, and no more.
// - Then the shard is loaded with requests that compute, at several
//   times what it carries, with the marks of the contract and with
//   lower ones: what is answered and how soon, what is refused and how
//   soon, and how long the actor that waited longest had no slice.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run overload -- [--seconds=N] [--times=A,B,…] [--save[=AS]]
//
// It needs a deployment whose shards are open and have the modules
// `modules/room.rasm` and `modules/tally.rasm` (`npm run bootstrap`).
// What it starts ends by itself if the run dies.
import { about, ask as asks, homes, keep, reach, saving } from "./door.mjs";

const words = process.argv.slice(2);
const as = saving(words, "overload");
const option = (name, otherwise) => words.find((word) => word.startsWith(`--${name}=`))?.slice(name.length + 3) ?? otherwise;
/** How long the shard is loaded at each size, and the sizes: how many
 *  times the requests it answers one after the other. */
const SECONDS = Number(option("seconds", "4"));
const TIMES = option("times", "2,8").split(",").map(Number);
const url = new URL(process.env.RUNTIME_URL);
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** The marks of the contract (§3.2): how long an actor has had no
 *  slice, and how many are runnable; and for how long the gateway goes
 *  by what a shard said (§3.4), in milliseconds (`src/shard.ts`,
 *  `src/gateway.ts`). */
const MARKS = { wait: 2_000, clear: 500, runnable: 16 };
const TRUST_MS = 1_000;
/** The marks of the test: a shard is overloaded sooner, so that the
 *  run is short. */
const LOW = { wait: 300, clear: 100, runnable: 16 };
/** The steps of a request that computes. */
const STEPS = 200_000;
/** The tally of the test, and the shard that is loaded is the one of
 *  its name. */
const TALLY = "c9";

/** A call at the door. An object that a deploy of an earlier part of
 *  the suite has replaced fails the call that finds it so, which then
 *  did nothing (`platform.md` §9.2): it is made again. */
async function ask(path, body) {
  for (let tries = 0; ; tries += 1) {
    try {
      return await asks(path, body);
    } catch (error) {
      if (tries >= 20 || !/code was updated|Durable Object reset/.test(String(error))) throw error;
      await sleep(250);
    }
  }
}

const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);

/** One request to the gateway: its status, its answer, its
 *  `Retry-After`, the shard the answer names, and how long it took. */
async function gateway(path, json) {
  const began = performance.now();
  try {
    const response = await reach(new URL(`/gateway/${path}`, url), {
      method: "POST",
      headers: { Authorization: `Bearer ${process.env.RUNTIME_TOKEN}` },
      body: JSON.stringify(json),
      signal: AbortSignal.timeout(60_000),
    });
    const answer = await response.json().catch(() => null);
    return { status: response.status, answer, retry: response.headers.get("Retry-After"), ms: performance.now() - began };
  } catch (error) {
    return { status: 0, answer: { error: String(error) }, retry: null, ms: performance.now() - began };
  }
}

const text = (string) => [string.length, ...new TextEncoder().encode(string)];
/** The input of `ravm_spawn` for an actor that computes until it is
 *  told: of a priority, volatile, no arguments (contract 07 §3.4). */
const hog = (priority) => Uint8Array.from([...text("room"), ...text("hog"), priority, 0, 0]);
const [MAX, NORMAL] = [0, 2];
const upgrade = { message: { tuple: [{ atom: "upgrade" }, 1] } };
const overloaded = ({ status, answer, retry }) => status === 503 && answer?.error === "overloaded" && retry === "1";
const median = (numbers) => [...numbers].sort((one, other) => one - other)[Math.floor(numbers.length / 2)] ?? null;
const decile = (numbers) => [...numbers].sort((one, other) => one - other)[Math.floor(numbers.length * 0.9)] ?? null;
const round = (ms) => (ms === null ? null : Math.round(ms * 10) / 10);
const total = (answered) => answered.answer?.reason?.tuple?.[1];

/** Asks until `holds` of what `what` gives, for `tries` fifths of a
 *  second: the last it gave. */
async function until(what, holds, tries = 50) {
  let last;
  for (let nth = 0; nth < tries; nth += 1) {
    last = await what().catch(() => undefined);
    if (last !== undefined && holds(last)) return last;
    await sleep(200);
  }
  return last;
}

const result = await about();
const home = await homes();
const { registry } = await ask("/registry");
const busy = home(TALLY);
const number = registry.shards.find(({ name }) => `/shard/${name}` === busy).number;
/** A name of another shard: a request is routed by it, and needs no
 *  actor of that name. */
const calm = Array.from({ length: 64 }, (_, nth) => `calm-${nth}`).find((name) => home(name) !== busy);
if (calm === undefined) {
  console.error("the slot table has one shard for every name: nothing is shown of the others");
  process.exit(1);
}
result.shards = { loaded: busy, other: home(calm) };

const watch = async () => (await ask(`${busy}/watch`)).load;
/** Whether a shard is at rest by what it says: one that is not in
 *  memory says nothing, and has nothing runnable. */
const atRest = (load) => load === null || load?.runnable === 0;
const strain = ({ wait, clear, runnable }) => ask(`${busy}/strain?wait=${wait}&clear=${clear}&runnable=${runnable}`);
/** A request that computes. One that was answered and did not end as
 *  it must is no answer: its status is 0, which no check takes. */
const work = async (name) => {
  const asked = await gateway(`${name}/request`, { module: "room", function: "work", args: [STEPS] });
  return asked.status === 200 && asked.answer?.reason?.atom !== "done" ? { ...asked, status: 0 } : asked;
};
const add = (k) => gateway(`${TALLY}/request`, { module: "tally", function: "add", args: [{ atom: TALLY }, k] });
const stop = (name) => gateway(`${name}/send`, { message: { atom: "stop" } });
const serialOf = (given) => BigInt(`0x${given.output.match(/../g).reverse().join("")}`);

/** The actors that were started and are to end: by their addresses. */
const started = [];
let tallied = false;

try {
  // Both objects as they are now, after what the parts before did.
  await ask(`${busy}/watch`);
  await ask(`${home(calm)}/watch`);
  // What an earlier run left of the tally.
  await until(() => stop(TALLY), ({ status }) => status === 404, 40);
  await strain(MARKS);
  const begun = await gateway(`${TALLY}/start`, { module: "tally", function: "start", args: [{ atom: TALLY }], durable: true });
  expect(begun.status === 200, `the tally is started: ${begun.status} ${JSON.stringify(begun.answer)}`);
  tallied = begun.status === 200;
  const first = await add(1);
  expect(first.status === 200 && total(first) === 1, `the tally counts before the load: ${first.status} ${JSON.stringify(first.answer)}`);
  let added = 1;

  // What the two shards take when nothing loads them.
  const alone = { loaded: [], other: [] };
  for (let nth = 0; nth < 10; nth += 1) {
    const [here, there] = [await work(TALLY), await work(calm)];
    expect(here.status === 200 && there.status === 200 && here.answer.reason?.atom === "done", `a request that computes is answered: ${here.status} ${there.status} ${JSON.stringify(here.answer)}`);
    alone.loaded.push(here.ms);
    alone.other.push(there.ms);
  }
  const rested = await watch();
  expect(rested !== null && rested.runnable === 0 && rested.since === -1 && rested.overloaded === false, `a shard at rest says that nothing is runnable: ${JSON.stringify(rested)}`);

  // Held overloaded: an actor that computes before all others, and one
  // that waits for a slice behind it.
  // An object that a deploy of an earlier part replaced between the
  // two loses the first, which is volatile, and the second alone
  // overloads nothing: what is left is ended, and both are started
  // again.
  let held;
  for (let tries = 0; tries < 3; tries += 1) {
    await strain(LOW);
    const victim = await ask(`${busy}/give/spawn`, hog(NORMAL));
    const tyrant = await ask(`${busy}/give/spawn`, hog(MAX));
    expect(victim.result >= 0 && tyrant.result >= 0, `the two actors are started through the door: ${victim.result} ${tyrant.result}`);
    for (const given of [victim, tyrant]) if (given.result >= 0) started.push(`${number}.${serialOf(given)}`);
    held = await until(watch, (load) => load?.overloaded === true || (load?.runnable ?? 0) < 2, 10);
    if (held !== undefined && held !== null && held.runnable >= 2) break;
    // One that was not told to end is kept, to be told at the end.
    const left = [];
    for (const address of started) {
      const told = await gateway(`${address}/send`, upgrade);
      if (told.status !== 200 && told.status !== 404) left.push(address);
    }
    started.splice(0, started.length, ...left);
    const rest = await until(watch, atRest);
    expect(atRest(rest), `the shard comes to rest before the two are started again: ${JSON.stringify(rest)}`);
  }
  held = await until(watch, (load) => load?.overloaded === true);
  expect(held?.overloaded === true && held.runnable >= 2 && held.since >= 0, `the shard says that it is overloaded: ${JSON.stringify(held)}`);
  const before = await ask(`${busy}/watch`);

  // What the gateway refuses for it, and how soon.
  const refusals = [];
  for (let nth = 0; nth < 6; nth += 1) {
    const asked = [await work(TALLY), await add(1), await stop(TALLY), await gateway(`${TALLY}/start`, { module: "tally", function: "start", args: [{ atom: TALLY }], durable: true })];
    expect(asked.every(overloaded), `a request, a send and a start of an overloaded shard are refused as overloaded, to be asked again in a second: ${asked.map(({ status, answer, retry }) => `${status} ${answer?.error} ${retry}`).join(", ")}`);
    refusals.push(...asked.map(({ ms }) => ms));
    await sleep(150);
  }
  const after = await ask(`${busy}/watch`);
  expect(after.load.turned > before.load.turned && after.load.turned - before.load.turned < 24, `the shard refuses some of it itself, and the gateway the rest without asking: ${before.load.turned} ${after.load.turned}`);

  // A placement goes elsewhere, and another shard answers as ever.
  const placed = [];
  for (let nth = 0; nth < 3; nth += 1) {
    const put = await gateway("start", { module: "room", function: "wait", durable: true });
    expect(put.status === 200 && put.answer.shard !== number, `a placement is not on the overloaded shard: ${put.status} ${JSON.stringify(put.answer)}`);
    if (put.status === 200) placed.push(put.answer.address);
  }
  const beside = [];
  for (let nth = 0; nth < 10; nth += 1) {
    const there = await work(calm);
    expect(there.status === 200, `another shard answers while one is overloaded: ${there.status} ${JSON.stringify(there.answer)}`);
    beside.push(there.ms);
  }
  // The door takes what the key with `admin` asks.
  const found = await ask(`${busy}/give/whereis`, Uint8Array.from(text(TALLY)));
  expect(found.result >= 0, `the door of an overloaded shard takes a call: ${found.result}`);
  const still = await watch();
  expect(still?.overloaded === true, `the shard is overloaded all the while: ${JSON.stringify(still)}`);

  // `{upgrade, Release}` is taken, and ends the two.
  for (const address of [...started].reverse()) {
    const told = await gateway(`${address}/send`, upgrade);
    expect(told.status === 200, `a message to go to a release is taken by an overloaded shard: ${told.status} ${JSON.stringify(told.answer)}`);
  }
  const relieved = performance.now();
  const clear = await until(watch, atRest);
  expect(atRest(clear), `the shard comes to rest when the two have ended: ${JSON.stringify(clear)}`);
  started.length = 0;
  // It answers again with no call of its own, when the gateway asks.
  const again = await until(() => work(TALLY), ({ status }) => status === 200, 20);
  const back = performance.now() - relieved;
  expect(again?.status === 200 && back < TRUST_MS + 2_000, `the shard answers again within the time the gateway goes by what it was told: ${again?.status} after ${Math.round(back)} ms`);
  const second = await add(2);
  added += second.status === 200 ? 2 : 0;
  expect(second.status === 200 && total(second) === added, `the tally has what the answered requests added, and nothing of those refused: ${JSON.stringify(second.answer)} of ${added}`);
  for (const address of placed) await stop(address);
  result.held = {
    marks: LOW,
    refused: refusals.length,
    refusal_ms: { median: round(median(refusals)), ninth_decile: round(decile(refusals)) },
    by_the_shard: after.load.turned - before.load.turned,
    other_shard_ms: { alone: round(median(alone.other)), beside: round(median(beside)) },
    answers_again_ms: Math.round(back),
  };
  result.alone_ms = { median: round(median(alone.loaded)), ninth_decile: round(decile(alone.loaded)) };

  // Loaded with requests that compute: so many under way at once, for
  // some seconds, with the marks of the contract and with low ones.
  result.loaded = [];
  for (const marks of [MARKS, LOW]) {
    await strain(marks);
    for (const times of TIMES) {
      const answered = [];
      const refused = [];
      const others = [];
      const calmly = [];
      let lag = 0;
      let runnable = 0;
      const ends = Date.now() + SECONDS * 1000;
      // Requests at a rate, whatever becomes of those before: so many
      // times what the shard answers one after the other.
      const every = median(alone.loaded) / times;
      const clients = async () => {
        const asked = [];
        const began = performance.now();
        for (let nth = 0; Date.now() < ends; nth += 1) {
          asked.push(
            work(TALLY).then((one) => {
              if (one.status === 200) answered.push(one.ms);
              else if (overloaded(one)) refused.push(one.ms);
              else others.push(`${one.status} ${JSON.stringify(one.answer)}`);
            }),
          );
          await sleep(Math.max(0, began + (nth + 1) * every - performance.now()));
        }
        await Promise.all(asked);
      };
      // The tally is added to meanwhile, and another shard asked.
      let sum = 0;
      let replaced = 0;
      const adder = async () => {
        while (Date.now() < ends) {
          const one = await add(1);
          if (one.status === 200) sum += 1;
          else if (!overloaded(one)) others.push(`add: ${one.status} ${JSON.stringify(one.answer)}`);
          await sleep(50);
        }
      };
      const beside = async () => {
        while (Date.now() < ends) {
          const there = await work(calm);
          if (there.status === 200) calmly.push(there.ms);
          // An object a deploy of an earlier part replaced fails the
          // request that finds it so, which did nothing (`ask` above).
          else if (/code was updated|Durable Object reset/.test(JSON.stringify(there.answer))) replaced += 1;
          else others.push(`other shard: ${there.status} ${JSON.stringify(there.answer)}`);
          await sleep(50);
        }
      };
      const watcher = async () => {
        while (Date.now() < ends) {
          const load = await watch().catch(() => null);
          if (load !== null && load.since >= 0) lag = Math.max(lag, Date.now() - load.since);
          runnable = Math.max(runnable, load?.runnable ?? 0);
          await sleep(100);
        }
      };
      await Promise.all([clients(), adder(), beside(), watcher()]);
      added += sum;
      expect(replaced <= 2, `the other shard was replaced under a request ${replaced} times`);
      expect(others.length === 0, `a loaded shard answers or refuses for overload, and the other answers: ${others.slice(0, 3).join("; ")} (${others.length})`);
      const settled = await until(watch, atRest, 300);
      expect(atRest(settled), `the shard comes to rest after ${times} times its load: ${JSON.stringify(settled)}`);
      result.loaded.push({
        marks,
        times,
        seconds: SECONDS,
        asked: answered.length + refused.length + others.length,
        answered: answered.length,
        refused: refused.length,
        answered_ms: { median: round(median(answered)), ninth_decile: round(decile(answered)) },
        refused_ms: { median: round(median(refused)), ninth_decile: round(decile(refused)) },
        other_shard_ms: { median: round(median(calmly)), ninth_decile: round(decile(calmly)) },
        // By the clock of this machine against that of the object.
        longest_without_a_slice_ms: lag,
        most_runnable: runnable,
      });
    }
  }
  await strain(MARKS);
  // As before: it answers as soon as it did, and the tally has every
  // answered addition once.
  await sleep(TRUST_MS);
  const late = [];
  for (let nth = 0; nth < 10; nth += 1) {
    const here = await work(TALLY);
    expect(here.status === 200, `the shard answers after the load: ${here.status} ${JSON.stringify(here.answer)}`);
    late.push(here.ms);
  }
  const last = await add(0);
  expect(last.status === 200 && total(last) === added, `the tally has what was answered as added, once each: ${JSON.stringify(last.answer)} of ${added}`);
  const end = await watch();
  expect(end?.overloaded === false && end.runnable === 0, `the shard is as one that was never overloaded: ${JSON.stringify(end)}`);
  result.after_ms = { median: round(median(late)), ninth_decile: round(decile(late)) };
  result.counted = { refused: end?.refused, dropped_full: end?.dropped_full, dropped_bad: end?.dropped_bad, turned: end?.turned };
} catch (error) {
  wrong.push(`the run ended early: ${error}`);
} finally {
  // Nothing is left: the marks, the actors that compute, the tally.
  await strain(MARKS).catch(() => undefined);
  for (const address of started) await gateway(`${address}/send`, upgrade).catch(() => undefined);
  if (tallied) await until(() => stop(TALLY), ({ status }) => status === 404, 40).catch(() => undefined);
}

result.wrong = wrong;
await keep(as, result);
console.log(JSON.stringify(result, null, 2));
if (wrong.length > 0) process.exit(1);
