// A sandbox through a capability (issue #218, contract 09 §4.5): actors
// of a shard run commands in a sandbox and read and write its files,
// each through a capability, and are answered once.
//
// The sandboxes are those of a binding of the Worker. By default that
// is `STAND`, a stand-in of the Worker itself (`src/stand.ts`) that can
// be told to be lost at a step of a call. `--binding=NAME` names the
// class of the sandbox itself, which is then asked the same and
// measured, without the parts that lose it (`--real`).
//
// - The replies are what the sandbox gives: what a command printed, its
//   status and its code, a file read as it was written, and a command
//   that reached its limit as the answer it is.
// - An actor that was not granted the resource has no capability.
// - The same results given to the runtime without Wasm leave its actor
//   with the same replies.
// - The sandbox is lost under a call: before anything is stored, after
//   the command's changes are stored, and after the command acted
//   outside the sandbox. A command of a sandbox that knows no key is
//   run again only if nothing of it is stored, and is `interrupted`
//   otherwise; one of a sandbox that knows keys is asked again with its
//   key and answered with what came of the first. No command runs
//   twice: it counts its runs in a file.
// - An object that is ended for its memory, and a file that does not
//   fit: the signs that the work belongs in a Container.
// - The object of the shard is ended while a command runs. Its alarm
//   brings it back; a command of a keyed sandbox is asked again and
//   answered, another is `interrupted`.
// - A command that takes seconds does not hold up another actor.
// - What a call takes by the clock, by its function.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run sandbox -- [--binding=NAME --real] [--save[=AS]]
import { decode, encode } from "../src/terms.ts";
import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

const words = process.argv.slice(2);
const as = saving(words, "sandbox");
const real = words.includes("--real");
const binding = words.find((word) => word.startsWith("--binding="))?.slice("--binding=".length) ?? "STAND";
// The door that deletes a sandbox of a test knows that binding alone.
if (real && binding !== "SANDBOX") {
  console.error("--real is of the binding SANDBOX: --binding=SANDBOX --real");
  process.exit(2);
}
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
const ok = (value) => ({ tuple: [atom("ok"), value] });
const error = (reason) => ({ tuple: [atom("error"), typeof reason === "string" ? atom(reason) : reason] });
const failed = (said) => error({ tuple: [atom("failed"), utf8(said)] });
const map = (pairs) => ({ map: Object.entries(pairs).map(([key, value]) => [atom(key), value]) });
const same = (a, b) => hex(encode(a)) === hex(encode(b));
const shown = (reply) => JSON.stringify(decode(encode(reply)));

// The functions by their numbers (contract 09 §11).
const [EXEC, READ, WRITE] = [10, 11, 12];
const NONE = { map: [] };

