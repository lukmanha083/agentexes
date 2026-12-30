// Host calls in a Durable Object (issue #212, contract 09 §9.4): actors
// of a shard ask the host for objects of a bucket (R2), for statements
// of a database (D1) and for requests to a service (fetch, here an
// entrypoint of the Worker itself), each through a capability, and are
// answered once.
//
// - The replies are what the services give: read back, listed, deleted,
//   selected, and what the service was asked with, with the key of a
//   request that writes and the header the host adds.
// - The same results given to the runtime without Wasm, by
//   `transcript -- hosts`, leave its actor with the same replies.
// - A service that is not reached, one that is slow, and a result that
//   is given twice: one reply each.
// - The object is ended at every step of a request, for one that may be
//   made again and for one that is made once at most. The alarm brings
//   the object back, and nothing asks it meanwhile. The first is made
//   again and answered; the second is made if it was not begun, and
//   answered `interrupted` if it was, and its statement ran once at most.
// - More requests at once than the object makes at once: all answered.
// - What a host call takes by the clock, by its function; and an
//   immediate one (the clock, random bytes, a line of the log), which
//   is made in the instruction: many in a row beside a loop that makes
//   none.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run hosts -- [--save[=AS]]
import { decode, encode } from "../src/terms.ts";
import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

const as = saving(process.argv.slice(2), "hosts");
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
const atom = (name) => ({ atom: name });
const ok = (value) => ({ tuple: [atom("ok"), value] });
const error = (reason) => ({ tuple: [atom("error"), atom(reason)] });
const map = (pairs) => ({ map: Object.entries(pairs).map(([key, value]) => [atom(key), value]) });
const same = (a, b) => hex(encode(a)) === hex(encode(b));

// The functions by their numbers (contract 09 §11).
const [FETCH, GET, PUT, DELETE, LIST, QUERY] = [4, 5, 6, 7, 8, 9];
const NAMES = ["", "", "", "", "http.fetch", "r2.get", "r2.put", "r2.delete", "r2.list", "d1.query"];
const NONE = { map: [] };

// The resources of the shards of this run (contract 09 §9.1), their
// names in order: a database, the bucket of the modules under a prefix
// of this run, and a service, once as one that knows no key.
const scope = `hosts/${run}/`;
const WEB = "https://echo.test/v1/";
const declared = [
  ["data", 6, 2, 0, "", []],
  ["files", 5, 3, 0, scope, []],
  ["web", 4, 3, 0, WEB, ["X-Echo-Secret"]],
];
const resources = Uint8Array.from([
  ...uleb(declared.length),
  ...declared.flatMap(([name, kind, rights, keyed, scope, headers]) => [...text(name), kind, rights, keyed, ...text(scope), ...uleb(headers.length), ...headers.flatMap(text)]),
]);
const bound = {
  data: { binding: "DATA" },
  files: { binding: "MODULES" },
  web: { binding: "Echo", headers: { "X-Echo-Secret": { secret: "RUNTIME_TOKEN", prefix: "Bearer " } } },
};
// The shard 1 at the time 0, with the defaults of its configuration.
const open = Uint8Array.from([1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
const granted = declared.map(([name]) => name);

/** The input of `ravm_start` for an actor `name` with `steps`. */
const starting = (name, steps) =>
  Uint8Array.from([
    ...text("calls"),
    ...text("start"),
    2,
    1,
    2,
    ...sized(encode(atom(name))),
    ...sized(encode(steps.map((step) => ({ tuple: [...step, ...Array(5 - step.length).fill(0)] })))),
    ...uleb(granted.length),
    ...granted.flatMap(text),
  ]);
/** The input of `ravm_spawn` for the request that reads its replies. */
const reading = (name) => Uint8Array.from([...text("calls"), ...text("read"), 2, 0, 1, ...sized(encode(atom(name)))]);

const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);
const result = await about();

/** The resources of the immediate calls (contract 09 §4.1), which need
 *  nothing behind them, and their kinds: in the order of their names,
 *  as a shard takes them. */
const IMMEDIATE = [
  ["dice", 2],
  ["lines", 3],
  ["time", 1],
];
const immediate = Uint8Array.from([...uleb(IMMEDIATE.length), ...IMMEDIATE.flatMap(([name, kind]) => [...text(name), kind, 0, 0, ...text(""), 0])]);
/** The input of `ravm_start` for a volatile actor `name` that makes
 *  the immediate call of `resource` `times` times (`often/3`). */
const often = (name, kind, resource, times) =>
  Uint8Array.from([
    ...text("calls"),
    ...text("often"),
    2,
    0,
    2,
    ...sized(encode(atom(name))),
    ...sized(encode({ tuple: [kind, utf8(resource), times] })),
    ...uleb(IMMEDIATE.length),
    ...IMMEDIATE.flatMap(([name]) => text(name)),
  ]);

/** A shard of this run, opened with the resources, or with `given`
 *  in their place. */
async function opened(of, declared = resources) {
  const shard = named(of);
  await ask(`${shard}/call/load`, bytes(module));
  await ask(`${shard}/bind`, JSON.stringify(bound));
  const given = await ask(`${shard}/call/resources`, declared);
  const answer = await ask(`${shard}/call/open`, open);
  expect(given.result === 0 && answer.result >= 0, `${of}: the shard opens with its resources`);
  return shard;
}

/** The replies of the actor `name`, in the order of its steps, once it
 *  has them all: asked until then, for `most` milliseconds. */
async function replies(shard, name, most = 60_000) {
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
    await sleep(200);
  }
}

