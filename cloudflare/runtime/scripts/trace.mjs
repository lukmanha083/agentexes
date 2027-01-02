// The trace of a shard (contract 10 §5, docs/ravm/platform.md §40): a
// request through the gateway is followed from the trace of its shard,
// and messages across two shards from the traces of both.
//
// - An actor waits in a shard of the deployment. A request through the
//   gateway about it runs there, asks it and ends with its answer.
//   With the trace on, every step is in it: the message the request
//   sent, that the waiting actor took it, its answer sent and taken,
//   and the end of the request, in the order they happened.
// - No term from outside holds a Pid (specification §10.6), so no
//   request from outside has an actor of another shard to ask. Across
//   shards it is two shards of this run (`modules/far.rasm`, as the
//   test of the channels has them): a feed of one sends numbers to a
//   gather of the other, and the n-th message the one sent to it is
//   the n-th that arrived in the other, as large, and was taken.
// - A trace holds sizes and identities and no term.
// - It is there in the next life of the object, which is told so by
//   its table, and gone when it is turned off.
// - A trace of one actor alone has records of no other.
// - What a request that computes takes with the trace on and off.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run trace -- [--rounds=N] [--save[=AS]]
//
// It needs a deployment whose shards are open and have the module
// `modules/room.rasm` (`npm run bootstrap`). What it starts ends by
// itself if the run dies; it turns the trace off at its end, and that
// of every shard of the deployment at its beginning, for a run that
// died before.

import { about, ask, bytes, homes, keep, reach, saving, shard, transcript } from "./door.mjs";

const words = process.argv.slice(2);
const as = saving(words, "trace");
const rounds = Number(words.find((word) => word.startsWith("--rounds="))?.slice("--rounds=".length) ?? 20);
const url = new URL(process.env.RUNTIME_URL);
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);

/** One request to the gateway: its status and its answer. */
async function gateway(path, json) {
  const response = await reach(new URL(`/gateway/${path}`, url), {
    method: "POST",
    headers: { Authorization: `Bearer ${process.env.RUNTIME_TOKEN}` },
    body: JSON.stringify(json),
    signal: AbortSignal.timeout(60_000),
  });
  return { status: response.status, answer: await response.json().catch(() => null), object: response.headers.get("Ravm-Shard") };
}

const KINDS = ["slices", "turns", "messages", "calls", "exits"];
const median = (numbers) => [...numbers].sort((one, other) => one - other)[Math.floor(numbers.length / 2)] ?? null;
const round = (ms) => (ms === null ? null : Math.round(ms * 10) / 10);

const result = await about();
const tracing = (door, kinds, only = []) => ask(`${door}/tracing`, JSON.stringify({ kinds, only }));
/** All that a shard holds of its trace: an answer has some of it. */
const trace = async (door) => {
  const all = await ask(`${door}/trace`);
  for (let next = all; next.more; ) {
    next = await ask(`${door}/trace`);
    for (const record of next.records) all.records.push(record);
    all.lost += next.lost;
    all.lost_bytes += next.lost_bytes;
  }
  return all;
};
const of = (records, record) => records.filter((one) => one.record === record);
const at = (records, holds) => records.findIndex(holds);
/** Nothing of a trace is a term: every field is a number, a flag, the
 *  word of a record or an outcome, or a serial as a string of digits. */
const plain = (value) => typeof value === "number" || typeof value === "boolean" || (typeof value === "string" && /^([0-9]+|[a-z]+)$/.test(value));

