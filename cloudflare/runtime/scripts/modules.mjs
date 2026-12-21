// Modules from R2 (specification §11, docs/ravm/platform.md §16):
//
// - A module file is kept in R2 under its identity once the runtime has
//   taken it; bytes that are not a module are refused.
// - A shard that was opened with the standard library alone is given the
//   durable counter from R2, runs it, and goes on with it after its
//   object was ended: the next life loads it before its opening.
// - A shard that a host is to open is given it before the opening.
// - An identity that R2 has nothing under, and bytes under an identity
//   that are not the module of it, are refused, and change nothing.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run modules -- [--save[=AS]]
import { execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

const as = saving(process.argv.slice(2), "modules");
const inputs = transcript("memory");
// The first module of the memory transcript is the durable counter.
const counter = bytes(inputs.load[0]);
const identity = createHash("sha256").update(counter).digest("hex");

/** A request to the door whose answer may be a refusal: its status, and
 *  what it answered. */
async function attempt(path, body) {
  try {
    return { status: 200, ...(await ask(path, body)) };
  } catch (error) {
    const [, status, text] = /: (\d{3}) (.*)$/s.exec(error.message) ?? [];
    if (status === undefined) throw error;
    return { status: Number(status), ...JSON.parse(text) };
  }
}

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** The reason the actor of a request ends with when the count is one:
 *  `{count, 1}` as a document (contract 02). */
const ONE = "0108020305636f756e740102";

/** The count of the counter, as the actor of a request ends with it. */
async function count(shard) {
  for (let tries = 1; ; tries += 1) {
    try {
      const answer = await ask(`${shard}/request`, bytes(inputs.ask));
      if (answer.result !== 0) throw new Error(`the request was refused: ${answer.result}`);
      return answer.reason;
    } catch (error) {
      // An object that is still ending fails a call.
      if (tries === 10) throw error;
      await sleep(200);
    }
  }
}

/** Spawns the counter and has it count one. */
async function counting(shard) {
  const spawned = await ask(`${shard}/give/spawn`, bytes(inputs.counter));
  if (spawned.result < 0) throw new Error(`the counter was refused: ${spawned.result}`);
  let where = await ask(`${shard}/give/whereis`, bytes(inputs.where));
  for (let tries = 1; where.output?.length !== 16 && tries < 20; tries += 1) {
    await sleep(100);
    where = await ask(`${shard}/give/whereis`, bytes(inputs.where));
  }
  const inc = await ask(`${shard}/give/send`, bytes(where.output + inputs.inc));
  if (inc.result < 0) throw new Error(`inc was refused: ${inc.result}`);
}

/** Asks `shard` for the module of `id`, and how long it took. */
async function give(shard, id) {
  const began = performance.now();
  const answer = await attempt(`${shard}/module`, bytes(id));
  return { ...answer, ms: Math.round(performance.now() - began) };
}

const result = await about();
const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);

// Uploads.
const uploaded = await attempt("/modules", counter);
expect(uploaded.status === 200 && uploaded.identity === identity, "the counter is kept under its identity");
const refused = await attempt("/modules", Uint8Array.from([0x52, 0x41, 0x56, 0x4d]));
expect(refused.status === 422, "bytes that are not a module are refused");
const large = await attempt("/modules", new Uint8Array((1 << 20) + 1));
expect(large.status === 413, "more than a module may be is not read");
result.upload = { identity, status: uploaded.status, not_a_module: refused.status, too_large: large.status };

// A shard that runs is given the counter.
const running = named("modules");
const later = named("modules-before");
const planted = createHash("sha256").update(randomBytes(32)).digest("hex");
const scratch = mkdtempSync(join(tmpdir(), "ravm-modules-"));
const plant = join(scratch, "planted");
writeFileSync(plant, counter);
// Run from this Worker's folder, where wrangler reads its configuration. The
// bucket is the one of the Worker that RUNTIME_URL names: local for a dev
// server, remote otherwise.
const local = ["localhost", "127.0.0.1"].includes(new URL(process.env.RUNTIME_URL).hostname);
const wrangler = (args) => execFileSync("npx", ["wrangler", "r2", ...args, local ? "--local" : "--remote"], { stdio: "inherit" });
try {
  const opened = await ask(`${running}/call/open`, bytes(inputs.open));
  expect(opened.result >= 0, "a shard opens with the standard library alone");
  const before = await attempt(`${running}/give/spawn`, bytes(inputs.counter));
  expect(before.result === -4, "without the module, a spawn of the counter is undef");
  const first = await give(running, identity);
  const again = await give(running, identity);
  expect(first.status === 200 && first.result === 32 && !first.cached, "the module is loaded from R2");
  expect(again.status === 200 && again.cached, "a module the shard has is not read again");
  await counting(running);
  const counted = await count(running);
  expect(counted === ONE, "the counter counts one");
  // The object ends; the next life loads the module before its opening.
  await ask(`${running}/end`);
  const after = await count(running);
  expect(after === counted, "the counter goes on after the object was ended");
  const kept = await give(running, identity);
  expect(kept.cached === true, "the next life has the module");
  // A module given by `ravm_load` itself to the shard that runs is kept
  // as well.
  const hog = bytes(inputs.load[1]);
  const late = await ask(`${running}/call/load`, hog);
  expect(late.result === 32, "a module is loaded by call/load after the opening");
  await ask(`${running}/end`);
  const late_kept = await give(running, createHash("sha256").update(hog).digest("hex"));
  expect(late_kept.cached === true, "and the next life has it");

  // Refusals.
  const absent = await give(running, createHash("sha256").update(randomBytes(32)).digest("hex"));
  expect(absent.status === 404 && absent.error === "absent", "an identity R2 has nothing under is refused");
  // The bytes of the counter kept under another identity, in R2 itself: the
  // door keeps only what the runtime takes.
  wrangler(["object", "put", `ravm-modules/modules/${planted}`, "--file", plant]);
  const mismatch = await give(running, planted);
  expect(mismatch.status === 422 && mismatch.error === "hash_mismatch", "bytes that are not the module of their identity are refused");
  const still = await count(running);
  expect(still === counted, "and the shard goes on");

  result.running = {
    spawn_without_module: before.result,
    first: { result: first.result, cached: first.cached, ms: first.ms },
    again: { cached: again.cached, ms: again.ms },
    count: counted,
    went_on: after === counted,
    after_end: { cached: kept.cached, ms: kept.ms },
    call_load_after_end: { cached: late_kept.cached },
    absent: { status: absent.status, error: absent.error },
    mismatch: { status: mismatch.status, error: mismatch.error },
  };

  // A shard that a host is to open is given it before the opening.
  const loaded = await give(later, identity);
  expect(loaded.status === 200 && loaded.result === 32, "a module is given before the opening");
  const opening = await ask(`${later}/call/open`, bytes(inputs.open));
  expect(opening.result >= 0, "and the shard opens with it");
  await counting(later);
  const counted_later = await count(later);
  expect(counted_later === ONE, "and runs the counter");
  result.before_open = { result: loaded.result, ms: loaded.ms, count: counted_later };
} finally {
  // Each step runs even when an earlier one failed, and a failure is reported.
  for (const clean of [
    async () => wrangler(["object", "delete", `ravm-modules/modules/${planted}`]),
    async () => rmSync(scratch, { recursive: true, force: true }),
    async () => ask(`${running}/clear`),
    async () => ask(`${later}/clear`),
  ]) {
    try {
      await clean();
    } catch (error) {
      wrong.push(`cleanup: ${error.message}`);
    }
  }
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) process.exit(1);
