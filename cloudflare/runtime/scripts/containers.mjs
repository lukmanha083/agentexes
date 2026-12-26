// A Container through a capability (issue #213, contract 09 §4.6):
// actors of a shard make requests of the server in a Container, each
// through a capability, and are answered once.
//
// The Containers are those of the binding `VESSEL` (`src/vessel.ts`),
// whose image is the server of the tests (`container/`).
//
// - The replies are what the server gives: a status, headers and a body,
//   a status that is no success as the answer it is, and a body past
//   what a message holds as `too_large`.
// - An actor that was not granted the resource has no capability, and a
//   resource that may only be read is asked by `GET`.
// - The same results given to the runtime without Wasm leave its actor
//   with the same replies.
// - The object of the shard is ended while a request is under way. Its
//   alarm brings it back: a `GET` is made again and answered, a request
//   of a Container that knows keys is asked again with its key and
//   answered with what came of the first, and another is `interrupted`.
//   The exit criterion of M8 (specification §15).
// - Nothing in a Container lasts: an instance that was ended starts
//   anew, without what it had counted.
// - The instance is ended under a request: a `GET` is made again, in
//   the new instance; a request with a key is `interrupted`, since the
//   instance that knew the key is gone; one that is made once is a
//   failure.
// - A request of seconds does not hold up another actor.
// - What a start takes and what a call takes, by the clock.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run containers -- [--save[=AS]] [--starts=N]
import { decode, encode } from "../src/terms.ts";
import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

