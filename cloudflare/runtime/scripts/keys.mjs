// The keys of callers from outside, and the entries a root actor gets
// its capabilities by (issue #211, contract 09 §2.6, §8): a keeper of
// notes (`modules/keeper.rasm`) is started through an entry of
// `deployment.json` that grants it a bucket, and asked through others,
// by keys that each allow some of it.
//
// - A request without a key, or with a secret that is no key's, is
//   answered 401, and one beyond its key 403, before a shard is asked:
//   the door and the registry, a start by a module and a function, an
//   entry or a name the key does not list.
// - A keeper that was granted the bucket puts and gets by its
//   capability; one that was started through an entry without the grant
//   has none, and nothing a caller sends is one.
// - The keeper has its capability in its next life.
// - A resource the deployment takes away is refused by the host at
//   once, and by the shard from its next life; declared again, it is
//   good again.
// - What an actor and a shard are is told to the keys that may be told
//   it (contract 10 §4.5): by names, by addresses, of the shards.
// - A key that is taken away is refused within the time the gateway
//   keeps its copy.
// - What a key costs a request.
//
// The deployment has the module, the resource and the entries
// (`npm run bootstrap -- --test-shards`, which a release with the suite
// runs). The keys are made here, with secrets of this run, and taken
// away at the end.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run keys -- [--save[=AS]]
import { createHash, randomBytes } from "node:crypto";

import { about, ask, homes, keep, reach, saving } from "./door.mjs";

