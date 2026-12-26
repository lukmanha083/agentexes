// Has a shard lose its memory in each way that was found
// (docs/ravm/platform.md §6 to §9), while a client counts a durable
// counter up, one request after another, and holds what it saw against
// what the next life of the object has (contract 06 §7):
//
//   abort    the object is ended while a request is under way
//   move     the object computes, and is moved to another isolate (§6.4)
//   reset    the object takes memory until the platform resets it (§8.2)
//   idle     nothing is asked of the object for 170 s (§6.3)
//   deploy   the Worker is deployed anew while the object is busy (§9.2);
//            this needs RUNTIME_WORKER, the name of the Worker, and the
//            credentials of a release, and takes more than five minutes
//
// A request adds one to the counter and is answered with the count, when
// its turn is committed. So of every loss this must hold:
//
// - no count is seen twice, and each is more than the one before:
//   nothing that was answered is lost;
// - each is one more than the one before, and at most one more for each
//   request between them that failed: nothing came from nowhere;
// - the count afterwards is the last one seen, or more by the requests
//   that failed since;
// - the next request is answered with one more: the counter counts on.
//
// A request that failed, with no answer of the Worker, may have been
// committed or not: that is what a client cannot know, and is not held
// against the shard, up to a few for each loss. An answer that is no
// count is: a request the shard refused, or one that found no counter.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run losses -- [KIND…] [--save[=AS]]
//
// Without a kind, all but `deploy`, which is run only if it is named.
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { decode } from "../src/terms.ts";
import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

/** The configuration a release deployed the Worker with, which names its
 *  database of the registry (`scripts/release.mjs`): a deploy from here uses the same. */
const CONFIG = process.env.RUNTIME_CONFIG ? ["--config", process.env.RUNTIME_CONFIG] : [];

const KINDS = ["abort", "move", "reset", "idle", "deploy"];
const given = process.argv.slice(2);
const as = saving(given, "losses");
const words = given.filter((word) => !word.startsWith("--"));
const unknown = words.filter((word) => !KINDS.includes(word));
if (unknown.length > 0) {
  console.error(`no loss is named ${unknown.join(", ")}: ${KINDS.join(", ")}`);
  process.exit(2);
}
const kinds = words.length > 0 ? KINDS.filter((kind) => words.includes(kind)) : KINDS.filter((kind) => kind !== "deploy");

const inputs = transcript("pump");
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** How often a loss is begun again, in another object, when a request
 *  failed before anything was lost: that is no answer of the runtime. */
const AGAIN = 2;

/** How long a request of the client may take: one that takes longer
 *  has failed. */
const REQUEST_MS = 30_000;

/** How long the next life of a shard is waited for. */
const BACK_MS = 20_000;

/** A failure before the loss, of a request and not of the shard. */
class NotBegun extends Error {}

/** A shard with the durable counter, which has its name. */
async function begin(shard) {
  try {
    for (const module of inputs.load) await ask(`${shard}/call/load`, bytes(module));
    const opened = await ask(`${shard}/call/open`, bytes(inputs.open));
    if (opened.result < 0) throw new Error(`open was refused: ${opened.result}`);
    const spawned = await ask(`${shard}/give/spawn`, bytes(inputs.counter));
    if (spawned.result < 0) throw new Error(`the counter was refused: ${spawned.result}`);
  } catch (error) {
    throw new NotBegun(error.brief ?? error.message);
  }
}

/** What a request came to: `{ count }` if it was answered with one,
 *  `{ failed }` if there was no answer of the Worker, `{ refused }` if
 *  the shard did not take it, with the code (contract 07 §3.7), and
 *  `{ said }`, what it was answered instead, otherwise. */
