// Placement (specification §10.6, docs/ravm/platform.md §26): a root
// actor without a name is started on the fullest shard that has room,
// and is reached afterwards by the address the gateway gave.
//
// - The small shard of the deployment (the one `deployment.json` gives
//   few actors) is given a few actors through the door, so that it is
//   the fullest; when it has said so, every placement goes to it, until
//   it is at its mark.
// - From its mark on it takes none, whatever the gateway knew of it: the
//   next is started elsewhere, and the shard says to the registry that
//   it is full.
// - The actors are asked and ended by their addresses, on both shards,
//   and an address whose actor has ended, or whose shard is none, is
//   answered as such.
// - The actors are stopped, and the small shard says that it has room
//   again.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run place -- [--save[=AS]]
//
// It needs a deployment whose shards are open and have the module
// `modules/room.rasm`, the small shard among them
// (`npm run bootstrap -- --test-shards`). The actors it starts are
// durable, since an object that is left idle loses what is in its
// memory only; they are stopped at its end, and one that is not ends by
// itself after two minutes.
import { about, ask, keep, reach, saving } from "./door.mjs";

const as = saving(process.argv.slice(2), "place");
const url = new URL(process.env.RUNTIME_URL);
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** The mark from which a shard takes no root actor, in thousandths, and
 *  how long the gateway places by a copy (`src/shard.ts`,
 *  `src/registry.ts`). */
const ROOM = 750;
const FILL_AGE_MS = 10_000;
/** The actors the small shard is given through the door. */
const PRIMED = 4;

const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);

/** One request to the gateway: its status, its answer, and the object
 *  that was asked. */
async function gateway(path, json) {
  const response = await reach(new URL(`/gateway/${path}`, url), {
    method: "POST",
    headers: { Authorization: `Bearer ${process.env.RUNTIME_TOKEN}` },
    body: JSON.stringify(json),
    signal: AbortSignal.timeout(60_000),
  });
  return { status: response.status, answer: await response.json(), object: response.headers.get("Ravm-Shard") };
}

const text = (string) => [string.length, ...new TextEncoder().encode(string)];
/** The input of `ravm_spawn` for a waiting actor: normal, durable, no
 *  arguments (contract 07 §3.4). */
const WAIT = Uint8Array.from([...text("room"), ...text("wait"), 2, 1, 0]);
const place = () => gateway("start", { module: "room", function: "wait", durable: true });
/** By how much a shard's fill has changed when it says it again
 *  (`src/shard.ts`): what it said is within this of what it is. */
const FILL_STEP = 50;
const stop = (address) => gateway(`${address}/send`, { message: { atom: "stop" } }).catch(() => ({ status: 0 }));
const asking = (address) => gateway(`${address}/request`, { module: "room", function: "ask" });

/** What the registry has of the fill of the shard `number`; 0 if the
 *  shard said nothing. */
const said = async (number) => (await ask("/registry")).registry.fill.find(({ shard }) => shard === number)?.fill ?? 0;

/** Asks until `holds` of what `what` gives, for five seconds: the last
 *  it gave. */
async function until(what, holds) {
  let last;
  for (let tries = 0; tries < 25; tries += 1) {
    last = await what().catch(() => undefined);
    if (last !== undefined && holds(last)) return last;
    await sleep(200);
  }
  return last;
}

const result = await about();
const { registry } = await ask("/registry");
// The small shard: the one whose parameter 3, `max_actors`, is given.
const small = registry?.shards.find(({ config }) => config["3"] !== undefined && config["3"] <= 64);
if (small === undefined) {
  console.error("the deployment has no shard with few actors (`max_actors`, the parameter 3): npm run bootstrap -- --test-shards first");
  process.exit(1);
}
const door = `/shard/${small.name}`;
const cap = small.config["3"];
/** The actors from which the small shard is at its mark. */
const most = Math.ceil((cap * ROOM) / 1000);
/** The addresses of the actors that were started: on the small shard,
 *  and on others. */
const placed = [];
const elsewhere = [];
/** How many actors the small shard has, as it says itself. */
const actors = async () => (await ask(`${door}/watch`)).fill?.actors;