let door = null;
let waiter = null;
const own = [];
try {
  // A run that died may have left a shard traced: none is.
  for (const { name } of (await ask("/registry")).registry.shards) await tracing(`/shard/${name}`, []);
  // An actor that waits, placed by the gateway, and its shard traced.
  const placed = await gateway("start", { module: "room", function: "wait" });
  expect(placed.status === 200, `a waiting actor is started: ${placed.status} ${JSON.stringify(placed.answer)}`);
  waiter = placed.answer.address;
  const [number, serial] = waiter.split(".");
  door = `/shard/${placed.object}`;
  result.shard = Number(number);
  const asks = () => gateway(`${waiter}/request`, { module: "room", function: "ask" });
  const said = ({ status, answer }) => status === 200 && answer?.reason?.atom === "here";
  const on = await tracing(door, KINDS);
  expect(on.what === 31 && on.only === 0, `the trace is on: ${JSON.stringify(on)}`);
  // What was before is not of this request.
  await trace(door);

  const asked = await asks();
  expect(said(asked), `the request is answered: ${asked.status} ${JSON.stringify(asked.answer)}`);
  const mine = await trace(door);
  expect(mine.tracing && mine.lost === 0 && mine.lost_bytes === 0, `the trace is whole: ${mine.lost} ${mine.lost_bytes}`);
  // The request: the actor that sent to the waiting one.
  const out = of(mine.records, "sent").filter((sent) => sent.to === serial && sent.shard === result.shard);
  expect(out.length === 1, `the request sent the waiting actor one message: ${JSON.stringify(of(mine.records, "sent"))}`);
  const request = out[0]?.from;
  const taken = of(mine.records, "taken").filter((one) => one.serial === serial);
  expect(taken.length === 1 && taken[0].bytes === out[0]?.bytes, `the waiting actor took it, as large: ${JSON.stringify(taken)}`);
  const back = of(mine.records, "sent").filter((sent) => sent.from === serial && sent.to === request);
  expect(back.length === 1, `the waiting actor answered the request: ${JSON.stringify(back)}`);
  const heard = of(mine.records, "taken").filter((one) => one.serial === request);
  expect(heard.length === 1 && heard[0].bytes === back[0]?.bytes, `the request took the answer: ${JSON.stringify(heard)}`);
  // In the order it happened, and the request ended with its last turn.
  const steps = [out[0], taken[0], back[0], heard[0]].map((step) => at(mine.records, (one) => one === step));
  const ended = at(mine.records, (one) => one.record === "exit" && one.serial === request);
  steps.push(ended);
  expect(steps.every((step, nth) => step >= 0 && (nth === 0 || steps[nth - 1] < step)), `sent, taken, answered, heard, ended: ${steps}`);
  expect(mine.records[ended]?.how === asked.answer.how, `the request ended as the gateway said it did: ${JSON.stringify(mine.records[ended])} ${asked.answer.how}`);
  expect(of(mine.records, "turn").some((turn) => turn.serial === request && turn.outcome === "ended"), "the last turn of the request ended it");
  expect(of(mine.records, "turn").some((turn) => turn.serial === serial && turn.outcome === "committed"), "the turn of the waiting actor committed");
  expect(of(mine.records, "slice").some((slice) => slice.serial === request && slice.reductions > 0), "the request had slices");
  expect(mine.records[0]?.record === "time", "a trace begins with the time");
  expect(mine.records.every((record) => Object.values(record).every(plain)), "a trace holds sizes and identities alone");
  result.followed = { request: `${number}.${request}`, waiting: waiter, records: mine.records.length, path: steps.map((step) => mine.records[step]) };

  // The next life of the object traces too: its table says so. The
  // waiting actor is volatile, and is started again.
  await ask(`${door}/end`);
  const home = await homes();
  /** A name of this shard: a request is routed by it, and needs no
   *  actor of that name. */
  const name = Array.from({ length: 256 }, (_, nth) => `trace-${nth}`).find((name) => home(name) === door);
  if (name === undefined) throw new Error("no name of 256 is of the shard the actor was placed in");
  const work = (steps) => gateway(`${name}/request`, { module: "room", function: "work", args: [steps] });
  const worked = await work(1_000);
  expect(worked.status === 200 && worked.object === placed.object, `the next life answers: ${worked.status}`);
  const life = await trace(door);
  expect(life.tracing && of(life.records, "exit").length === 1, `the next life is traced: ${life.records.length} records`);
  waiter = null;

  // What a request that computes takes, with the trace off and on.
  const timed = async () => {
    const times = [];
    for (let nth = 0; nth < rounds; nth += 1) {
      const began = performance.now();
      const done = await work(200_000);
      times.push(performance.now() - began);
      expect(done.status === 200 && done.answer?.reason?.atom === "done", `a request that computes is answered: ${done.status}`);
    }
    return round(median(times));
  };
  await tracing(door, []);
  const off = await timed();
  await tracing(door, KINDS);
  const traced = await timed();
  const held = await trace(door);
  result.request_ms = { rounds, steps: 200_000, off, on: traced, records: held.records.length, lost: held.lost, lost_bytes: held.lost_bytes };

  // Off, nothing is held and nothing is made.
  await tracing(door, []);
  await work(1_000);
  const none = await trace(door);
  expect(!none.tracing && none.records.length === 0 && none.lost === 0, `a trace that was turned off gives nothing: ${JSON.stringify(none).slice(0, 200)}`);

  // Across two shards: a feed of the one sends a gather of the other
  // the numbers 1 to 3 and `done`.
  const inputs = transcript("channels", "3");
  const actor = inputs.actors.find(({ name }) => name === "g0");
  const base = shard("trace");
  const paths = [1, 2, 3].map((index) => `${base}-${index}`);
  own.push(...paths);
  const table = Object.fromEntries(paths.map((path, nth) => [nth + 1, path.slice("/shard/".length)]));
  table[inputs.herald] = `${base.slice("/shard/".length)}-herald`;
  for (const [nth, path] of paths.entries()) {
    for (const module of inputs.load) await ask(`${path}/call/load`, bytes(module));
    const opened = await ask(`${path}/call/open`, bytes(inputs.open[nth]));
    if (opened.result < 0) throw new Error(`open was refused: ${opened.result}`);
    await ask(`${path}/peers`, JSON.stringify(table));
  }
  const spawn = async (nth, input) => {
    const spawned = await ask(`${paths[nth]}/give/spawn`, bytes(input));
    if (spawned.result < 0) throw new Error(`a spawn was refused: ${spawned.result}`);
    return new DataView(bytes(spawned.output).buffer).getBigUint64(0, true).toString();
  };
  const [sender, receiver] = [paths[actor.from], paths[actor.at]];
  const [from, to] = [actor.from + 1, actor.at + 1];
  const gather = await spawn(actor.at, actor.spawn);
  const feed = await spawn(actor.from, inputs.feed);
  for (const path of [sender, receiver]) await tracing(path, KINDS);
  // The herald tells the feed the Pid of the gather, in a batch.
  const { batch } = transcript("herald", String(from), "1", feed, String(to), gather);
  for (let tried = 1; ; tried += 1) {
    const answer = await ask(`${sender}/deliver`, bytes(batch));
    if (answer.result === 0) break;
    if (tried === 40) throw new Error(`the herald's batch was refused: ${answer.result}`);
    await sleep(100);
  }
  // Until the gather has taken all four.
  let [sent, arrived] = [[], []];
  const took = [];
  const records = { sender: [], receiver: [] };
  for (let tried = 0; tried < 50 && took.length < 4; tried += 1) {
    await sleep(200);
    // The receiver first: what it took was sent before, and is in
    // the trace of the sender that is read after.
    const other = await trace(receiver);
    const one = await trace(sender);
    expect(one.lost === 0 && other.lost === 0, "both traces are whole");
    records.sender.push(...one.records);
    records.receiver.push(...other.records);
    took.push(...of(other.records, "taken").filter((record) => record.serial === gather));
  }
  sent = of(records.sender, "sent").filter((record) => record.from === feed && record.shard === to && record.to === gather);
  arrived = of(records.receiver, "arrived").filter((record) => record.shard === from && record.to === gather);
  expect(sent.length === 4, `the feed sent three numbers and done to the other shard: ${JSON.stringify(sent)}`);
  expect(arrived.length === sent.length && arrived.every((record, nth) => record.delivered && record.bytes === sent[nth].bytes), `the n-th that was sent is the n-th that arrived, as large: ${JSON.stringify(arrived)}`);
  expect(took.length === sent.length && took.every((record, nth) => record.bytes === sent[nth].bytes), `and the n-th the gather took: ${JSON.stringify(took)}`);
  // The Pid came to the feed from the herald, which is a shard too.
  expect(of(records.sender, "arrived").some((record) => record.shard === inputs.herald && record.to === feed && record.delivered), "what the herald sent arrived for the feed");
  expect([...records.sender, ...records.receiver].every((record) => Object.values(record).every(plain)), "the traces hold sizes and identities alone");
  result.across = { from: `${from}.${feed}`, to: `${to}.${gather}`, sent, arrived, taken: took };

  // Of the gather alone: nothing of another actor.
  await tracing(receiver, KINDS, [gather]);
  const pid = new Uint8Array(8 + inputs.stop.length / 2);
  new DataView(pid.buffer).setBigUint64(0, BigInt(gather), true);
  pid.set(bytes(inputs.stop), 8);
  await ask(`${receiver}/give/send`, pid);
  await sleep(300);
  const alone = await trace(receiver);
  const others = alone.records.filter((record) => record.record !== "time" && (record.serial ?? record.to) !== gather);
  expect(of(alone.records, "taken").length === 1 && others.length === 0, `a trace of one actor has records of no other: ${JSON.stringify(alone.records).slice(0, 300)}`);
} catch (error) {
  wrong.push(`the run ended early: ${error}`);
} finally {
  // Nothing is left: the trace is off, the waiting actor ends, and the
  // shards of this run are cleared.
  if (door !== null) await tracing(door, []).catch(() => undefined);
  if (waiter !== null) await gateway(`${waiter}/send`, { message: { atom: "stop" } }).catch(() => undefined);
  for (const path of own) await ask(`${path}/clear`).catch(() => undefined);
}

result.wrong = wrong;
await keep(as, result);
console.log(JSON.stringify(result, null, 2));
if (wrong.length > 0) process.exit(1);