async function counted(shard, input, within = REQUEST_MS) {
  let answer;
  try {
    answer = await ask(`${shard}/request`, bytes(input), within);
  } catch (error) {
    return { failed: error.brief ?? error.message };
  }
  if (answer.result !== 0) return { refused: answer.result };
  if (answer.how !== 2 || answer.reason === undefined) return { said: `ended in the way ${answer.how}` };
  let reason;
  try {
    reason = decode(bytes(answer.reason));
  } catch {
    return { said: "a reason that is no term" };
  }
  const count = reason?.tuple?.[1];
  if (reason?.tuple?.[0]?.atom === "count" && Number.isSafeInteger(count)) return { count };
  return { said: JSON.stringify(reason) };
}

/** What the object is: the mark of its memory and the version of its
 *  code, or null while it cannot be asked. */
const who = (shard) => ask(`${shard}/watch`).then(({ memory, version }) => ({ memory, version }), () => null);

/** The client of one shard: it counts up, and holds each answer against
 *  the one before as it comes. */
class Client {
  constructor(shard) {
    this.shard = shard;
    /** The requests that add one, those answered with a count, those
     *  that failed, and those the shard refused. */
    this.made = 0;
    this.answered = 0;
    this.failed = 0;
    this.refused = 0;
    /** The last count seen, and the requests that failed since. */
    this.last = 0;
    this.since = 0;
    this.wrong = [];
  }

  /** Holds a count that was seen against the last: `adds` is one for the
   *  answer of a request that adds one. */
  #see(count, adds) {
    const least = this.last + adds;
    if (count < least) this.wrong.push(`${count} was seen after ${this.last}`);
    if (count > least + this.since) {
      this.wrong.push(`${count} was seen after ${this.last}, with ${this.since} requests that failed between them`);
    }
    this.last = count;
    this.since = 0;
  }

  /** One request that adds one. Gives the count, or null. */
  async bump() {
    this.made += 1;
    const answer = await counted(this.shard, inputs.bump);
    if (answer.count !== undefined) {
      this.answered += 1;
      this.#see(answer.count, 1);
      return answer.count;
    }
    if (answer.failed !== undefined) {
      this.failed += 1;
      this.since += 1;
    } else if (answer.refused !== undefined) {
      // Not taken, so nothing was added: a shard that has just lost its
      // store says so (`stopped`) until its next life.
      this.refused += 1;
    } else this.wrong.push(`a request was answered with ${answer.said}`);
    return null;
  }

  /** The count as the shard has it now, asked until a request is
   *  answered, for [`BACK_MS`] at most. Gives it, or null. */
  async ask() {
    const until = Date.now() + BACK_MS;
    for (let tries = 0; Date.now() < until; tries += 1) {
      if (tries > 0) await sleep(250);
      const answer = await counted(this.shard, inputs.ask, Math.max(1, until - Date.now()));
      if (answer.count !== undefined) {
        this.#see(answer.count, 0);
        return answer.count;
      }
      if (answer.said !== undefined) {
        this.wrong.push(`the count was asked for, and the answer was ${answer.said}`);
        return null;
      }
      // Failed or refused: the next life is not there yet.
    }
    this.wrong.push("the shard did not come back");
    return null;
  }

  /** What a result keeps of it. */
  noted() {
    return { requests: this.made, answered: this.answered, failed: this.failed, refused: this.refused, last_seen: this.last };
  }
}

/** One loss: `lose` is given the client and loses the shard somehow
 *  while it counts, and gives what to note of it, with `not_lost` if it
 *  did not come about. The memory of the object must be another
 *  afterwards, unless `may_stay` (a loss the platform decides on). At
 *  most `failures` requests may fail or be refused, and unless `quiet` one at least
 *  must be answered while the shard is lost. */