// The resources of the shards of this run (contract 09 §9.1), their
// names in order: the sandboxes of this run, once as those of a class
// that knows no key and once as those of one that does.
const scope = `sb-${run}-`;
const declared = [
  ["box", 7, 3, 0, scope, []],
  ["kbox", 7, 3, 1, scope, []],
];
const resources = Uint8Array.from([
  ...uleb(declared.length),
  ...declared.flatMap(([name, kind, rights, keyed, scope, headers]) => [...text(name), kind, rights, keyed, ...text(scope), ...uleb(headers.length), ...headers.flatMap(text)]),
]);
const bound = { box: { binding }, kbox: { binding } };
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
const result = { ...(await about()), binding, real };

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
async function replies(shard, name, most = 90_000) {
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

const start = (shard, name, steps, granted) => ask(`${shard}/give/start`, starting(name, steps, granted));
/** The name of a sandbox of this run, and the calls of an actor to it. */
const box = (of) => utf8(`${scope}${of}`);
const exec = (resource, of, request, opts = NONE) => [EXEC, resource, box(of), map(request), opts];
const read = (resource, of, path) => [READ, resource, box(of), utf8(path), NONE];
const write = (resource, of, path, body) => [WRITE, resource, box(of), utf8(path), body, NONE];
const cmd = (line, stdin) => ({ cmd: utf8(line), ...(stdin === undefined ? {} : { stdin: utf8(stdin) }) });
/** What a command that ended gave. */
const ran = (code, stdout, more = {}) => ok(map({ status: atom("exited"), code, stdout: utf8(stdout), stderr: new Uint8Array(), truncated: atom("false"), ...more }));
// A command that counts its runs in the file `/count`, and one that takes
// some time: of the stand-in, and of a shell.
const COUNT = real ? "n=$(($(cat /count 2>/dev/null || echo 0) + 1)); printf %s $n > /count; echo $n" : "count";
// A sleep in a sandbox takes no time of the world, so its command computes:
// `--loop=N` turns of a loop of the shell for a second asked (5,000, a
// second in local workerd).
const LOOP = Number(process.argv.find((arg) => arg.startsWith("--loop="))?.slice(7) ?? 5000);
// It counts its runs in a file and says the count, so that one run a
// second time under another key would show.
const WAITED = real ? "waited 1\n" : "waited\n";
const waiting = (ms) => (real ? `n=$(($(cat /waits 2>/dev/null || echo 0) + 1)); printf %s $n > /waits; i=0; while [ $i -lt ${Math.round((ms / 1000) * LOOP)} ]; do i=$((i+1)); done; echo waited $n` : `wait ${ms}`);
const field = (reply, name) => reply.tuple[1].map?.find(([key]) => key.atom === name)?.[1];

const shards = [];
const stands = new Set();
/** A sandbox of this run, to be cleared: its door, if it is the stand-in. */
const stand = (of) => {
  stands.add(`${scope}${of}`);
  return `/stand/${scope}${of}`;
};

try {
  // The sandbox, as it answers.
  const clean = await opened("sandbox");
  shards.push(clean);
  stand("a");
  const steps = [
    exec("box", "a", cmd("echo hi")),
    exec("box", "a", cmd("cat", "what was put in")),
    write("box", "a", "/work/a.txt", utf8("the bytes of a file")),
    read("box", "a", "/work/a.txt"),
    read("box", "a", "/work/none"),
    exec("box", "a", cmd("exit 3")),
  ];
  // Of the stand-in alone: its commands and its room.
  const stood = [
    exec("box", "a", { ...cmd("spin"), limit: 1000 }),
    exec("box", "a", cmd("print 1500000")),
    write("box", "a", "/work/large", new Uint8Array(48 << 10)),
  ];
  const began = Date.now();
  const started = await start(clean, "h0", real ? steps : [...steps, ...stood]);
  expect(started.result === 9 && started.output?.endsWith("00"), `an actor is started with every resource: ${JSON.stringify(started)}`);
  // An actor that was granted nothing has no capability to ask with.
  await start(clean, "h1", [exec("box", "a", cmd("echo hi"))], []);
  const [given, bare] = await Promise.all([replies(clean, "h0"), replies(clean, "h1")]);
  result.clean_ms = Date.now() - began;
  const wanted = [ran(0, "hi\n"), ran(0, "what was put in"), ok(atom("true")), ok(utf8("the bytes of a file")), error("not_found"), ran(3, "")];
  wanted.forEach((reply, at) => expect(same(given[at], reply), `step ${at}: ${shown(given[at])}`));
  expect(same(bare[0], atom("none")), `an actor without the capability asks nothing: ${shown(bare[0])}`);
  if (!real) {
    const [spun, printed, large] = given.slice(wanted.length);
    expect(field(spun, "status")?.atom === "timeout" && spun.tuple[0].atom === "ok", `a command that reached its limit is an answer: ${shown(spun)}`);
    expect(field(printed, "truncated")?.atom === "true" && field(printed, "stdout").length < 1 << 20, "what a command printed is cut to what a message holds, and said to be");
    expect(same(large, failed("no_room")), `a file that does not fit is \`no_room\`: ${shown(large)}`);
  }

  // The same results, given to the runtime without Wasm: its actor
  // ends with the same replies.
  const native = transcript("hosts", hex(resources), hex(starting("h0", steps)), hex(reading("h0")), ...given.slice(0, steps.length).map((reply) => hex(encode(reply))));
  // A command is made once at most, and a file again.
  expect(native.asked.join(" ") === steps.map(([kind]) => `${kind === EXEC ? 2 : 0}:box`).join(" "), `the runtime without Wasm asks for the same: ${native.asked}`);
  expect(same(decode(bytes(native.replies), true).tuple[1].reverse(), given.slice(0, steps.length)), "the runtime without Wasm ends with the same replies");
  result.clean = (await ask(`${clean}/watch`)).made;

  if (!real) {
    // The sandbox is lost under a call. Each case has a sandbox of its
    // own, whose command counts its runs in a file.
    const losses = [];
    const lost = await opened("sandbox-lost");
    shards.push(lost);
    const cases = [
      // resource, trouble, the reply, and what the file of the runs holds
      ["box", "lose-before", ran(0, "1\n"), "1"],
      ["box", "lose-after", error("interrupted"), "1"],
      ["box", "outside", error("interrupted"), null],
      ["box", "memory", failed("out_of_memory"), null],
      ["kbox", "lose-before", ran(0, "1\n"), "1"],
      ["kbox", "lose-after", ran(0, "1\n"), "1"],
      ["kbox", "outside", error("interrupted"), null],
    ];
    for (const [at, [resource, trouble, reply, runs]] of cases.entries()) {
      const of = `l${at}`;
      await ask(`${stand(of)}/troubles`, JSON.stringify([trouble]));
      const name = `h${at}`;
      await start(lost, name, [exec(resource, of, cmd(COUNT)), read(resource, of, "/count")]);
      const [counted, file] = await replies(lost, name);
      expect(same(counted, reply), `${resource}, ${trouble}: ${shown(counted)}`);
      expect(same(file, runs === null ? error("not_found") : ok(utf8(runs))), `${resource}, ${trouble}: the command ran ${runs ?? "not at all"}: ${shown(file)}`);
      losses.push({ resource, trouble, reply: shown(counted), runs: shown(file) });
    }
    // A file is written again, and read again.
    await ask(`${stand("lw")}/troubles`, JSON.stringify(["lose-after", "lose-before"]));
    await start(lost, "h7", [write("box", "lw", "/f", utf8("kept")), read("box", "lw", "/f")]);
    const [written, back] = await replies(lost, "h7");
    expect(same(written, ok(atom("true"))) && same(back, ok(utf8("kept"))), `a file is written and read again when the sandbox was lost: ${shown(written)} ${shown(back)}`);
    result.losses = losses;
    result.lost = (await ask(`${lost}/watch`)).made;
  }

  {
    // The object of the shard is ended while a command runs, and for
    // the stand-in the sandbox loses its answer too. The alarm of the
    // shard brings it back, and nothing asks it meanwhile.
    const ends = [];
    for (const [resource, troubles, reply] of [
      ["box", [], error("interrupted")],
      ["kbox", [], ran(0, "1\n")],
      ...(real ? [] : [["kbox", ["lose-after"], ran(0, "1\n")]]),
    ]) {
      const of = `e${ends.length}`;
      const shard = await opened(`sandbox-${of}`);
      shards.push(shard);
      const door = stand(of);
      if (!real) await ask(`${door}/troubles`, JSON.stringify(troubles));
      const { memory } = await ask(`${shard}/watch`);
      const began = Date.now();
      await start(shard, "h0", [exec(resource, of, cmd(waiting(real ? 3000 : 1500))), exec(resource, of, cmd(COUNT)), read(resource, of, "/count")]);
      await sleep(500);
      await ask(`${shard}/end`).catch(() => undefined);
      let back;
      for (let tries = 0; tries < 40 && back === undefined; tries += 1) {
        await sleep(500);
        const watched = await ask(`${shard}/watch`).catch(() => undefined);
        if (watched !== undefined && watched.memory !== memory && watched.open) back = watched;
      }
      expect(back !== undefined, `${resource}: the alarm brings the object of the shard back`);
      const [waited, counted, file] = await replies(shard, "h0");
      const entry = { resource, troubles, back_ms: Date.now() - began, replies: [waited, counted, file].map(shown) };
      expect(same(waited, resource === "box" ? error("interrupted") : ran(0, WAITED)), `${resource}: a command the shard was lost under: ${entry.replies[0]}`);
      expect(same(counted, reply) || resource === "box", `${resource}: the next command: ${entry.replies[1]}`);
      // Once, or not at all when the object was lost before the
      // command was made: it was begun then, and is answered
      // `interrupted` and not made again (contract 09 §5.3).
      const never = resource === "box" && same(counted, error("interrupted")) && same(file, error("not_found"));
      expect(same(file, ok(utf8("1"))) || never, `${resource}: the next command ran once: ${entry.replies[2]}`);
      ends.push(entry);
    }
    result.ends = ends;

    // A command of seconds, and another actor meanwhile.
    const busy = await opened("sandbox-busy");
    shards.push(busy);
    stand("slow");
    stand("quick");
    const from = Date.now();
    await start(busy, "h0", [exec("box", "slow", cmd(waiting(4000)))]);
    await start(busy, "h1", [exec("box", "quick", cmd("echo hi"))]);
    await replies(busy, "h1");
    const quick_ms = Date.now() - from;
    await replies(busy, "h0");
    const slow_ms = Date.now() - from;
    // Two sandboxes that compute may share a thread, as all of local
    // workerd do: for the sandbox's own class this is measured, not held.
    expect(real || (quick_ms < 3000 && slow_ms >= 4000), `an actor is answered while a command of another runs: ${quick_ms} ms, ${slow_ms} ms`);
    result.beside = { quick_ms, slow_ms };
  }

  // What a call takes: an actor that makes one kind twenty times.
  const timed = await opened("sandbox-timed");
  shards.push(timed);
  stand("t");
  const kinds = {
    "sandbox.write": write("box", "t", "/work/timed", utf8("x".repeat(1024))),
    "sandbox.read": read("box", "t", "/work/timed"),
    "sandbox.exec": exec("box", "t", cmd("echo hi")),
    "sandbox.exec, keyed": exec("kbox", "t", cmd("echo hi")),
  };
  result.each = {};
  for (const [at, [kind, step]] of Object.entries(kinds).entries()) {
    const before = (await ask(`${timed}/watch`)).written;
    const from = Date.now();
    await start(timed, `h${at}`, Array(20).fill(step));
    const given = await replies(timed, `h${at}`);
    const ms = Date.now() - from;
    expect(given.every((reply) => reply.tuple[0].atom === "ok"), `${kind}: twenty answers: ${shown(given.find((reply) => reply.tuple[0].atom !== "ok") ?? given[0])}`);
    const after = (await ask(`${timed}/watch`)).written;
    result.each[kind] = { ms: Math.round(ms / 2) / 10, commits: Math.round((after.commits - before.commits) / 2) / 10, rows_written: Math.round((after.rows_written - before.rows_written) / 2) / 10 };
  }
} finally {
  for (const shard of shards) await ask(`${shard}/clear`).catch(() => undefined);
  for (const name of stands) await ask(`/${real ? "sandbox" : "stand"}/${name}/clear`).catch(() => undefined);
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) process.exit(1);