const start = (shard, name, steps) => ask(`${shard}/give/start`, starting(name, steps));
const utf8 = (string) => new TextEncoder().encode(string);
const said = (reply) => JSON.parse(new TextDecoder().decode(reply.tuple[1].map.find(([key]) => key.atom === "body")[1]));
const status = (reply) => reply.tuple[1].map.find(([key]) => key.atom === "status")[1];

const shards = [];
try {
  // The services, as they answer.
  const clean = await opened("hosts");
  shards.push(clean);
  const table = `t_${run}`;
  const steps = {
    h0: [
      [PUT, "files", utf8(`${scope}a`), utf8("one"), NONE],
      [PUT, "files", utf8(`${scope}b`), utf8("two"), NONE],
      [GET, "files", utf8(`${scope}a`), NONE],
      [GET, "files", utf8(`${scope}a`), map({ offset: 1, length: 1 })],
      [GET, "files", utf8(`${scope}a`), map({ offset: 9 })],
      [GET, "files", utf8(`${scope}a`), map({ offset: { integer: "9007199254740992" }, length: { integer: "9223372036854775807" } })],
      [LIST, "files", utf8(scope), NONE],
      [LIST, "files", utf8(scope), map({ limit: 1 })],
      [LIST, "files", utf8(scope), map({ from: utf8(`${scope}a`) })],
      [DELETE, "files", utf8(`${scope}a`), NONE],
      [GET, "files", utf8(`${scope}a`), NONE],
      [DELETE, "files", utf8(`${scope}b`), NONE],
    ],
    h1: [
      [QUERY, "data", utf8(`CREATE TABLE ${table} (k TEXT PRIMARY KEY, n INTEGER, x REAL, b BLOB, z TEXT)`), [], NONE],
      [QUERY, "data", utf8(`INSERT INTO ${table} VALUES (?1, ?2, ?3, ?4, ?5)`), [utf8("a"), 7, { float: 1.5 }, { tuple: [atom("blob"), Uint8Array.of(0, 255)] }, atom("undefined")], NONE],
      [QUERY, "data", utf8(`SELECT k, n, x, b, z FROM ${table}`), [], NONE],
      [QUERY, "data", utf8(`SELECT k FROM no_${table}`), [], NONE],
      [QUERY, "data", utf8(`DROP TABLE ${table}`), [], NONE],
    ],
    h2: [
      [FETCH, "web", map({ url: utf8(`${WEB}hello?x=1`), headers: [{ tuple: [utf8("X-Asked"), utf8("yes")] }] }), NONE],
      [FETCH, "web", map({ url: utf8(`${WEB}put`), method: utf8("POST"), body: utf8("a body") }), NONE],
      [FETCH, "web", map({ url: utf8(`${WEB}status/404`) }), NONE],
      [FETCH, "web", map({ url: utf8(`${WEB}away`) }), NONE],
    ],
  };
  const began = Date.now();
  for (const [name, list] of Object.entries(steps)) {
    const started = await start(clean, name, list);
    expect(started.result === 9 && started.output?.endsWith("00"), `${name} is started with every resource`);
  }
  const [files, data, web] = await Promise.all(Object.keys(steps).map((name) => replies(clean, name)));
  result.clean_ms = Date.now() - began;

  const key = (name) => utf8(`${scope}${name}`);
  const filed = [
    ok(atom("true")),
    ok(atom("true")),
    ok(utf8("one")),
    ok(utf8("n")),
    ok(new Uint8Array()),
    ok(new Uint8Array()),
    ok(map({ keys: [key("a"), key("b")], more: atom("false") })),
    ok(map({ keys: [key("a")], more: key("a") })),
    ok(map({ keys: [key("b")], more: atom("false") })),
    ok(atom("true")),
    error("not_found"),
    ok(atom("true")),
  ];
  filed.forEach((reply, at) => expect(same(files[at], reply), `${NAMES[steps.h0[at][0]]}, step ${at}: ${JSON.stringify(decode(encode(files[at])))}`));

  const row = [utf8("a"), 7, { float: 1.5 }, { tuple: [atom("blob"), Uint8Array.of(0, 255)] }, atom("undefined")];
  expect(data[0]?.tuple[0].atom === "ok", `a table is made: ${JSON.stringify(decode(encode(data[0])))}`);
  expect(data[1]?.tuple[0].atom === "ok" && data[1].tuple[1].map.some(([key, value]) => key.atom === "changes" && value === 1), "a row is written, and counted");
  expect(same(data[2], ok(map({ columns: ["k", "n", "x", "b", "z"].map(utf8), rows: [row], changes: 0 }))), `the row is read as it was written: ${JSON.stringify(decode(encode(data[2])))}`);
  expect(data[3]?.tuple[0].atom === "error" && data[3].tuple[1].tuple?.[0].atom === "failed", `a statement the database refuses is a failure: ${JSON.stringify(decode(encode(data[3])))}`);
  expect(data[4]?.tuple[0].atom === "ok", "the table is dropped");

  const [got, posted] = [said(web[0]), said(web[1])];
  expect(got.method === "GET" && got.path === "/v1/hello?x=1" && got.asked === "yes" && got.key === "none", `a GET is sent as it was asked, without a key: ${JSON.stringify(got)}`);
  expect(posted.method === "POST" && posted.body === "a body" && posted.key === "a key", `a POST has its body and the key of its request: ${JSON.stringify(posted)}`);
  expect(got.secret === true && posted.secret === true, "the host adds the header of the resource, with the secret");
  expect(status(web[2]) === 404 && status(web[3]) === 302, "any status is an answer, and a redirect is not followed");
  expect(
    web[0].tuple[1].map.find(([key]) => key.atom === "headers")[1].some((pair) => same(pair, { tuple: [utf8("x-echo"), utf8("said")] })),
    "the headers of the answer are given, their names in lower case",
  );

  // The same results, given to the runtime without Wasm: its actors end
  // with the same replies. Only for the files, whose results say
  // nothing of this run but its keys.
  const native = transcript("hosts", hex(resources), hex(starting("h0", steps.h0)), hex(reading("h0")), ...files.map((reply) => hex(encode(reply))));
  expect(native.asked.join(" ") === steps.h0.map(() => "0:files").join(" "), `the runtime without Wasm asks for the same: ${native.asked}`);
  expect(same(decode(bytes(native.replies), true).tuple[1].reverse(), files), "the runtime without Wasm ends with the same replies");
  const counted = (await ask(`${clean}/watch`)).made;
  expect(counted.taken === 21 && counted.answered === 21 && counted.begun === 6, `every request was taken and answered, and those that are made once begun: ${JSON.stringify(counted)}`);
  result.clean = counted;

  // What goes wrong with a service, and a result twice: one reply each.
  const mishaps = await opened("hosts-mishaps");
  shards.push(mishaps);
  // The third is slow past its time.
  await ask(`${mishaps}/mishaps`, JSON.stringify(["fail", "twice", "slow"]));
  await start(mishaps, "h0", [
    [GET, "files", key("none"), NONE],
    [GET, "files", key("none"), NONE],
    [GET, "files", key("none"), map({ timeout: 100 })],
    [GET, "files", key("none"), NONE],
  ]);
  const failed = await replies(mishaps, "h0");
  expect(same(failed[0], error("unavailable")), "a service that is not reached is `unavailable`");
  expect(same(failed[1], error("not_found")), "a result that is given twice is one reply");
  expect(same(failed[2], error("timeout")) && same(failed[3], error("not_found")), "an answer that comes after its time is `timeout`, and the next request is answered");
  result.mishaps = (await ask(`${mishaps}/watch`)).made;

  // The object ends at a step of a request. Nothing asks it until its
  // alarm has brought it back.
  const ends = [];
  const lost = async (step, once) => {
    const shard = await opened(`hosts-${step}`);
    shards.push(shard);
    const table = `e_${run}_${step.replace("-", "_")}`;
    if (once) {
      await start(shard, "h1", [[QUERY, "data", utf8(`CREATE TABLE ${table} (n INTEGER)`), [], NONE]]);
      await replies(shard, "h1");
    }
    const { memory } = await ask(`${shard}/watch`);
    await ask(`${shard}/mishaps`, JSON.stringify([step]));
    const began = Date.now();
    const list = once ? [[QUERY, "data", utf8(`INSERT INTO ${table} VALUES (1)`), [], NONE]] : [[PUT, "files", key(step), utf8(step), NONE], [GET, "files", key(step), NONE]];
    // The call that starts the actor may be ended with the object.
    await start(shard, "h0", list).catch(() => undefined);
    // The alarm alone: a call of the door would activate the shard.
    let back;
    for (let tries = 0; tries < 40 && back === undefined; tries += 1) {
      await sleep(500);
      const watched = await ask(`${shard}/watch`).catch(() => undefined);
      if (watched !== undefined && watched.memory !== memory && watched.open) back = watched;
    }
    expect(back !== undefined, `${step}: the alarm brings the object back`);
    const given = await replies(shard, "h0");
    const entry = { step, once, back_ms: Date.now() - began, replies: given.map((reply) => JSON.stringify(decode(encode(reply)))) };
    if (once) {
      await start(shard, "h2", [[QUERY, "data", utf8(`SELECT count(*) AS n FROM ${table}`), [], NONE], [QUERY, "data", utf8(`DROP TABLE ${table}`), [], NONE]]);
      const [count] = await replies(shard, "h2");
      entry.rows = count.tuple[1].map?.find(([key]) => key.atom === "rows")[1][0][0];
      const begun = step !== "end-taken" && step !== "end-answered";
      expect(same(given[0], begun ? error("interrupted") : given[0]) && (begun || given[0].tuple[0].atom === "ok"), `${step}: a statement that was begun is \`interrupted\`, and another is made: ${entry.replies}`);
      expect(entry.rows === (step === "end-begun" ? 0 : 1), `${step}: the statement ran once at most: ${entry.rows}`);
    } else {
      expect(same(given[0], ok(atom("true"))) && same(given[1], ok(utf8(step))), `${step}: a request that may be made again is made again: ${entry.replies}`);
      await start(shard, "h3", [[DELETE, "files", key(step), NONE]]);
      await replies(shard, "h3");
    }
    ends.push(entry);
  };
  for (const step of ["end-taken", "end-made", "end-given", "end-answered"]) await lost(step, false);
  for (const step of ["end-taken", "end-begun", "end-made", "end-given", "end-answered"]) await lost(step, true);
  result.ends = ends;

  // More at once than the object makes at once.
  const many = await opened("hosts-many");
  shards.push(many);
  const names = ["h0", "h1", "h2", "h3", "h4", "h5", "h6", "h7"];
  await ask(`${many}/mishaps`, JSON.stringify(Array(16).fill("slow")));
  await Promise.all(names.map((name) => start(many, name, [[GET, "files", key("none"), NONE], [GET, "files", key("none"), NONE]])));
  const all = await Promise.all(names.map((name) => replies(many, name)));
  expect(all.every((given) => given.length === 2 && given.every((reply) => same(reply, error("not_found")))), "sixteen requests of eight actors are all answered");
  const bounded = (await ask(`${many}/watch`)).made;
  expect(bounded.most <= 6 && bounded.most >= 2 && bounded.waited >= 1, `the object makes six at once at most, and the others wait: ${JSON.stringify(bounded)}`);
  result.many = bounded;

  // What a call takes: an actor that makes one kind twenty times.
  const timed = await opened("hosts-timed");
  shards.push(timed);
  const kinds = {
    "r2.put": [PUT, "files", key("timed"), utf8("x".repeat(1024)), NONE],
    "r2.get": [GET, "files", key("timed"), NONE],
    "r2.delete": [DELETE, "files", key("timed"), NONE],
    "d1.query": [QUERY, "data", utf8("SELECT 1 AS n"), [], NONE],
    "http.fetch": [FETCH, "web", map({ url: utf8(`${WEB}hello`) }), NONE],
  };
  // By the clock of this script, which the door and the asking are
  // part of, and by what the object wrote: the commits and the rows of
  // a request, with the turn that asked and the turn that took the
  // reply.
  result.each = {};
  for (const [at, [kind, step]] of Object.entries(kinds).entries()) {
    const before = (await ask(`${timed}/watch`)).written;
    const began = Date.now();
    await start(timed, names[at], Array(20).fill(step));
    await replies(timed, names[at]);
    const ms = Date.now() - began;
    const after = (await ask(`${timed}/watch`)).written;
    result.each[kind] = { ms: Math.round(ms / 2) / 10, commits: Math.round((after.commits - before.commits) / 2) / 10, rows_written: Math.round((after.rows_written - before.rows_written) / 2) / 10 };
  }

  // An immediate call is made in the instruction, with no request and
  // no commit of its own: an actor that makes one many times in a row,
  // beside one that only loops as often. By the clock of this script,
  // from the start until the shard rests, the least of three.
  const quick = await opened("hosts-quick", immediate);
  shards.push(quick);
  const MANY = 200_000;
  const LINES = 5_000;
  const loop = async (at, kind, resource, times) => {
    let least = Infinity;
    for (let round = 0; round < 3; round += 1) {
      const name = names[at];
      const began = performance.now();
      const started = await ask(`${quick}/give/start`, often(name, kind, resource, times));
      await ask(`${quick}/settle`);
      least = Math.min(least, performance.now() - began);
      expect(started.result >= 0, `an actor that makes ${times} immediate calls is started: ${JSON.stringify(started)}`);
      const [done] = await replies(quick, name);
      expect(done?.atom === "done", `and makes them all: ${JSON.stringify(done)}`);
    }
    return least;
  };
  const bare = { [MANY]: await loop(0, 0, "time", MANY), [LINES]: await loop(1, 0, "time", LINES) };
  result.immediate = { loop_ns: Math.round((bare[MANY] * 1e6) / MANY) };
  for (const [at, [kind, resource, times, as]] of [
    [1, "time", MANY, "clock.now"],
    [2, "dice", MANY, "random.bytes"],
    [3, "lines", LINES, "log.write"],
  ].entries()) {
    const ms = await loop(at + 2, kind, resource, times);
    // What the call adds to a turn of the loop, in nanoseconds: the
    // difference of two times that each hold a request or two of this
    // script, so no less than some thousand of them can be told.
    result.immediate[as] = { calls: times, ms: Math.round(ms), ns_each: Math.round(((ms - bare[times]) * 1e6) / times) };
  }
} finally {
  for (const shard of shards) await ask(`${shard}/clear`).catch(() => undefined);
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) process.exit(1);
