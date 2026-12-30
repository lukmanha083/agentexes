// Names and shards (specification §10.3, docs/ravm/platform.md §25): a
// shard has its own names, and a name that comes from outside is asked of
// the shard that holds its slot, and of no other.
//
// - A tally started under a name through the gateway is on the shard of
//   the name's slot: that shard knows the name, another does not, and the
//   gateway finds the tally.
// - A tally that registers a name in a shard that does not hold its slot
//   is there, and is not found from outside: `no_actor`.
// - The same name started through the gateway then is a second actor, on
//   the shard of the slot, which does not see the first.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run names -- [--save[=AS]]
//
// It needs a deployment whose slot table has two of the names of
// `modules/tally.rasm` on different shards (`npm run bootstrap`), and uses
// the two the clients leave alone, `c8` and `c9`. The tally in the wrong
// shard is volatile, and is ended with its object's memory.
import { about, ask, homes, keep, reach, saving } from "./door.mjs";

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

const as = saving(process.argv.slice(2), "names");
const url = new URL(process.env.RUNTIME_URL);
const NAMES = ["c8", "c9"];

const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);

/** One request to the gateway: its status, its answer, and the object
 *  the slot table chose. */
async function gateway(path, json) {
  const response = await reach(new URL(`/gateway/${path}`, url), {
    method: "POST",
    headers: { Authorization: `Bearer ${process.env.RUNTIME_TOKEN}` },
    body: JSON.stringify(json),
    signal: AbortSignal.timeout(60_000),
  });
  return { status: response.status, answer: await response.json(), shard: `/shard/${response.headers.get("Ravm-Shard")}` };
}

/** The serial of the actor that holds `name` in the shard at `path`, as
 *  that shard's own registry has it: "0" for none. */
async function holder(path, name) {
  const text = new TextEncoder().encode(name);
  const found = await ask(`${path}/give/whereis`, Uint8Array.from([text.length, ...text]));
  return found.result < 0 ? `refused: ${found.result}` : BigInt(`0x${found.output.match(/../g).reverse().join("")}`).toString();
}

const start = (routed, name, durable) => gateway(`${routed}/start`, { module: "tally", function: "start", args: [{ atom: name }], durable });
const add = (name, k) => gateway(`${name}/request`, { module: "tally", function: "add", args: [{ atom: name }, k] });
const total = (answer) => answer?.reason?.tuple?.[1];

const result = await about();
const home = await homes();
const [here, there] = NAMES;
if (home(here) === home(there)) {
  console.error(`the slot table has ${here} and ${there} on one shard: nothing is shown`);
  process.exit(1);
}
result.shards = { [here]: home(here), [there]: home(there) };

/** Stops the tally the gateway finds under `name`, until it finds none:
 *  one that was told to stop still has the name until its turn is over. */
async function stopped(name) {
  for (let tries = 0; tries < 40; tries += 1) {
    const answer = await gateway(`${name}/send`, { message: { atom: "stop" } }).catch(() => ({ status: 0 }));
    if (answer.status === 404) return true;
    await sleep(250);
  }
  return false;
}

try {
  // What an earlier run left. An object that is still ending fails a
  // call: it is asked until it answers, and the names until nobody
  // holds them.
  await ask(`${home(here)}/end`).catch(() => {});
  for (let tries = 0; tries < 40 && (await holder(home(here), here).catch(() => null)) === null; tries += 1) await sleep(250);
  for (const name of NAMES) expect(await stopped(name), `a ${name} that was left is stopped`);

  // A name started through the gateway is on the shard of its slot.
  const started = await start(here, here, true);
  expect(started.status === 200 && started.shard === home(here), `${here} is started on the shard of its slot: ${started.status} ${started.shard}`);
  expect((await holder(home(here), here)) === started.answer.pid, `the shard of the slot has ${here} as the actor that was started`);
  expect((await holder(home(there), here)) === "0", `the other shard does not know ${here}`);
  const counted = await add(here, 3);
  expect(counted.status === 200 && total(counted.answer) === 3, `${here} is found from outside: ${counted.status} ${JSON.stringify(counted.answer)}`);

  // A name registered in a shard that does not hold its slot: the tally
  // is started by the slot of the first name, and registers the second.
  const misplaced = await start(here, there, false);
  expect(misplaced.status === 200 && misplaced.shard === home(here), `a tally is started on the shard of ${here}: ${misplaced.status}`);
  expect((await holder(home(here), there)) === misplaced.answer.pid, `that shard has ${there} as its name`);
  const sent = await gateway(`${there}/send`, { message: { tuple: [{ atom: "add" }, 1] } });
  expect(sent.status === 404 && sent.answer.error === "no_actor" && sent.shard === home(there), `${there} is not found from outside: ${sent.status} ${JSON.stringify(sent.answer)}`);

  // The same name on the shard of its slot is another actor.
  const second = await start(there, there, true);
  expect(second.status === 200 && second.shard === home(there), `${there} is started on the shard of its slot: ${second.status} ${second.shard}`);
  const other = await add(there, 5);
  expect(other.status === 200 && total(other.answer) === 5, `${there} is found from outside, and counts by itself: ${JSON.stringify(other.answer)}`);
  expect((await holder(home(here), there)) === misplaced.answer.pid, `the first ${there} still has the name in its shard`);
  expect((await holder(home(there), there)) === second.answer.pid, `the second ${there} has the name in the shard of the slot`);
  result.found = { [here]: total(counted.answer), [there]: total(other.answer) };
  result.not_found = { name: there, registered_in: home(here), asked: sent.shard, status: sent.status };
} catch (error) {
  wrong.push(`the run did not end: ${error.brief ?? error.message}`);
} finally {
  // The durable tallies are stopped; the volatile one ends with the
  // memory of its object.
  for (const name of NAMES) await stopped(name);
  await ask(`${home(here)}/end`).catch(() => {});
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) process.exit(1);