const words = process.argv.slice(2);
const as = saving(words, "containers");
const STARTS = Number(words.find((word) => word.startsWith("--starts="))?.slice(9) ?? 3);
// An actor for each start, of the names the module knows (h1 to h5; two more are used after them).
if (!Number.isInteger(STARTS) || STARTS < 1 || STARTS > 5) {
  console.error("--starts=N is 1 to 5");
  process.exit(2);
}
const binding = "VESSEL";
const [module] = transcript("assemble", "cloudflare/runtime/modules/calls.rasm").modules;
const run = `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const hex = (bytes) => Buffer.from(bytes).toString("hex");
const uleb = (n) => {
  const out = [];
  do {
    out.push((n & 0x7f) | (n > 0x7f ? 0x80 : 0));
    n = Math.floor(n / 128);
  } while (n > 0);
  return out;
};
const sized = (bytes) => [...uleb(bytes.length), ...bytes];
const text = (string) => sized(new TextEncoder().encode(string));
const utf8 = (string) => new TextEncoder().encode(string);
const atom = (name) => ({ atom: name });
const error = (reason) => ({ tuple: [atom("error"), typeof reason === "string" ? atom(reason) : reason] });
const map = (pairs) => ({ map: Object.entries(pairs).map(([key, value]) => [atom(key), value]) });
const same = (a, b) => hex(encode(a)) === hex(encode(b));
const shown = (reply) => JSON.stringify(decode(encode(reply))).slice(0, 400);

// The function by its number (contract 09 §11).
const REQUEST = 13;
const NONE = { map: [] };

// The resources of the shards of this run (contract 09 §9.1), their
// names in order: the Containers of this run, as those of a class that
// knows keys, as those that may only be read, and as those of a class
// that knows none.
const scope = `vs-${run}-`;
const declared = [
  ["ktank", 8, 3, 1, scope, []],
  ["rtank", 8, 1, 0, scope, []],
  ["tank", 8, 3, 0, scope, []],
];
const resources = Uint8Array.from([
  ...uleb(declared.length),
  ...declared.flatMap(([name, kind, rights, keyed, scope, headers]) => [...text(name), kind, rights, keyed, ...text(scope), ...uleb(headers.length), ...headers.flatMap(text)]),
]);
const bound = Object.fromEntries(declared.map(([name]) => [name, { binding }]));
// The shard 1 at the time 0, with the defaults of its configuration.
const open = Uint8Array.from([1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
const all = declared.map(([name]) => name);

/** The input of `ravm_start` for an actor `name` with `steps`. */
const starting = (name, steps, granted = all) =>
  Uint8Array.from([
    ...text("calls"),
    ...text("start"),
    2,
    1,
    2,
    ...sized(encode(atom(name))),
    ...sized(encode(steps.map((step) => ({ tuple: [...step, ...Array(6 - step.length).fill(0)] })))),
    ...uleb(granted.length),
    ...granted.flatMap(text),
  ]);
/** The input of `ravm_spawn` for the request that reads its replies. */
const reading = (name) => Uint8Array.from([...text("calls"), ...text("read"), 2, 0, 1, ...sized(encode(atom(name)))]);

const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);
const result = { ...(await about()), binding };

/** A shard of this run, opened with the resources. */
async function opened(of) {
  const shard = named(of);
  await ask(`${shard}/call/load`, bytes(module));
  await ask(`${shard}/bind`, JSON.stringify(bound));
  const given = await ask(`${shard}/call/resources`, resources);
  const answer = await ask(`${shard}/call/open`, open);
  expect(given.result === 0 && answer.result >= 0, `${of}: the shard opens with its resources`);
  return shard;
}

/** The replies of the actor `name`, in the order of its steps, once it
 *  has them all: asked until then, for `most` milliseconds. */
async function replies(shard, name, most = 120_000) {
  for (const until = Date.now() + most; ; ) {
    let reason;
    try {
      ({ reason } = await ask(`${shard}/request`, reading(name)));
    } catch (failure) {
      // An object that is ending fails a call.
      if (Date.now() > until) throw failure;
    }
    const said = reason === undefined ? undefined : decode(bytes(reason), true);
    if (said?.tuple !== undefined) return said.tuple[1].reverse();
    if (Date.now() > until) throw new Error(`${name} has no replies: ${JSON.stringify(said)}`);
    await sleep(100);
  }
}

const start = (shard, name, steps, granted) => ask(`${shard}/give/start`, starting(name, steps, granted));
const vessels = new Set();
/** The name of a Container of this run, which is ended afterwards. */
const tank = (of) => {
  vessels.add(`${scope}${of}`);
  return utf8(`${scope}${of}`);
};
/** A step: a request of the Container `of` through `resource`. */
const req = (resource, of, method, path, more = {}) => [REQUEST, resource, tank(of), map({ method: utf8(method), path: utf8(path), ...more }), NONE];
const stop = (of) => ask(`/vessel/${scope}${of}/stop`);
/** The status of an answer and its body, read as JSON where it is. */
function answered(reply) {
  if (reply?.tuple?.[0]?.atom !== "ok") return { status: null, said: shown(reply) };
  const field = (name) => reply.tuple[1].map.find(([key]) => key.atom === name)?.[1];
  const body = Buffer.from(field("body")).toString();
  let json;
  try {
    json = JSON.parse(body);
  } catch {
    json = undefined;
  }
  return { status: field("status"), body, json };
}
/** One actor with `steps`, and what it was answered. */
async function made(shard, name, steps) {
  await start(shard, name, steps);
  return (await replies(shard, name)).map(answered);
}

const shards = [];
try {
  // The Container, as it answers. Its first request starts it.
  const clean = await opened("containers");
  shards.push(clean);
  const header = { tuple: [utf8("x-asked"), utf8("by an actor")] };
  const steps = [
    req("tank", "a", "GET", "/health"),
    req("tank", "a", "POST", "/echo?n=1", { headers: [header], body: utf8("four") }),
    req("tank", "a", "GET", "/count"),
    req("tank", "a", "POST", "/count"),
    req("ktank", "a", "POST", "/count"),
    req("tank", "a", "GET", "/nothing"),
    req("tank", "a", "GET", "/big?n=1100000"),
    req("rtank", "a", "GET", "/count"),
    // What the platform does not send: a body with a method that has none.
    req("tank", "a", "GET", "/echo", { body: utf8("a body") }),
    req("tank", "a", "GET", "/count"),
  ];
  const began = Date.now();
  const started = await start(clean, "h0", steps);
  expect(started.result === 9 && started.output?.endsWith("00"), `an actor is started with every resource: ${JSON.stringify(started)}`);
  // An actor that was granted nothing has no capability to ask with.
  await start(clean, "h1", [req("tank", "a", "GET", "/health")], []);
  const [given, bare] = await Promise.all([replies(clean, "h0"), replies(clean, "h1")]);
  result.clean_ms = Date.now() - began;
  const [health, echo, none, one, two, nothing, big, read, , still] = given.map(answered);
  expect(health.status === 200 && health.body === "ok", `the server answers: ${JSON.stringify(health)}`);
  expect(
    echo.json?.method === "POST" && echo.json.path === "/echo?n=1" && echo.json.length === 4 && echo.json.headers["x-asked"] === "by an actor" && typeof echo.json.headers["idempotency-key"] === "string",
    `a request arrives with its method, path, headers, body and key: ${JSON.stringify(echo)}`,
  );
  expect(none.json?.count === 0 && one.json?.count === 1 && two.json?.count === 2, `the server counts: ${none.body} ${one.body} ${two.body}`);
  expect(nothing.status === 404, `a status that is no success is an answer: ${JSON.stringify(nothing)}`);
  expect(same(given[6], error("too_large")), `a body past what a message holds: ${big.said}`);
  expect(read.json?.count === 2, `a resource that may be read is asked by GET: ${JSON.stringify(read)}`);
  expect(same(given[8], error("invalid")) && still.json?.count === 2, `a request the platform does not send is \`invalid\`: ${shown(given[8])}`);
  expect(same(bare[0], atom("none")), `an actor without the capability asks nothing: ${shown(bare[0])}`);

  // The same results, given to the runtime without Wasm: its actor
  // ends with the same replies.
  const native = transcript("hosts", hex(resources), hex(starting("h0", steps)), hex(reading("h0")), ...given.map((reply) => hex(encode(reply))));
  const classes = steps.map(([, resource, , request]) => {
    const method = Buffer.from(request.map.find(([key]) => key.atom === "method")[1]).toString();
    return `${method === "GET" ? 0 : resource === "ktank" ? 1 : 2}:${resource}`;
  });
  expect(native.asked.join(" ") === classes.join(" "), `the runtime without Wasm asks for the same: ${native.asked}`);
  expect(same(decode(bytes(native.replies), true).tuple[1].reverse(), given), "the runtime without Wasm ends with the same replies");
  result.clean = (await ask(`${clean}/watch`)).made;

  // The object of the shard is ended while a request is under way. The
  // alarm of the shard brings it back, and nothing asks it meanwhile.
  const ends = [];
  for (const [resource, method, path] of [
    ["tank", "GET", "/slow?ms=3000"],
    ["ktank", "POST", "/wait?ms=3000"],
    ["tank", "POST", "/wait?ms=3000"],
  ]) {
    const of = `e${ends.length}`;
    const shard = await opened(`containers-${of}`);
    shards.push(shard);
    // The instance runs before the request, so that the object is ended
    // under the request and not under a start.
    const [before] = await made(shard, "h0", [req("tank", of, "GET", "/born")]);
    const { memory } = await ask(`${shard}/watch`);
    const from = Date.now();
    // The count is read once the first request has had its time in the
    // Container, whatever the actor was answered meanwhile.
    await start(shard, "h1", [req(resource, of, method, path), req("tank", of, "GET", "/slow?ms=3000"), req("tank", of, "GET", "/count")]);
    await sleep(800);
    await ask(`${shard}/end`).catch(() => undefined);
    let back;
    for (let tries = 0; tries < 60 && back === undefined; tries += 1) {
      await sleep(250);
      const watched = await ask(`${shard}/watch`).catch(() => undefined);
      if (watched !== undefined && watched.memory !== memory && watched.open) back = Date.now() - from;
    }
    expect(back !== undefined, `${resource} ${method}: the alarm brings the object of the shard back`);
    const given = await replies(shard, "h1");
    const [first, , count] = given.map(answered);
    const entry = { resource, method, back_ms: back, replied_ms: Date.now() - from, reply: shown(given[0]), count: count.json?.count };
    if (method === "GET") {
      expect(first.status === 200 && first.json?.born === before.json?.born, `a GET the shard was lost under is made again and answered: ${entry.reply}`);
    } else if (resource === "ktank") {
      // Asked again with its key: the answer of the first, which waited once.
      expect(first.status === 200 && first.json?.count === 1 && count.json?.count === 1, `a request with a key the shard was lost under is answered with what came of the first: ${entry.reply}, counted ${entry.count}`);
    } else {
      expect(same(given[0], error("interrupted")) && count.json?.count === 1, `a request made once the shard was lost under is \`interrupted\`, and was made once: ${entry.reply}, counted ${entry.count}`);
    }
    ends.push(entry);
  }
  result.ends = ends;

  // Nothing in a Container lasts, and what a start takes: the instance
  // is ended, and the next request starts one that has counted nothing.
  const fresh = await opened("containers-fresh");
  shards.push(fresh);
  const [first, counted] = await made(fresh, "h0", [req("tank", "f", "GET", "/born"), req("tank", "f", "POST", "/count")]);
  const starts = [];
  let born = first.json?.born;
  for (let at = 0; at < STARTS; at += 1) {
    const stopped = await stop("f");
    expect(stopped.stopped === true, `the instance is ended: ${JSON.stringify(stopped)}`);
    await sleep(1000);
    const from = Date.now();
    const [again, count] = await made(fresh, `h${at + 1}`, [req("tank", "f", "GET", "/born"), req("tank", "f", "GET", "/count")]);
    starts.push(Date.now() - from);
    const anew = again.status === 200 && again.json?.born !== born && count.json?.count === 0;
    // What the object of the Container knew, of a start that failed.
    expect(anew, `an instance that was ended starts anew and has counted nothing: ${JSON.stringify(again)} ${JSON.stringify(count)} ${anew ? "" : JSON.stringify(await stop("f"))}`);
    born = again.json?.born;
  }
  expect(counted.json?.count === 1, `the first instance counted: ${JSON.stringify(counted)}`);
  result.start_ms = starts;
  // An instance whose server ends by itself: the next request starts one.
  const [exited] = await made(fresh, "h6", [req("tank", "f", "POST", "/exit")]);
  await sleep(2000);
  const [after] = await made(fresh, "h7", [req("tank", "f", "GET", "/born")]);
  expect(exited.status === 200 && after.status === 200 && after.json?.born !== born, `an instance that ended by itself is started anew: ${JSON.stringify(exited)} ${JSON.stringify(after)}`);

  // The instance is ended under a request.
  const killing = await opened("containers-killed");
  shards.push(killing);
  const killed = [];
  for (const [resource, method, path] of [
    ["tank", "GET", "/slow?ms=4000"],
    ["ktank", "POST", "/wait?ms=4000"],
    ["tank", "POST", "/wait?ms=4000"],
  ]) {
    const of = `k${killed.length}`;
    const name = `h${2 * killed.length + 1}`;
    // The instance runs before the request.
    await made(killing, `h${2 * killed.length}`, [req("tank", of, "GET", "/health")]);
    await start(killing, name, [req(resource, of, method, path)]);
    await sleep(1000);
    await stop(of);
    const [reply] = await replies(killing, name);
    const said = answered(reply);
    // What the object of the Container knew of it afterwards.
    const entry = { resource, method, reply: shown(reply), knew: (await stop(of)).last };
    if (resource === "tank" && method === "POST") {
      expect(reply.tuple[0].atom === "error" && reply.tuple[1].tuple?.[0]?.atom === "failed", `a request made once whose instance ended is a failure: ${entry.reply}`);
    } else if (method === "GET") {
      expect(said.status === 200, `a request that may be made again is, in a new instance: ${entry.reply}`);
    } else {
      // The instance that knew the key is gone, and no other makes it.
      expect(same(reply, error("interrupted")), `a request with a key whose instance ended is \`interrupted\`: ${entry.reply}`);
    }
    killed.push(entry);
  }
  result.killed = killed;

  // A request of seconds, and another actor meanwhile.
  const busy = await opened("containers-busy");
  shards.push(busy);
  await made(busy, "h0", [req("tank", "slow", "GET", "/health"), req("tank", "quick", "GET", "/health")]);
  const from = Date.now();
  await start(busy, "h1", [req("tank", "slow", "POST", "/spin?ms=4000")]);
  await start(busy, "h2", [req("tank", "quick", "GET", "/count")]);
  await replies(busy, "h2");
  const quick_ms = Date.now() - from;
  await replies(busy, "h1");
  const slow_ms = Date.now() - from;
  expect(quick_ms < 3000 && slow_ms >= 4000, `an actor is answered while a request of another computes: ${quick_ms} ms, ${slow_ms} ms`);
  result.beside = { quick_ms, slow_ms };

  // What a call takes of an instance that runs: an actor that makes one
  // kind twenty times.
  const timed = await opened("containers-timed");
  shards.push(timed);
  await made(timed, "h0", [req("tank", "t", "GET", "/health")]);
  const kinds = {
    "GET": req("tank", "t", "GET", "/count"),
    "POST, made once": req("tank", "t", "POST", "/count"),
    "POST, keyed": req("ktank", "t", "POST", "/count"),
    "POST of 8 KiB": req("ktank", "t", "POST", "/echo", { body: new Uint8Array(8 << 10) }),
  };
  result.each = {};
  for (const [at, [kind, step]] of Object.entries(kinds).entries()) {
    const before = (await ask(`${timed}/watch`)).written;
    const from = Date.now();
    await start(timed, `h${at + 1}`, Array(20).fill(step));
    const given = await replies(timed, `h${at + 1}`);
    const ms = Date.now() - from;
    expect(given.every((reply) => reply.tuple[0].atom === "ok"), `${kind}: twenty answers: ${shown(given.find((reply) => reply.tuple[0].atom !== "ok") ?? given[0])}`);
    const after = (await ask(`${timed}/watch`)).written;
    result.each[kind] = { ms: Math.round(ms / 2) / 10, commits: Math.round((after.commits - before.commits) / 2) / 10, rows_written: Math.round((after.rows_written - before.rows_written) / 2) / 10 };
  }
} finally {
  for (const shard of shards) await ask(`${shard}/clear`).catch(() => undefined);
  for (const name of vessels) await ask(`/vessel/${name}/stop`).catch(() => undefined);
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) process.exit(1);