try {
  // The small shard without an actor of an earlier run.
  await ask(`${door}/give/whereis`, Uint8Array.from(text("nobody")));
  const left = await actors();
  if (left !== 0) throw new Error(`the small shard has ${left} actors, of an earlier run: they end by themselves within two minutes`);
  expect((await until(() => said(small.number), (fill) => fill < FILL_STEP)) < FILL_STEP, "the small shard says that it is empty");

  // It is given some actors, and so is the fullest of the namespace.
  for (let nth = 0; nth < PRIMED; nth += 1) {
    const given = await ask(`${door}/give/spawn`, WAIT);
    expect(given.result >= 0, `the small shard is given the actor ${nth} through the door`);
    if (given.result >= 0) placed.push(`${small.number}.${BigInt(`0x${given.output.match(/../g).reverse().join("")}`)}`);
  }
  const primed = Math.floor((PRIMED * 1000) / cap);
  const first = await until(() => said(small.number), (fill) => fill > primed - FILL_STEP);
  expect(first > primed - FILL_STEP && first <= primed, `the small shard says that it is at about ${primed} of 1000: ${first}`);
  // Every place the gateway answers from reads that within this time.
  await sleep(FILL_AGE_MS + 1_000);

  // Placed until one is started elsewhere.
  for (let nth = 0; nth < cap + 4 && elsewhere.length === 0; nth += 1) {
    const { status, answer, object } = await place();
    if (status !== 200) {
      wrong.push(`the placement ${nth} was refused: ${status} ${JSON.stringify(answer)}`);
      break;
    }
    expect(answer.address === `${answer.shard}.${answer.pid}`, `an address is the shard and the serial: ${JSON.stringify(answer)}`);
    if (answer.shard === small.number && object === small.name) placed.push(answer.address);
    else elsewhere.push(answer.address);
  }
  expect(placed.length === most, `the small shard had ${placed.length} actors before one went elsewhere, of ${most} to its mark`);
  expect(elsewhere.length === 1, "the next is started on another shard");
  const full = await until(() => said(small.number), (fill) => fill >= ROOM);
  expect(full >= ROOM, `the small shard says that it is full: ${full} of 1000`);
  // And so is the one after, now that the gateway may know.
  const after = await place();
  if (after.status === 200) (after.answer.shard === small.number ? placed : elsewhere).push(after.answer.address);
  expect(after.status === 200 && after.answer.shard !== small.number, `a placement after that goes elsewhere too: ${after.status}`);
  result.placed = { cap, mark: most, through_the_door: PRIMED, on_the_small_shard: placed.length, elsewhere: elsewhere.length, said: full };

  // The actors are reached by their addresses, on either shard.
  for (const [where, address] of [
    ["the small shard", placed[0]],
    ["another shard", elsewhere[0]],
  ]) {
    if (address === undefined) continue;
    const asked = await asking(address);
    expect(asked.status === 200 && asked.answer.reason?.atom === "here", `the actor on ${where} answers by its address: ${asked.status} ${JSON.stringify(asked.answer)}`);
  }
  // One that has ended is none, as is the actor of a serial that never was.
  const gone = elsewhere.shift();
  if (gone !== undefined) {
    expect((await stop(gone)).status === 200, "an actor is told to stop by its address");
    const none = await until(() => asking(gone), ({ status }) => status === 404);
    expect(none?.status === 404 && none.answer.error === "no_actor", `the address of an actor that has ended is of no actor: ${none?.status}`);
    const sent = await stop(gone);
    expect(sent.status === 404 && sent.answer.error === "no_actor", `and a message to it is not taken: ${sent.status}`);
  }
  const never = await asking(`${small.number}.999999999999`);
  expect(never.status === 404 && never.answer.error === "no_actor", `a serial that never was is of no actor: ${never.status}`);
  const nowhere = await asking("999999.1");
  expect(nowhere.status === 404 && nowhere.answer.error === "no_shard", `a shard that is none is said: ${nowhere.status}`);
  const started = await gateway(`${small.number}.1/start`, { module: "room", function: "wait" });
  expect(started.status === 400, `nothing is started under an address: ${started.status}`);

  // The actors are stopped, and the shard says that it has room again.
  for (const address of placed.splice(0)) expect((await stop(address)).status === 200, `the actor ${address} is told to stop`);
  expect((await until(actors, (count) => count === 0)) === 0, "the small shard has no actor after");
  const emptied = await until(() => said(small.number), (fill) => fill < FILL_STEP);
  expect(emptied < FILL_STEP, `the small shard says that it is empty again: ${emptied} of 1000`);
  const again = await place();
  if (again.status === 200) (again.answer.shard === small.number ? placed : elsewhere).push(again.answer.address);
  expect(again.status === 200, `an actor is placed after that: ${again.status} ${JSON.stringify(again.answer)}`);
  result.emptied = { said: emptied, placed_after: again.answer?.shard };
} catch (error) {
  wrong.push(`the run did not end: ${error.brief ?? error.message}`);
} finally {
  for (const address of [...placed, ...elsewhere]) await stop(address);
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) process.exit(1);