async function loss(kind, lose, { may_stay = false, failures = 3, quiet = false } = {}) {
  for (let tries = 0; ; tries += 1) {
    const shard = named(`loss-${kind}`);
    const client = new Client(shard);
    try {
      await begin(shard);
      // Three counts first, each as it must be. A request that fails
      // here is a failure of the run, and it is begun again; a count
      // that is not the next is the shard's, and is not run away from.
      for (let count = 1; count <= 3; count += 1) {
        const seen = await client.bump();
        if (seen === count) continue;
        if (seen !== null) client.wrong.push(`the request ${count} of a new counter was answered with ${seen}`);
        if (client.wrong.length > 0) throw new Error(client.wrong[0]);
        throw new NotBegun("a request failed before the loss");
      }
      const before = await who(shard);
      if (before === null) throw new NotBegun("the object did not say what it is");

      const { not_lost, ...more } = await lose(client, before);
      const during = client.noted();
      const { wrong } = client;
      if (not_lost !== undefined) wrong.push(not_lost);
      if (!quiet && during.answered === 3) wrong.push("no request was answered while the shard was lost");
      if (during.failed + during.refused > failures) {
        wrong.push(`${during.failed} requests failed and ${during.refused} were refused, and at most ${failures} may`);
      }

      // The next life: its count, and that it counts on. A request that
      // fails here says nothing, and the count is asked for again.
      let stored = await client.ask();
      let counts_on = false;
      for (let again = 0; stored !== null && !counts_on && again <= AGAIN; again += 1) {
        if (again > 0) stored = await client.ask();
        counts_on = stored !== null && (await client.bump()) !== null;
      }
      if (stored !== null && !counts_on) wrong.push("no request after the loss was answered with a count");
      const after = await who(shard);
      const lost = after !== null && before.memory !== after.memory;
      if (after === null) wrong.push("the object did not say what it is afterwards");
      else if (!lost && !may_stay) wrong.push("the object kept its memory");
      return { ...during, count_after: stored, lost, new_version: after !== null && before.version !== after.version, ...more, wrong };
    } catch (error) {
      if (error instanceof NotBegun && tries < AGAIN) continue;
      return { ...client.noted(), wrong: [...new Set([...client.wrong, `the run failed: ${error.brief ?? error.message}`])] };
    } finally {
      await ask(`${shard}/clear`).catch(() => {});
    }
  }
}

/** Counts until `done()` says so, with `gap` ms between requests. */
async function counting(client, done, gap = 0) {
  while (!done()) {
    await client.bump();
    if (gap > 0) await sleep(gap);
  }
}

/** How often `abort` ends the object. */
const ENDS = 8;

