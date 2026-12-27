// The way from a sandbox to a Container (issue #213, contract 09 §4.6):
// an instance of a Container that is given the files of the sandbox of
// its name reads and writes its transfers and its store, through the
// Worker, and what that takes.
//
// - An instance that was not given the files of a sandbox reaches none,
//   and one of another name not those of this one.
// - A file of 1, 10 and 100 MiB is put by the Container and read again,
//   the same bytes: the store for every size, a transfer where one
//   holds it. A transfer past its bound is refused.
// - The same from an instance that does not run, which is started for
//   it, and from one that slept after a minute alone.
// - With `--real`, the whole way with a sandbox of the sandbox's own
//   Worker (the binding `SANDBOX`): a command puts a transfer, the
//   Container of the same name reads it and puts its result, and a
//   command takes that in; against the same bytes made in the
//   Container alone.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run handover -- [--real] [--sizes=1,10,100] [--no-sleep] [--save[=AS]]
import { createHash } from "node:crypto";

import { decode, encode } from "../src/terms.ts";
import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

const words = process.argv.slice(2);
const as = saving(words, "handover");
const real = words.includes("--real");
const slept = !words.includes("--no-sleep");
const SIZES = (words.find((word) => word.startsWith("--sizes="))?.slice(8) ?? "1,10,100").split(",").map(Number);
if (SIZES.length === 0 || !SIZES.every((size) => Number.isInteger(size) && size >= 1 && size <= 100)) {
  console.error("--sizes=N,… are megabytes, 1 to 100");
  process.exit(2);
}
const MIB = 1 << 20;
const TRANSFER_MIB = 16;
// The whole way is by a transfer.
if (real && !SIZES.some((size) => size <= TRANSFER_MIB)) {
  console.error(`--real needs a size a transfer holds (${TRANSFER_MIB} MiB at most)`);
  process.exit(2);
}
const [module] = transcript("assemble", "cloudflare/runtime/modules/calls.rasm").modules;
const run = `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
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
const map = (pairs) => ({ map: Object.entries(pairs).map(([key, value]) => [atom(key), value]) });
const shown = (reply) => JSON.stringify(decode(encode(reply))).slice(0, 400);

// The functions by their numbers (contract 09 §11).
const [EXEC, REQUEST] = [10, 13];
// A file of 100 MiB takes more than the time a request has by itself.
const LONG = map({ timeout: 600_000 });

// The resources of the shard (contract 09 §9.1), their names in order:
// the Containers of this run without the files of a sandbox, the
// sandboxes of this run, and the Containers with the files. A Container
// and a sandbox of one name are of one scope.
const scope = `sb-${run}-`;
const declared = [
  ["bare", 8, 3, 0, scope, []],
  ["box", 7, 3, 0, scope, []],
  ["tank", 8, 3, 0, scope, []],
];
const resources = Uint8Array.from([
  ...uleb(declared.length),
  ...declared.flatMap(([name, kind, rights, keyed, scope, headers]) => [...text(name), kind, rights, keyed, ...text(scope), ...uleb(headers.length), ...headers.flatMap(text)]),
]);
const bound = { bare: { binding: "VESSEL" }, box: { binding: real ? "SANDBOX" : "STAND" }, tank: { binding: "VESSEL", files: "FILES" } };
// The shard 1 at the time 0, with the defaults of its configuration.
const open = Uint8Array.from([1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
const all = declared.map(([name]) => name);

/** The input of `ravm_start` for an actor `name` with `steps`. */
const starting = (name, steps) =>
  Uint8Array.from([
    ...text("calls"),
    ...text("start"),
    2,
    1,
    2,
    ...sized(encode(atom(name))),
    ...sized(encode(steps.map((step) => ({ tuple: [...step, ...Array(6 - step.length).fill(0)] })))),
    ...uleb(all.length),
    ...all.flatMap(text),
  ]);
/** The input of `ravm_spawn` for the request that reads its replies. */
const reading = (name) => Uint8Array.from([...text("calls"), ...text("read"), 2, 0, 1, ...sized(encode(atom(name)))]);

const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);
const result = { ...(await about()), real, sizes_mib: SIZES };

/** The replies of the actor `name`, in the order of its steps, once it
 *  has them all. */
async function replies(shard, name, most = 900_000) {
  for (const until = Date.now() + most; ; ) {
    const { reason } = await ask(`${shard}/request`, reading(name));
    const said = reason === undefined ? undefined : decode(bytes(reason), true);
    if (said?.tuple !== undefined) return said.tuple[1].reverse();
    if (Date.now() > until) throw new Error(`${name} has no replies: ${JSON.stringify(said)}`);
    await sleep(50);
  }
}

const names = new Set();
/** The name of a Container of this run, and of the sandbox of its name. */
const at = (of) => {
  names.add(`${scope}${of}`);
  return utf8(`${scope}${of}`);
};
/** A step: a request of the Container `of` through `resource`. */
const req = (resource, of, method, path) => [REQUEST, resource, at(of), map({ method: utf8(method), path: utf8(path) }), LONG];
/** A step: a command of the sandbox `of`. */
const exec = (of, line) => [EXEC, "box", at(of), map({ cmd: utf8(line) }), map({ timeout: 300_000 })];
const stop = (of) => ask(`/vessel/${scope}${of}/stop`);
/** The status of an answer and its body as JSON; of a command, what it
 *  printed and its code. */
function answered(reply) {
  if (reply?.tuple?.[0]?.atom !== "ok") return { status: null, said: shown(reply) };
  const field = (name) => reply.tuple[1].map.find(([key]) => key.atom === name)?.[1];
  if (field("stdout") !== undefined) return { code: field("code"), stdout: Buffer.from(field("stdout")).toString(), stderr: Buffer.from(field("stderr")).toString() };
  const body = Buffer.from(field("body")).toString();
  let json;
  try {
    json = JSON.parse(body);
  } catch {
    json = undefined;
  }
  return { status: field("status"), body, json };
}
// The module knows eight names of actors (h0 to h7): a shard has that
// many, and the next actor is of a new shard.
const NAMES = 8;
const shards = [];
let actors = 0;
/** One actor with `steps`: what it was answered, and how long that took,
 *  without the opening of a shard. */
async function made(steps) {
  if (actors % NAMES === 0) {
    const shard = named(`handover-${shards.length}`);
    shards.push(shard);
    await ask(`${shard}/call/load`, bytes(module));
    await ask(`${shard}/bind`, JSON.stringify(bound));
    const given = await ask(`${shard}/call/resources`, resources);
    const answer = await ask(`${shard}/call/open`, open);
    if (given.result !== 0 || answer.result < 0) throw new Error(`the shard does not open with its resources: ${JSON.stringify([given, answer])}`);
  }
  const shard = shards.at(-1);
  const name = `h${actors % NAMES}`;
  actors += 1;
  const from = Date.now();
  const started = await ask(`${shard}/give/start`, starting(name, steps));
  if (!(started.result >= 0)) throw new Error(`${name} is not started: ${JSON.stringify(started)}`);
  const given = (await replies(shard, name)).map(answered);
  return [given, Date.now() - from];
}
/** One request, and how long it took. */
const one = async (step) => {
  const [[reply], ms] = await made([step]);
  return [reply, ms];
};

try {

  // An instance that was not given the files of a sandbox reaches none.
  const [none] = await one(req("bare", "n", "POST", "/take?kind=store&name=f1"));
  expect(none.status === 500, `a Container without the files of a sandbox reaches none: ${JSON.stringify(none)}`);

  // One that was: a file that is not there, then files by size.
  const [absent, first_ms] = await one(req("tank", "a", "POST", "/take?kind=store&name=f1"));
  expect(absent.status === 404, `a file that is not there: ${JSON.stringify(absent)}`);
  result.first_ms = first_ms;
  result.files = [];
  for (const kind of ["store", "transfer"]) {
    for (const size of SIZES.filter((size) => kind === "store" || size <= TRANSFER_MIB)) {
      const [put, put_ms] = await one(req("tank", "a", "POST", `/make?kind=${kind}&name=f${size}&n=${size * MIB}`));
      const [got, get_ms] = await one(req("tank", "a", "POST", `/take?kind=${kind}&name=f${size}`));
      expect(put.status === 200 && got.status === 200 && got.json?.bytes === size * MIB && got.json.crc === put.json?.crc, `${kind}, ${size} MiB: put and read again, the same bytes: ${JSON.stringify(put)} ${JSON.stringify(got)}`);
      result.files.push({ kind, mib: size, put_ms, put_inside_ms: put.json?.ms, get_ms, get_inside_ms: got.json?.ms });
    }
  }
  const [large] = await one(req("tank", "a", "POST", `/make?kind=transfer&name=large&n=${(TRANSFER_MIB + 1) * MIB}`));
  expect(large.status === 413, `a transfer past its bound is refused: ${JSON.stringify(large)}`);
  // The files are those of the sandbox of the instance's name alone.
  const [other] = await one(req("tank", "b", "POST", `/take?kind=store&name=f${SIZES[0]}`));
  expect(other.status === 404, `an instance of another name has not these files: ${JSON.stringify(other)}`);

  // An instance that does not run is started for the request, and is
  // given the files again.
  const least = SIZES[0];
  const [, warm_ms] = await one(req("tank", "a", "POST", `/take?kind=store&name=f${least}`));
  expect((await stop("a")).stopped === true, "the instance is ended");
  await sleep(1000);
  const [cold, cold_ms] = await one(req("tank", "a", "POST", `/take?kind=store&name=f${least}`));
  expect(cold.status === 200 && cold.json?.bytes === least * MIB, `an instance that is started for it reads the file: ${JSON.stringify(cold)}`);
  result.start = { mib: least, warm_ms, cold_ms };

  if (slept) {
    // Left alone for more than the minute an instance is kept.
    const [before] = await one(req("tank", "a", "GET", "/born"));
    await sleep(75_000);
    const [after, woken_ms] = await one(req("tank", "a", "POST", `/take?kind=store&name=f${least}`));
    const [born] = await one(req("tank", "a", "GET", "/born"));
    expect(after.status === 200 && after.json?.bytes === least * MIB && born.json?.born !== before.json?.born, `an instance that slept is started anew and reads the file: ${JSON.stringify(after)} ${JSON.stringify(born)}`);
    result.slept = { mib: least, ms: woken_ms };
  }

  const [dropped] = await one(req("tank", "a", "POST", `/drop?kind=store&name=f${least}`));
  const [gone] = await one(req("tank", "a", "POST", `/take?kind=store&name=f${least}`));
  expect(dropped.status === 200 && gone.status === 404, `a file that was deleted is not there: ${JSON.stringify(dropped)} ${JSON.stringify(gone)}`);

  if (real) {
    // The whole way: the sandbox puts a transfer, the Container of its
    // name works on it, and the sandbox takes in what came of it. The
    // instance does not run at the first size and runs at the next.
    result.way = [];
    for (const size of SIZES.filter((size) => size <= TRANSFER_MIB)) {
      const running = result.way.length > 0;
      const entry = { mib: size, running };
      const [out, out_ms] = await one(exec("w", `head -c ${size * MIB} /dev/zero | transfer put in.bin`));
      const [work, work_ms] = await one(req("tank", "w", "POST", "/work?from=in.bin&to=out.bin"));
      const [back, back_ms] = await one(exec("w", "transfer get out.bin | md5sum"));
      expect(out.code === 0, `${size} MiB: the sandbox puts a transfer: ${JSON.stringify(out)}`);
      expect(work.status === 200 && work.json?.bytes === size * MIB, `${size} MiB: the Container reads it and puts its result: ${JSON.stringify(work)}`);
      // The bytes the sandbox put, and not only as many.
      const digest = createHash("md5").update(Buffer.alloc(size * MIB)).digest("hex");
      expect(back.code === 0 && back.stdout.startsWith(digest), `${size} MiB: the sandbox takes the result in, the bytes it put: ${JSON.stringify(back)}`);
      // The same bytes, made where they are worked on.
      const [alone, alone_ms] = await one(req("tank", "w", "POST", `/local?n=${size * MIB}`));
      expect(alone.status === 200 && alone.json?.bytes === size * MIB, `${size} MiB: the same in the Container alone: ${JSON.stringify(alone)}`);
      result.way.push({ ...entry, out_ms, work_ms, work_inside_ms: work.json?.ms, back_ms, whole_ms: out_ms + work_ms + back_ms, alone_ms });
    }
  }
} finally {
  for (const shard of shards) await ask(`${shard}/clear`).catch(() => undefined);
  for (const name of names) {
    await ask(`/vessel/${name}/stop`).catch(() => undefined);
    await ask(`/files/${name}/clear`).catch(() => undefined);
    if (real) await ask(`/sandbox/${name}/clear`).catch(() => undefined);
  }
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) process.exit(1);
