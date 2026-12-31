// What the scripts of this folder share: the door of the Worker, the
// example of `ravm-wasmtime` that says what to do, and a result kept.
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { setTimeout as pause } from "node:timers/promises";

const { RUNTIME_URL, RUNTIME_TOKEN } = process.env;
if (!RUNTIME_URL || !RUNTIME_TOKEN) {
  console.error("RUNTIME_URL and RUNTIME_TOKEN must be set: see docs/ravm/platform.md §12");
  process.exit(2);
}

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");

/** What `cargo run -p ravm-wasmtime --example transcript -- WORDS` prints. */
export function transcript(...words) {
  return JSON.parse(
    execFileSync(
      "cargo",
      ["run", "--quiet", "--locked", "--release", "-p", "ravm-wasmtime", "--example", "transcript", "--", ...words],
      { cwd: root, encoding: "utf8", maxBuffer: 256 << 20, stdio: ["ignore", "pipe", "inherit"] },
    ),
  );
}

/** What `fetch` fails with when no connection was made: nothing reached
 *  the Worker, so the request may be made again. One that was sent and
 *  lost its answer (a connection that was reset) may have been taken,
 *  and is not made twice. */
const UNSENT = new Set(["ECONNREFUSED", "ENOTFOUND", "EAI_AGAIN", "ENETUNREACH", "EHOSTUNREACH", "UND_ERR_CONNECT_TIMEOUT"]);

/** `fetch`, made again twice when no connection was made: a runner
 *  loses one now and then. A part of the suite failed with `fetch
 *  failed`, which does not say by what: an error says its code now. */
export async function reach(to, init) {
  for (let tries = 1; ; tries += 1) {
    try {
      return await fetch(to, init);
    } catch (error) {
      const code = error.cause?.code ?? error.cause?.cause?.code;
      if (tries < 3 && UNSENT.has(code)) {
        // Said, so that a time a script measures is not read without it.
        console.error(`no connection (${code}), try ${tries} of 3`);
        // No longer than the caller waits: its signal ends the pause too.
        await pause(500 * tries, undefined, { signal: init?.signal }).catch(() => {
          throw init.signal.reason;
        });
        continue;
      }
      // The code alone: what else the cause says may name the address.
      if (code !== undefined && error.name === "TypeError") error.message = `${error.message} (${code})`;
      throw error;
    }
  }
}

/** One request to the door: the answer, or an error that says what it
 *  answered instead. `body` is bytes, or text that is JSON; `within` is
 *  how long it may take, in milliseconds. */
export async function ask(path, body, within = 300_000) {
  const response = await reach(new URL(path, RUNTIME_URL), {
    // What a deployment is, and what its registry has, are read.
    method: path === "/" || ((path === "/registry" || path === "/releases") && body === undefined) ? "GET" : "POST",
    headers: { Authorization: `Bearer ${RUNTIME_TOKEN}` },
    body,
    // No request of a script waits longer than five minutes (a timeout of
    // a minute is the longest); a caller that must go on gives less.
    signal: AbortSignal.timeout(within),
  });
  const text = await response.text();
  if (!response.ok) {
    const error = new Error(`${path}: ${response.status} ${text}`);
    // Without the body, which may name the deployment: for a result that is kept.
    error.brief = `${path.replace(/^\/shard\/[^/]+/, "")}: ${response.status}`;
    throw error;
  }
  return JSON.parse(text);
}

/** The slot of a name, as the gateway takes it (specification §10.3):
 *  the first twelve bits of its SHA-256. */
export const slotOf = (name) => createHash("sha256").update(name).digest().readUInt16BE(0) >> 4;

/** A slot table slot by slot, as text: two tables that give every slot
 *  to the same shard are the same, however their ranges are cut. */
export const spread = (ranges) =>
  ranges
    .flatMap(({ first, last, shard }) => Array.from({ length: last - first + 1 }, (_, nth) => `${first + nth}:${shard}`))
    .sort()
    .join(" ");

/** The door of the shard that holds each name, by the slot table of the
 *  registry: a function from a name to `/shard/OBJECT`. */
export async function homes() {
  const { registry } = await ask("/registry");
  if (registry === null || registry.slots.length === 0) throw new Error("the registry has no slot table: npm run bootstrap first");
  const objects = new Map(registry.shards.map(({ number, name }) => [number, name]));
  return (name) => {
    const slot = slotOf(name);
    return `/shard/${objects.get(registry.slots.find((range) => range.first <= slot && slot <= range.last).shard)}`;
  };
}

export const bytes = (hex) => Uint8Array.from(hex.match(/../g) ?? [], (pair) => Number.parseInt(pair, 16));

