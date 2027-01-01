// The quotas of a namespace (issue #277, contract 10 §2): what a key
// and a namespace may ask of the gateway in a minute, how many actors
// and bytes a namespace may have when it starts one more, and how many
// host calls of a kind, and sandboxes by their names, its shards may
// act on in a day.
//
// - A quota that is none, or of a key where it is of the namespace, is
//   refused when it is declared.
// - A namespace over an amount takes no new root actor, from a key; the
//   key that may do everything is bound by none.
// - A key over its starts is refused, and over its requests: of many
//   requests at once as many are answered as the quota has left, and no
//   more. A key without a quota is not refused.
// - The count holds when the object of the counter is ended.
// - Statements of a database over the quota of their kind are answered
//   `{error, quota}` and not made, also after the object of the shard
//   and that of the counter were ended; a sandbox beyond the names of a
//   day is not reached, and one that was is.
// - What a quota costs a request.
//
// The deployment has the keeper and its entries (`npm run bootstrap --
// --test-shards`). The keys and the quotas are made here and taken away
// at the end, and the counts are forgotten before and after: this is
// for a deployment of tests, whose counts nobody needs.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run quotas -- [--save[=AS]]
import { createHash, randomBytes } from "node:crypto";

import { decode, encode } from "../src/terms.ts";
import { about, ask, bytes, keep, reach, saving, shard as named, transcript } from "./door.mjs";