const LOSSES = {
  // Ended eight times, each while requests are made one after another,
  // a little later into them each time. An end takes one request with
  // it at most.
  abort: () =>
    loss(
      "abort",
      async (client) => {
        let ends = 0;
        for (let round = 0; round < ENDS; round += 1) {
          let over = false;
          // The call fails at its caller with what the object ended
          // with, which the door answers as `ended`.
          const end = sleep(13 * round)
            .then(() => ask(`${client.shard}/end`))
            .then(({ ended }) => (ends += ended === undefined ? 0 : 1), () => {})
            .finally(() => (over = true));
          await counting(client, () => over);
          await end;
          for (let count = 0; count < 2; count += 1) await client.bump();
        }
        return { ended: ends, ...(ends === ENDS ? {} : { not_lost: `the object was ended ${ends} times of ${ENDS}` }) };
      },
      { failures: ENDS },
    ),

  // An actor that never ends its turn makes the object compute; the
  // platform moves an object that is new once it has computed for a
  // second or so. It is counted beside it for ten seconds at most.
  move: () =>
    loss(
      "move",
      async (client, before) => {
        const spun = await ask(`${client.shard}/give/spawn`, bytes(inputs.spinner));
        if (spun.result < 0) throw new Error(`the busy actor was refused: ${spun.result}`);
        const began = Date.now();
        let moved_ms = null;
        const over = () => moved_ms !== null || Date.now() - began > 10_000;
        // The requests are answered by the shard that computes, or fail
        // when it is gone: its memory is asked for beside them.
        const watch = (async () => {
          while (!over()) {
            const now = await who(client.shard);
            if (now !== null && now.memory !== before.memory) moved_ms = Date.now() - began;
            else await sleep(100);
          }
        })();
        await counting(client, over);
        await watch;
        return { moved_after_ms: moved_ms };
      },
      { may_stay: true },
    ),

  // The object takes 320 MiB, which the platform does not let it have.
  reset: () =>
    loss("reset", async (client) => {
      let over = false;
      let let_have = false;
      const bloat = ask(`${client.shard}/bloat?mib=320`)
        .then(() => (let_have = true), () => {})
        .finally(() => (over = true));
      await counting(client, () => over, 50);
      await bloat;
      return let_have ? { not_lost: "the object was let have 320 MiB" } : {};
    }),

  // Nothing is asked of the object for 170 s: it is dropped from memory
  // within 150 s, as far as was measured.
  idle: () =>
    loss(
      "idle",
      async () => {
        await sleep(170_000);
        return { left_alone_ms: 170_000 };
      },
      { may_stay: true, quiet: true },
    ),

  // The Worker is deployed again as it is, which is a new version, while
  // the object is asked every second: it is replaced some five minutes
  // later. Counted until its version is another, seven minutes at most
  // after the deploy, which may take three.
  deploy: () =>
    loss("deploy", async (client, before) => {
      const worker = process.env.RUNTIME_WORKER;
      if (!worker) throw new Error("RUNTIME_WORKER names no Worker to deploy");
      // The configuration of the repository names no database by its id:
      // a deploy with it could bind the Worker to the registry of another.
      if (!process.env.RUNTIME_CONFIG) throw new Error("RUNTIME_CONFIG is not set, the configuration the Worker was released with: nothing is deployed");
      // The Worker that is deployed is the one that is asked: its address
      // begins with its name.
      if (!new URL(process.env.RUNTIME_URL).hostname.startsWith(`${worker}.`)) {
        throw new Error("RUNTIME_WORKER is not the Worker at RUNTIME_URL: nothing is deployed");
      }
      const root = join(dirname(fileURLToPath(import.meta.url)), "..");
      // Asked every second from before the deploy on: an object that is
      // left alone over a deploy is replaced at its next call.
      let deployed = null;
      let began = null;
      // A deploy that cannot be started, or that was ended for taking
      // too long, has failed.
      const done = (code) => {
        deployed ??= code ?? 1;
        began ??= Date.now();
      };
      spawn("npx", ["wrangler", "deploy", "--name", worker, ...CONFIG, "--containers-rollout=none"], { cwd: root, stdio: ["ignore", "ignore", "inherit"], timeout: 180_000 })
        .on("error", () => done(1))
        .on("close", done);
      let replaced_ms = null;
      await counting(
        client,
        () => {
          if (deployed === null) return false;
          if (deployed !== 0 || replaced_ms !== null || Date.now() - began > 420_000) return true;
          who(client.shard).then((now) => {
            if (now !== null && now.version !== before.version) replaced_ms ??= Date.now() - began;
          });
          return false;
        },
        1000,
      );
      if (deployed !== 0) return { not_lost: "the deploy failed" };
      if (replaced_ms === null) return { not_lost: "the object was not replaced by the new version in seven minutes" };
      return { replaced_after_ms: replaced_ms };
    }),
};

const result = { ...(await about()), losses: {} };
// `idle` only waits: the others are run while it does, one after
// another, since a reset or a deploy is the loss of other objects too.
const idle = kinds.includes("idle") ? LOSSES.idle() : null;
for (const kind of kinds.filter((kind) => kind === "abort" || kind === "move")) {
  result.losses[kind] = await LOSSES[kind]();
}
if (idle !== null) result.losses.idle = await idle;
for (const kind of kinds.filter((kind) => kind === "reset" || kind === "deploy")) {
  result.losses[kind] = await LOSSES[kind]();
}

result.wrong = Object.entries(result.losses).flatMap(([kind, { wrong }]) => wrong.map((what) => `${kind}: ${what}`));
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (result.wrong.length > 0) process.exit(1);