/** A name for a shard of one run alone. */
export const shard = (of) => `/shard/${of}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;

/** `--save` or `--save=AS` among the words of the command: the name to
 *  keep a result under, or nothing. */
export function saving(words, otherwise) {
  const word = words.find((word) => word === "--save" || word.startsWith("--save="));
  if (word === undefined) return undefined;
  const as = word === "--save" ? otherwise : word.slice("--save=".length);
  if (!/^[a-z0-9_-]+$/.test(as)) {
    console.error("--save=AS: AS is lower-case letters, digits, - and _");
    process.exit(2);
  }
  return as;
}

/** Keeps `result` as results/AS.json, if there is a name. */
export async function keep(as, result) {
  if (as === undefined) return;
  await writeFile(new URL(`../results/${as}.json`, import.meta.url), `${JSON.stringify(result, null, 2)}\n`);
  console.error(`saved results/${as}.json`);
}

/** What every result begins with. */
export async function about() {
  const { compatibility_date, version } = await ask("/");
  return { ran_at: new Date().toISOString(), compatibility_date, version };
}

/** Replays a tape of the lives of one shard (`ravm-wasmtime`'s
 *  `tests/common/mod.rs`) in the object at `shard`, and gives where its
 *  answers differ from the tape's, and how many lives there were. The
 *  steps of one instance are one request, and the object is ended at a
 *  step `end`. The replay ends with the first life that differs. `input` gives the bytes of a step, in hexadecimal, if
 *  they are not on it. */
export async function replayed(shard, steps, input = (step) => step.input) {
  const differences = [];
  let lives = 0;
  for (let at = 0; at < steps.length; ) {
    let to = at;
    while (to < steps.length && steps[to].call !== "end") to += 1;
    const life = steps.slice(at, to);
    const answers = await ask(
      `${shard}/script`,
      JSON.stringify(life.map((step) => ({ call: step.call, input: input(step), now: step.now, writes: step.writes }))),
    );
    lives += 1;
    differences.push(...differing(life, answers, at));
    // A life that differed is the last: what comes after a difference says
    // nothing, and no request after it may fail and have it forgotten.
    if (differences.length > 0) break;
    if (to < steps.length) await ask(`${shard}/end`);
    at = to + 1;
  }
  return { differences, lives };
}

/** Where the answers to the steps `steps` of a tape, which begin at its
 *  step `at`, are not what the tape has. */
function differing(steps, answers, at) {
  const SAME = ["result", "output", "reads", "commits", "given", "count", "sha256"];
  const differences = [];
  for (const [nth, step] of steps.entries()) {
    if (step.call === "fuse") continue;
    const answer = answers[nth];
    if (answer === undefined || answer.error !== undefined) {
      differences.push(`step ${at + nth}: ${step.call} ${answer?.error ?? "was not reached"}`);
      break;
    }
    for (const field of SAME) {
      // A call that gave bytes is held by them, and its result is
      // their length.
      if (field === "result" && step.output !== undefined) {
        const length = step.output.length / 2;
        if (answer.result !== length) {
          differences.push(`step ${at + nth}: ${step.call} result ${answer.result}, and not ${length} bytes`);
        }
        continue;
      }
      if (step[field] !== undefined && step[field] !== answer[field]) {
        differences.push(`step ${at + nth}: ${step.call} ${field} ${answer[field]}, and not ${step[field]}`);
      }
    }
  }
  return differences;
}

/** Replays the tape of several shards (`transcript -- plan`), whose
 *  steps each name their shard, in an object for each, named for `of`
 *  and cleared afterwards: where the answers differ, how many lives
 *  there were, and how many requests. The steps of a shard up to those
 *  of another are one request, and the instance is kept between the
 *  requests of one life (`?life=` of `script`); the object is ended at a
 *  step `end`. A request that fails, or an object that lost the life of
 *  a tape, is no answer of the runtime: the tape is replayed again from
 *  its beginning in other objects, as [`held`] does. `input` gives the
 *  bytes of a step, in hexadecimal, if they are not on it. */
export async function heldAcross(of, steps, input = (step) => step.input) {
  for (let tries = 0; ; tries += 1) {
    const base = shard(of);
    const at = (number) => `${base}-${number}`;
    const numbers = [...new Set(steps.map((step) => step.shard))];
    try {
      const differences = [];
      /** The shards whose life has begun. */
      const living = new Set();
      let lives = 0;
      let requests = 0;
      for (let from = 0; from < steps.length && differences.length === 0; ) {
        const number = steps[from].shard;
        if (steps[from].call === "end") {
          await ask(`${at(number)}/end`);
          living.delete(number);
          from += 1;
          continue;
        }
        let to = from;
        while (to < steps.length && steps[to].shard === number && steps[to].call !== "end") to += 1;
        const life = living.has(number) ? "next" : "first";
        if (life === "first") lives += 1;
        living.add(number);
        const part = steps.slice(from, to);
        const answers = await ask(
          `${at(number)}/script?life=${life}`,
          JSON.stringify(part.map((step) => ({ call: step.call, input: input(step), now: step.now, writes: step.writes }))),
        );
        requests += 1;
        differences.push(...differing(part, answers, from));
        from = to;
      }
      return { differences, lives, requests };
    } catch (error) {
      if (tries === AGAIN) return { differences: [error.brief ?? `a request failed: ${error.name}`], lives: 0, requests: 0 };
    } finally {
      await Promise.all(numbers.map((number) => ask(`${at(number)}/clear`).catch(() => {})));
    }
  }
}

/** How often a tape is replayed again, in a new object, after a request
 *  of it failed. */
const AGAIN = 2;

/** Replays `steps` in an object of its own, named for `of`, which is
 *  cleared afterwards: where the answers differ, and the lives. A request
 *  that fails (the network, or an error of the platform) is no answer of
 *  the runtime: the tape is replayed again from its beginning in another
 *  object, and after [`AGAIN`] such failures the last is the difference,
 *  without what the platform said, which may name the deployment. */
export async function held(of, steps, input) {
  for (let tries = 0; ; tries += 1) {
    const at = shard(of);
    try {
      return await replayed(at, steps, input);
    } catch (error) {
      if (tries === AGAIN) return { differences: [error.brief ?? `a request failed: ${error.name}`], lives: 0 };
    } finally {
      await ask(`${at}/clear`).catch(() => {});
    }
  }
}