const as = saving(process.argv.slice(2), "quotas");
const url = new URL(process.env.RUNTIME_URL);
const ADMIN = process.env.RUNTIME_TOKEN;
const run = `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const [module] = transcript("assemble", "cloudflare/runtime/modules/calls.rasm").modules;

/** One request with the secret `secret` as its bearer token: its
 *  status, its answer and its `Retry-After`. */
async function call(secret, path, json, method = "POST") {
  const response = await reach(new URL(path, url), {
    method,
    headers: { Authorization: `Bearer ${secret}`, "Content-Type": "application/json" },
    ...(method === "GET" ? {} : { body: JSON.stringify(json ?? {}) }),
  });
  return { status: response.status, answer: await response.json().catch(() => null), retry: response.headers.get("Retry-After") };
}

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
const uleb = (n) => {
  const out = [];
  do {
    out.push((n & 0x7f) | (n > 0x7f ? 0x80 : 0));
    n = Math.floor(n / 128);
  } while (n > 0);
  return out;
};
const sized = (bytes) => [...uleb(bytes.length), ...bytes];
const utf8 = (string) => new TextEncoder().encode(string);
const text = (string) => sized(utf8(string));
const NONE = { map: [] };
const over = (answered, quota, of) => answered.status === 429 && answered.answer?.error === "quota" && answered.answer.quota === quota && answered.answer.of === of;
/** Whether a reply of a host call is `{error, quota}`. */
const refused = (reply) => reply?.tuple?.[0]?.atom === "error" && reply.tuple[1]?.atom === "quota";
const fine = (reply) => reply?.tuple?.[0]?.atom === "ok";

/** The least, the median and the ninth decile of `times`, in ms. */
function spread(times) {
  const sorted = [...times].sort((a, b) => a - b);
  const at = (part) => Number(sorted[Math.min(sorted.length - 1, Math.floor(part * sorted.length))].toFixed(1));
  return { least: at(0), median: at(0.5), p90: at(0.9) };
}

const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);
const result = await about();

// The keys of this run, which all may the same: one with quotas, one
// without, and one with a quota it does not come near.
const rights = { start: ["keeper-anon"], reach: { names: ["k2"], entries: ["keeper-get"] } };
const secrets = Object.fromEntries(["user", "free", "metered"].map((name) => [name, randomBytes(32).toString("hex")]));
const key = (name) => `quotas-${run}-${name}`;
const REQUESTS = 5;
const STARTS = 2;
const CALLS = 3;
const quotas = [
  { name: "requests", key: key("user"), amount: REQUESTS },
  { name: "starts", key: key("user"), amount: STARTS },
  { name: "requests", key: key("metered"), amount: 1_000_000 },
  { name: "actors", amount: 0 },
  { name: "calls.d1", amount: CALLS },
  { name: "names.sandbox", amount: 1 },
];
const quota = (json) => call(ADMIN, "/quotas", json);
const placed = [];
const shards = [];
const scope = `sb-${run}-`;

// A shard of this run for the host calls (as `scripts/hosts.mjs` has
// one): a database and the stand-in of a sandbox.
const [QUERY, EXEC] = [9, 10];
const declared = [
  ["box", 7, 3, 0, scope, []],
  ["data", 6, 2, 0, "", []],
];
const resources = Uint8Array.from([
  ...uleb(declared.length),
  ...declared.flatMap(([name, kind, rights, keyed, scope, headers]) => [...text(name), kind, rights, keyed, ...text(scope), ...uleb(headers.length), ...headers.flatMap(text)]),
]);
const open = Uint8Array.from([1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
const starting = (name, steps) =>
  Uint8Array.from([
    ...text("calls"),
    ...text("start"),
    2,
    1,
    2,
    ...sized(encode(atom(name))),
    ...sized(encode(steps.map((step) => ({ tuple: [...step, ...Array(6 - step.length).fill(0)] })))),
    ...uleb(declared.length),
    ...declared.flatMap(([name]) => text(name)),
  ]);
const reading = (name) => Uint8Array.from([...text("calls"), ...text("read"), 2, 0, 1, ...sized(encode(atom(name)))]);
/** The replies of the actor `name` of `shard`, in the order of its steps. */
async function replies(shard, name, steps) {
  await ask(`${shard}/give/start`, starting(name, steps));
  for (const until = Date.now() + 60_000; ; ) {
    let reason;
    try {
      ({ reason } = await ask(`${shard}/request`, reading(name)));
    } catch (failure) {
      if (Date.now() > until) throw failure;
    }
    const said = reason === undefined ? undefined : decode(bytes(reason), true);
    if (said?.tuple !== undefined) return said.tuple[1].reverse();
    if (Date.now() > until) throw new Error(`${name} has no replies: ${JSON.stringify(said)}`);
    await sleep(200);
  }
}
const query = [QUERY, "data", utf8("SELECT 1"), [], NONE];
const exec = (of) => [EXEC, "box", utf8(`${scope}${of}`), { map: [[atom("cmd"), utf8("echo hi")]] }, NONE];

try {
  const { registry } = await ask("/registry");
  expect(registry.entries.some(({ name }) => name === "keeper-anon"), "the deployment has the entries of this test: npm run bootstrap -- --test-shards");
  await quota({ clear: true });

  // What is no quota.
  const none = {
    "a name that is none": await quota({ name: "reductions", amount: 1 }),
    "a quota of the namespace for a key": await quota({ name: "calls.d1", key: key("user"), amount: 1 }),
    "an amount below nothing": await quota({ name: "requests", amount: -1 }),
    "an amount that is no whole number": await quota({ name: "requests", amount: 1.5 }),
    "a field it has not": await quota({ name: "requests", amount: 1, window: 5 }),
  };
  for (const [what, answered] of Object.entries(none)) expect(answered.status === 400, `${what} is refused: ${answered.status}`);
  const beyond = await call(secrets.user, "/quotas", null, "GET");
  expect(beyond.status === 401 || beyond.status === 403, `the quotas are not read by a key of a caller: ${beyond.status}`);

  for (const name of Object.keys(secrets)) {
    const made = await call(ADMIN, "/keys", { name: key(name), digest: createHash("sha256").update(secrets[name]).digest("hex"), rights });
    expect(made.status === 200, `the key ${name} is made: ${made.status}`);
  }
  for (const one of quotas) {
    const made = await quota(one);
    expect(made.status === 200, `the quota ${one.name} is declared: ${made.status} ${JSON.stringify(made.answer)}`);
  }
  const listed = await call(ADMIN, "/quotas", null, "GET");
  expect(listed.status === 200 && quotas.every((one) => listed.answer.quotas.some((had) => had.name === one.name && had.key === (one.key ?? "") && had.amount === one.amount)), "the quotas are listed as they were declared");
  // A keeper to ask, by the key that is bound by none, before the
  // copies of the gateway have the quotas.
  await call(ADMIN, "/gateway/k2/send", { message: atom("stop") });
  const keeper = await settled(ADMIN, "/gateway/k2/start", { entry: "keeper", args: [atom("k2")] });
  expect(keeper.status === 200, `a keeper is started: ${keeper.status} ${JSON.stringify(keeper.answer)}`);
  // Every place the gateway answers from has the quotas and the keys
  // after the time it keeps its copies (`KEYS_AGE_MS`).
  await sleep(11_000);

  // An amount: the namespace has more actors than none.
  const full = await call(secrets.free, "/gateway/start", { entry: "keeper-anon" });
  expect(over(full, "actors", "namespace") && full.retry === null, `a namespace over its actors takes no new root actor, and waiting does not help: ${full.status} ${JSON.stringify(full.answer)} ${full.retry}`);
  const asked = await call(secrets.free, "/gateway/k2/request", { entry: "keeper-get", args: [atom("k2"), "none"] });
  expect(asked.status === 200, `its actors are asked as before: ${asked.status}`);
  const bySecret = await call(ADMIN, "/gateway/start", { entry: "keeper-anon" });
  expect(bySecret.status === 200, `the key that may do everything is bound by none: ${bySecret.status}`);
  if (bySecret.status === 200) placed.push(bySecret.answer.address);
  await quota({ name: "actors", remove: true });
  await sleep(11_000);
  // The rates, in one window of a minute: not begun near its end.
  if (Date.now() % 60_000 > 35_000) await sleep(61_000 - (Date.now() % 60_000));

  // Starts of a key: as many as its quota, and each is a request too.
  const starts = [];
  for (let n = 0; n <= STARTS; n += 1) starts.push(await call(secrets.user, "/gateway/start", { entry: "keeper-anon" }));
  for (const started of starts) if (started.status === 200) placed.push(started.answer.address);
  const last = starts.at(-1);
  expect(starts.slice(0, STARTS).every(({ status }) => status === 200) && over(last, "starts", "key"), `a key starts as many actors as its quota says: ${starts.map(({ status }) => status)} ${JSON.stringify(last.answer)}`);
  expect(Number(last.retry) >= 1 && Number(last.retry) <= 60, `and is told when to ask again: ${last.retry}`);

  // Requests of a key, many at once: what the quota has left, and no more.
  const asking = { entry: "keeper-get", args: [atom("k2"), "none"] };
  const left = REQUESTS - starts.length;
  const many = await Promise.all(Array.from({ length: 20 }, () => call(secrets.user, "/gateway/k2/request", asking)));
  const passed = many.filter(({ status }) => status === 200).length;
  expect(passed === left && many.every((answered) => answered.status === 200 || over(answered, "requests", "key")), `of 20 requests at once ${left} are answered and the others refused for the quota: ${passed}, ${[...new Set(many.map(({ status }) => status))]}`);
  const others = await Promise.all(Array.from({ length: 20 }, () => call(secrets.free, "/gateway/k2/request", asking)));
  expect(others.every(({ status }) => status === 200), `a key without a quota is not refused: ${[...new Set(others.map(({ status }) => status))]}`);
  result.at_once = { quota: REQUESTS, starts: starts.length, asked: 20, answered: passed };

  // The object of the counter is ended: what it counted, it has.
  await quota({ end: true });
  await sleep(1_100);
  const again = await call(secrets.user, "/gateway/k2/request", asking);
  // An object that is ending fails the calls that find it so.
  let read = await call(ADMIN, "/quotas", null, "GET");
  for (let tries = 1; tries < 25 && read.status !== 200; tries += 1) {
    await sleep(200);
    read = await call(ADMIN, "/quotas", null, "GET");
  }
  const used = read.answer?.counted?.find(({ quota, of }) => quota === "requests" && of === key("user"));
  expect(over(again, "requests", "key") && used?.used === REQUESTS && used.amount === REQUESTS, `the count holds when the object of the counter is ended: ${again.status} ${JSON.stringify(used)} ${read.status}`);
  const told = read.answer?.refused?.find(({ quota, of }) => quota === "requests" && of === key("user"));
  expect(told?.count >= 1, `a refusal is counted, by quota and by key: ${JSON.stringify(read.answer?.refused)}`);

  // Host calls: statements of a database, three in a day.
  const shard = named("quotas");
  shards.push(shard);
  await ask(`${shard}/call/load`, bytes(module));
  await ask(`${shard}/bind`, JSON.stringify({ data: { binding: "DATA" }, box: { binding: "STAND" } }));
  const given = await ask(`${shard}/call/resources`, resources);
  const opened = await ask(`${shard}/call/open`, open);
  expect(given.result === 0 && opened.result >= 0, "the shard of the host calls opens with its resources");
  const first = await replies(shard, "h0", [query, query]);
  expect(first.length === 2 && first.every(fine), `statements under the quota are made: ${JSON.stringify(first)}`);
  // The object of the shard is ended: its share went with it, and the
  // counter has what it gave.
  await ask(`${shard}/end`, "").catch(() => undefined);
  const second = await replies(shard, "h1", [query, query, query]);
  expect(fine(second[0]) && refused(second[1]) && refused(second[2]), `the fourth statement of the day is answered {error, quota}, also by the next life of the shard: ${JSON.stringify(second)}`);
  await quota({ end: true });
  const third = await replies(shard, "h2", [query]);
  expect(refused(third[0]), `and after the object of the counter was ended: ${JSON.stringify(third)}`);
  // Sandboxes by their names: one in a day, as often as it is asked.
  const boxes = await replies(shard, "h3", [exec("a"), exec("b"), exec("a")]);
  expect(fine(boxes[0]) && refused(boxes[1]) && fine(boxes[2]), `a sandbox beyond the names of a day is not reached, and one that was is: ${JSON.stringify(boxes)}`);
  const after = await call(ADMIN, "/quotas", null, "GET");
  const made = after.answer?.counted?.find(({ quota }) => quota === "calls.d1");
  expect(made?.used === CALLS && after.answer.names.some(({ quota, names }) => quota === "names.sandbox" && names === 1), `the counter has the statements and the name: ${JSON.stringify(after.answer?.counted)} ${JSON.stringify(after.answer?.names)}`);
  result.calls = { quota: CALLS, asked: 6, made: made?.used };

  // What a quota costs a request: the same by the token, by a key
  // without a quota and by a key with one.
  const times = { token: [], free: [], metered: [] };
  for (let round = 0; round < 30; round += 1) {
    for (const [who, secret] of [["token", ADMIN], ["free", secrets.free], ["metered", secrets.metered]]) {
      const began = performance.now();
      const answered = await call(secret, "/gateway/k2/request", asking);
      times[who].push(performance.now() - began);
      expect(answered.status === 200, `round ${round}: the request by ${who} is answered: ${answered.status}`);
    }
  }
  result.request_ms = { rounds: 30, token: spread(times.token), free: spread(times.free), metered: spread(times.metered) };
} catch (error) {
  wrong.push(String(error.message ?? error));
} finally {
  // The deployment as it was, whatever failed. Each by itself: one
  // that fails does not leave the rest undone.
  const leave = async (what, done) => {
    try {
      const answered = await done();
      if (answered !== undefined && ![200, 404].includes(answered.status)) throw new Error(`answered ${answered.status}`);
    } catch (error) {
      wrong.push(`the deployment was not left as it was, ${what}: ${error.brief ?? error.message ?? error}`);
    }
  };
  for (const { name, key } of quotas) await leave(`the quota ${name}`, () => quota({ name, ...(key === undefined ? {} : { key }), remove: true }));
  await leave("the counts", () => quota({ clear: true }));
  for (const name of Object.keys(secrets)) await leave(`the key ${name}`, () => call(ADMIN, "/keys", { name: key(name), remove: true }));
  for (const name of ["k2", ...placed]) await leave(`the keeper ${name}`, () => call(ADMIN, `/gateway/${name}/send`, { message: atom("stop") }));
  for (const shard of shards) await leave(`the shard ${shard}`, async () => void (await ask(`${shard}/clear`, "")));
  for (const of of ["a", "b"]) await leave(`the sandbox ${of}`, () => call(ADMIN, `/stand/${scope}${of}/clear`, {}));
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) process.exit(1);