const as = saving(process.argv.slice(2), "keys");
const url = new URL(process.env.RUNTIME_URL);
const ADMIN = process.env.RUNTIME_TOKEN;
const run = `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** One request with the secret `secret` as its bearer token, or without
 *  one: its status and its answer. */
async function call(secret, path, json, method = "POST") {
  const response = await reach(new URL(path, url), {
    method,
    headers: { ...(secret === null ? {} : { Authorization: `Bearer ${secret}` }), "Content-Type": "application/json" },
    ...(method === "GET" ? {} : { body: json === NOTHING ? "" : JSON.stringify(json ?? {}) }),
  });
  return { status: response.status, answer: await response.json().catch(() => null) };
}

/** A body that is empty. */
const NOTHING = Symbol("nothing");
/** What the actor under a name or an address is, as `secret` is told it. */
const look = (secret, of) => call(secret, `/gateway/${of}/inspect`, NOTHING);

/** A request until it is answered 200: an object that is ending fails
 *  the calls that find it so. */
async function settled(secret, path, json) {
  let answered = await call(secret, path, json);
  for (let tries = 1; tries < 25 && answered.status !== 200; tries += 1) {
    await sleep(200);
    answered = await call(secret, path, json);
  }
  return answered;
}

const atom = (name) => ({ atom: name });
const said = (answered) => JSON.stringify(answered.answer?.reason ?? answered.answer);
/** Whether a request ended with {ok, Value}. */
const ok = (answered) => answered.status === 200 && answered.answer.reason?.tuple?.[0]?.atom === "ok";
const forbidden = (answered) => answered.status === 403 && answered.answer?.error === "forbidden";

/** The least, the median and the ninth decile of `times`, in ms. */
function spread(times) {
  const sorted = [...times].sort((a, b) => a - b);
  const at = (part) => Number(sorted[Math.min(sorted.length - 1, Math.floor(part * sorted.length))].toFixed(1));
  return { least: at(0), median: at(0.5), p90: at(0.9) };
}

const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);
const result = await about();

// The keys of this run: who starts, who asks the keeper `k0`, who asks
// by an address, and one that allows nothing.
const keys = {
  starter: { start: ["keeper", "keeper-anon"] },
  user: { reach: { names: ["k0"], entries: ["keeper-put", "keeper-get"] } },
  addresser: { address: { entries: ["keeper-fetch"] } },
  watcher: { inspect: { names: ["k0"] } },
  overseer: { inspect: { names: [], shards: true, addresses: true } },
  idle: {},
};
const secrets = Object.fromEntries(Object.keys(keys).map((name) => [name, randomBytes(32).toString("hex")]));
const named = (name) => `keys-${run}-${name}`;
const note = `keys/${run}/a`;
const HOME = (await homes())("k0");
let registry = null;
let address = null;

/** Writes the registry with `resources` in the place of those it has,
 *  and gives them to the shard of the keeper. */
async function declare(resources) {
  const { shards, modules } = registry;
  await ask("/registry", JSON.stringify({ shards, modules, resources }));
  return ask(`${HOME}/resources`, "");
}

try {
  ({ registry } = await ask("/registry"));
  expect(registry.resources.some(({ name }) => name === "notes") && registry.entries.some(({ name }) => name === "keeper"), "the deployment has the resource and the entries of this test: npm run bootstrap -- --test-shards");
  // Keepers that an earlier run left are stopped.
  for (const name of ["k0", "k1"]) await call(ADMIN, `/gateway/${name}/send`, { message: atom("stop") });

  for (const [name, rights] of Object.entries(keys)) {
    const made = await call(ADMIN, "/keys", { name: named(name), digest: createHash("sha256").update(secrets[name]).digest("hex"), rights });
    expect(made.status === 200, `the key ${name} is made: ${made.status} ${JSON.stringify(made.answer)}`);
  }
  const listed = await call(ADMIN, "/keys", null, "GET");
  expect(listed.status === 200 && Object.keys(keys).every((name) => listed.answer.keys.some((key) => key.name === named(name))) && !JSON.stringify(listed.answer).includes("digest"), "the keys are listed by their names, without their digests");
  const twice = await call(ADMIN, "/keys", { name: named("twice"), digest: createHash("sha256").update(secrets.user).digest("hex"), rights: {} });
  expect(twice.status === 409, "one secret is one key's");
  const odd = await call(ADMIN, "/keys", { name: named("odd"), digest: "0".repeat(64), rights: { start: ["keeper"], admin: true } });
  const odder = await call(ADMIN, "/keys", { name: named("odd"), digest: "1".repeat(64), rights: { inspect: { names: ["k0"], shards: false } } });
  expect(odd.status === 400 && odder.status === 400, "rights that are none are refused");
  // A key that is new is found within a second by every place the
  // gateway answers from.
  await sleep(1_200);
  const { starter, user, addresser, watcher, overseer, idle } = secrets;

  // Who is not answered at all.
  const starting = { entry: "keeper", args: [atom("k0")] };
  const without = await call(null, "/gateway/k0/start", starting);
  const unknown = await call(randomBytes(32).toString("hex"), "/gateway/k0/start", starting);
  const short = await call("secret", "/gateway/k0/start", starting);
  expect(without.status === 401 && unknown.status === 401 && short.status === 401, `a request without a key is not answered: ${without.status} ${unknown.status} ${short.status}`);

  // What is beyond a key.
  const beyond = {
    "the registry": await call(user, "/registry", null, "GET"),
    "the keys": await call(user, "/keys", { name: named("more"), digest: "0".repeat(64), rights: { admin: true } }),
    "the door of a shard": await call(user, `${HOME}/rows`),
    "a start by a module and a function": await call(starter, "/gateway/k0/start", { module: "keeper", function: "start", args: [{ map: [] }, atom("k0")] }),
    "a start through an entry it does not list": await call(starter, "/gateway/k0/start", { entry: "keeper-bare", args: [atom("k0")] }),
    "a start by a key that starts nothing": await call(user, "/gateway/k0/start", starting),
    "a placement by a key that starts nothing": await call(idle, "/gateway/start", { entry: "keeper-anon" }),
    "a message to a name it does not list": await call(user, "/gateway/k1/send", { message: atom("stop") }),
    "a message that asks an actor it reaches to go to another release": await call(user, "/gateway/k0/send", { message: { tuple: [atom("upgrade"), 1] } }),
    "a request of a name it does not list": await call(user, "/gateway/k1/request", { entry: "keeper-get", args: [atom("k1"), note] }),
    "a request through an entry it does not list": await call(user, "/gateway/k0/request", { entry: "keeper-peek", args: [note] }),
    "a request by a module and a function": await call(user, "/gateway/k0/request", { module: "keeper", function: "get", args: [{ map: [] }, atom("k0"), note] }),
    "a name by a key of addresses": await call(addresser, "/gateway/k0/request", { entry: "keeper-fetch", args: [note] }),
    "an address by a key of names": await call(user, "/gateway/1.1/send", { message: atom("stop") }),
    "anything by a key that allows nothing": await call(idle, "/gateway/k0/send", { message: atom("stop") }),
  };
  for (const [what, answered] of Object.entries(beyond)) expect(forbidden(answered), `${what} is beyond the key: ${answered.status}`);
  const none = await call(ADMIN, "/gateway/k0/start", { entry: "no-such-entry" });
  expect(none.status === 404 && none.answer.error === "no_entry", "an entry the deployment does not have is said");
  result.refused = { without: without.status, unknown: unknown.status, beyond: Object.fromEntries(Object.entries(beyond).map(([what, { status }]) => [what, status])) };

  // A keeper with the bucket, by the entry: put and got by its capability.
  const started = await call(starter, "/gateway/k0/start", starting);
  expect(started.status === 200 && started.answer.left_out === 0, `a keeper is started through its entry, with what that grants: ${started.status} ${JSON.stringify(started.answer)}`);
  const put = await call(user, "/gateway/k0/request", { entry: "keeper-put", args: [atom("k0"), note, "one"] });
  expect(ok(put), `the keeper puts by its capability: ${said(put)}`);
  const got = await call(user, "/gateway/k0/request", { entry: "keeper-get", args: [atom("k0"), note] });
  expect(ok(got) && said(got).includes('"one"'), `and gets what it put: ${said(got)}`);
  // An entry that grants the bucket to the request itself, and names a
  // resource the deployment does not have, which is left out.
  const peeked = await call(ADMIN, "/gateway/k0/request", { entry: "keeper-peek", args: [note] });
  expect(ok(peeked) && said(peeked).includes('"one"'), `a request is granted what its entry has: ${said(peeked)}`);

  // One without the grant has no capability, and none can be sent.
  const bare = await call(ADMIN, "/gateway/k1/start", { entry: "keeper-bare", args: [atom("k1")] });
  const refused = await settled(ADMIN, "/gateway/k1/request", { entry: "keeper-put", args: [atom("k1"), note, "two"] });
  expect(bare.status === 200 && refused.answer.reason?.atom === "absent", `a keeper that was not granted the bucket does not reach it: ${said(refused)}`);
  const forged = await call(ADMIN, "/gateway/k1/send", { message: { capability: { shard: 1, serial: "1" } } });
  expect(forged.status === 400 && forged.answer.error === "bad_term", `nothing a caller sends is a capability: ${forged.status}`);
  const after = await call(user, "/gateway/k0/request", { entry: "keeper-get", args: [atom("k0"), note] });
  expect(said(after).includes('"one"'), "and the note is as it was");

  // A keeper without a name, by its address.
  const placed = await call(starter, "/gateway/start", { entry: "keeper-anon" });
  expect(placed.status === 200 && placed.answer.left_out === 0, `a keeper is placed through an entry: ${placed.status} ${JSON.stringify(placed.answer)}`);
  address = placed.answer?.address ?? null;
  const fetched = await call(addresser, `/gateway/${address}/request`, { entry: "keeper-fetch", args: [note] });
  expect(ok(fetched) && said(fetched).includes('"one"'), `it is asked by its address: ${said(fetched)}`);
  const other = await call(addresser, `/gateway/${address}/request`, { entry: "keeper-get", args: [atom("k0"), note] });
  expect(forbidden(other), "and not through an entry the key does not list");

  // What an actor and a shard are (contract 10 §4.5), to the keys that
  // may be told: by the names of a key, by addresses, and the shards.
  const shard = Number(String(address).split(".")[0]);
  const seen = await look(ADMIN, "k0");
  expect(
    seen.status === 200 && seen.answer.status === "waiting" && seen.answer.priority === "normal" && seen.answer.name === "k0" && seen.answer.mailbox === 0 && seen.answer.words > 0 && seen.answer.trap_exit === false,
    `the keeper is said to wait under its name: ${seen.status} ${JSON.stringify(seen.answer)}`,
  );
  const watched = await look(watcher, "k0");
  expect(watched.status === 200 && JSON.stringify(watched.answer) === JSON.stringify(seen.answer), `a key is told the same of a name it lists: ${watched.status} ${JSON.stringify(watched.answer)}`);
  const anonymous = await look(overseer, address);
  expect(anonymous.status === 200 && anonymous.answer.status === "waiting" && anonymous.answer.name === null, `an actor is told of by its address: ${anonymous.status} ${JSON.stringify(anonymous.answer)}`);
  const whole = await call(overseer, "/gateway/inspect", { shard });
  expect(
    whole.status === 200 && whole.answer.shard === shard && whole.answer.actors >= 1 && whole.answer.max_actors >= whole.answer.actors && whole.answer.shard_bytes >= whole.answer.admitted,
    `a shard is told of: ${whole.status} ${JSON.stringify(whole.answer)}`,
  );
  const untold = {
    "a name the key does not list": await look(watcher, "k1"),
    "an address by a key of names": await look(watcher, address),
    "a shard by a key of names": await call(watcher, "/gateway/inspect", { shard }),
    "a name by a key of addresses and shards": await look(overseer, "k0"),
    "an actor by a key that reaches it": await look(user, "k0"),
    "a shard by a key that allows nothing": await call(idle, "/gateway/inspect", { shard }),
  };
  for (const [what, answered] of Object.entries(untold)) expect(forbidden(answered), `what ${what} is, is beyond the key: ${answered.status}`);
  const nobody = await look(ADMIN, "k9");
  const never = await look(ADMIN, `${shard}.999999999`);
  const nowhere = await call(ADMIN, "/gateway/inspect", { shard: 999_999 });
  expect(
    nobody.status === 404 && nobody.answer.error === "no_actor" && never.status === 404 && never.answer.error === "no_actor" && nowhere.status === 404 && nowhere.answer.error === "no_shard",
    `an actor and a shard that are none are said: ${nobody.status} ${never.status} ${nowhere.status}`,
  );
  const wordy = await call(ADMIN, "/gateway/k0/inspect", {});
  const bare_shard = await call(ADMIN, "/gateway/inspect", { shard, more: 1 });
  expect(wordy.status === 400 && bare_shard.status === 400, `a question that is none is refused: ${wordy.status} ${bare_shard.status}`);
  result.inspected = { actor: seen.answer, shard: whole.answer, beyond: Object.fromEntries(Object.entries(untold).map(([what, { status }]) => [what, status])) };

  // The next life of the keeper has its capability, and the keeper is
  // said to be what it was, read from its rows.
  // First by its address and of its shard, which look no name up: an
  // object that was ended recovers for the question.
  const home = registry.shards.find(({ name }) => HOME === `/shard/${name}`)?.number;
  await call(ADMIN, `${HOME}/end`);
  const cold = await settled(ADMIN, `/gateway/${home}.${started.answer?.pid}/inspect`, NOTHING);
  expect(cold.status === 200 && JSON.stringify(cold.answer) === JSON.stringify(seen.answer), `the keeper is told of by its address when its object was ended: ${cold.status} ${JSON.stringify(cold.answer)}`);
  await call(ADMIN, `${HOME}/end`);
  const coldest = await settled(ADMIN, "/gateway/inspect", { shard: home });
  expect(coldest.status === 200 && coldest.answer.shard === home, `and its shard: ${coldest.status} ${JSON.stringify(coldest.answer)}`);
  await call(ADMIN, `${HOME}/end`);
  const reseen = await settled(watcher, "/gateway/k0/inspect", NOTHING);
  expect(reseen.status === 200 && JSON.stringify(reseen.answer) === JSON.stringify(seen.answer), `the keeper is the same in its next life: ${JSON.stringify(reseen.answer)}`);
  const next = await settled(user, "/gateway/k0/request", { entry: "keeper-get", args: [atom("k0"), note] });
  expect(ok(next) && said(next).includes('"one"'), `the keeper has its capability in its next life: ${said(next)}`);
  const more = await call(user, "/gateway/k0/request", { entry: "keeper-put", args: [atom("k0"), `keys/${run}/b`, "two"] });
  expect(ok(more), `and puts with it: ${said(more)}`);

  // The resource is taken away. The shard runs on with the list of its
  // life, and the host refuses at once (contract 09 §2.4).
  const taken = await declare(registry.resources.filter(({ name }) => name !== "notes"));
  expect(taken.result >= 0 && taken.changed && taken.running, `the shard is given the list without the bucket: ${JSON.stringify(taken)}`);
  const denied = await call(user, "/gateway/k0/request", { entry: "keeper-get", args: [atom("k0"), note] });
  expect(said(denied) === JSON.stringify({ tuple: [atom("error"), atom("denied")] }), `a resource that is taken away is refused by the host at once: ${said(denied)}`);
  // In the next life the capability names nothing: the call raises.
  await call(ADMIN, `${HOME}/end`);
  const stale = await settled(user, "/gateway/k0/request", { entry: "keeper-get", args: [atom("k0"), note] });
  expect(!ok(stale) && said(stale).includes('"denied"'), `and by the shard from its next life: ${said(stale)}`);
  const left = await settled(ADMIN, "/gateway/k0/request", { entry: "keeper-peek", args: [note] });
  expect(left.answer.reason?.atom === "absent", `an entry grants nothing of it: ${said(left)}`);
  // Declared again, it is good again for a keeper that is started then.
  const back = await declare(registry.resources);
  expect(back.result >= 0 && back.changed, "the shard is given the bucket again");
  await call(ADMIN, `${HOME}/end`);
  await settled(ADMIN, "/gateway/k0/send", { message: atom("stop") });
  const again = await settled(starter, "/gateway/k0/start", starting);
  const regot = await call(user, "/gateway/k0/request", { entry: "keeper-get", args: [atom("k0"), note] });
  expect(again.status === 200 && ok(regot) && said(regot).includes('"one"'), `declared again, the resource is good again: ${again.status} ${said(regot)}`);
  result.revoked = { at_once: said(denied), next_life: said(stale) };

  // What a key costs: the same request by a key and by the token.
  const times = { key: [], token: [] };
  const asking = { entry: "keeper-get", args: [atom("k0"), note] };
  for (let round = 0; round < 30; round += 1) {
    for (const [who, secret] of [["key", user], ["token", ADMIN]]) {
      const began = performance.now();
      const answered = await call(secret, "/gateway/k0/request", asking);
      times[who].push(performance.now() - began);
      expect(ok(answered), `round ${round}: the request by the ${who} is answered`);
    }
  }
  result.request_ms = { rounds: 30, key: spread(times.key), token: spread(times.token) };

  // What it costs to be told what an actor is, under its name (a
  // lookup of the name and the question) and of the shard.
  const looks = { actor: [], shard: [] };
  for (let round = 0; round < 30; round += 1) {
    for (const [what, asks] of [["actor", () => look(ADMIN, "k0")], ["shard", () => call(ADMIN, "/gateway/inspect", { shard })]]) {
      const began = performance.now();
      const answered = await asks();
      looks[what].push(performance.now() - began);
      expect(answered.status === 200, `round ${round}: what the ${what} is, is answered: ${answered.status}`);
    }
  }
  result.inspect_ms = { rounds: 30, actor: spread(looks.actor), shard: spread(looks.shard) };

  // A key that is taken away is refused once the copies of the gateway
  // are past their time (`KEYS_AGE_MS` of `src/registry.ts`).
  const removed = await call(ADMIN, "/keys", { name: named("user"), remove: true });
  expect(removed.status === 200 && removed.answer.removed === true, "a key is taken away");
  await sleep(11_000);
  const gone = await call(user, "/gateway/k0/request", asking);
  expect(gone.status === 401, `and is refused from then on: ${gone.status}`);
} catch (error) {
  wrong.push(String(error.message ?? error));
} finally {
  // The deployment as it was, whatever failed: its resources, no key of
  // this run, and no keeper.
  // Each by itself: one that fails does not leave the rest undone.
  const leave = async (what, done) => {
    try {
      const answered = await done();
      if (answered !== undefined && ![200, 404].includes(answered.status)) throw new Error(`answered ${answered.status}`);
    } catch (error) {
      wrong.push(`the deployment was not left as it was, ${what}: ${error.brief ?? error.message ?? error}`);
    }
  };
  if (registry !== null) await leave("its resources", async () => void (await declare(registry.resources)));
  for (const name of [...Object.keys(keys), "twice", "odd", "more"]) await leave(`the key ${name}`, () => call(ADMIN, "/keys", { name: named(name), remove: true }));
  // A keeper that is not there is answered 404.
  for (const name of ["k0", "k1", ...(address === null ? [] : [address])]) await leave(`the keeper ${name}`, () => call(ADMIN, `/gateway/${name}/send`, { message: atom("stop") }));
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) process.exit(1);
