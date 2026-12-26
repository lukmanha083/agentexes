// Several clients at once, through the gateway (specification §10.7,
// docs/ravm/platform.md §21): each plays a scenario that is made from a
// seed, so that a run that fails is run again from it. A client has a
// durable tally of its own and uses two more that all of them share. It
// adds to one by a request, which is answered with the total; adds by a
// message, which is answered when it is taken in; and reads a total.
//
// What must hold is not a fixed output, since the clients are not in
// step, but this:
//
// - a tally ends at the sum of what was added to it, and more by at most
//   what was added by requests that failed, which may have come through;
// - no total is answered twice to requests that add to one tally;
// - what one client sees of a tally comes in its order: never less than
//   it saw before, more by at least what it added itself, and of its own
//   tally no more than that.
//
// With `--lose` the shard is lost while they run: its object is ended, a
// deploy of the Worker as it is is made in the middle (with
// RUNTIME_WORKER, the name of the Worker, and the credentials of a
// release), and the object is ended again, so that it comes back as the
// new version. The same must hold.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run clients -- [SEED] [--lose] [--save[=AS]]
//
// The deployment has the module `tally` and its shard open (`npm run
// bootstrap`). Tallies that an earlier run left are stopped first.
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { about, ask, homes, keep, saving } from "./door.mjs";

/** The configuration a release deployed the Worker with, which names its
 *  database of the registry (`scripts/release.mjs`): a deploy from here uses the same. */
const CONFIG = process.env.RUNTIME_CONFIG ? ["--config", process.env.RUNTIME_CONFIG] : [];

const given = process.argv.slice(2);
const lose = given.includes("--lose");
const as = saving(given, lose ? "clients-lose" : "clients");
const seed = Number(given.find((word) => /^[0-9]+$/.test(word)) ?? Date.now() % 1_000_000);

/** How many clients, how many steps each plays, and the tallies they
 *  share. A client's own tally is `c` and its number. */
const CLIENTS = 8;
const STEPS = 60;
const SHARED = ["s0", "s1"];
/** How long a request may take: one that takes longer has failed. */
const REQUEST_MS = 30_000;

const url = new URL(process.env.RUNTIME_URL);
/** The Worker that `--lose` deploys: the one that is asked, or the run
 *  is not begun. */
const worker = lose ? process.env.RUNTIME_WORKER : undefined;
if (worker && !process.env.RUNTIME_CONFIG) {
  // The configuration of the repository names no database by its id: a
  // deploy with it could bind the Worker to the registry of another.
  console.error("RUNTIME_CONFIG is not set, the configuration the Worker was released with: nothing is run");
  process.exit(2);
}
if (worker && !url.hostname.startsWith(`${worker}.`)) {
  console.error("RUNTIME_WORKER is not the Worker at RUNTIME_URL: nothing is run");
  process.exit(2);
}
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** Numbers from a seed, the same for the same seed (mulberry32). */
function numbers(from) {
  let state = from >>> 0;
  return (below) => {
    state = (state + 0x6d2b79f5) >>> 0;
    let mixed = Math.imul(state ^ (state >>> 15), state | 1);
    mixed ^= mixed + Math.imul(mixed ^ (mixed >>> 7), mixed | 61);
    return Math.floor((((mixed ^ (mixed >>> 14)) >>> 0) / 4294967296) * below);
  };
}

/** What a client does, step by step: half of it with its own tally. */
function scenario(client) {
  const next = numbers(seed * 1000 + client);
  return Array.from({ length: STEPS }, () => ({
    to: next(2) === 0 ? `c${client}` : SHARED[next(SHARED.length)],
    does: ["add", "add", "send", "read"][next(4)],
    k: 1 + next(9),
    // A pause before it, so that the clients fall in and out of step.
    pause_ms: next(4) === 0 ? next(60) : 0,
  }));
}

/** One request to the gateway: its status and its answer, or `failed`
 *  if the Worker gave none. */
async function call(path, json) {
  try {
    const response = await fetch(new URL(path, url), {
      method: "POST",
      headers: { Authorization: `Bearer ${process.env.RUNTIME_TOKEN}`, "Content-Type": "application/json" },
      body: JSON.stringify(json),
      signal: AbortSignal.timeout(REQUEST_MS),
    });
    return { status: response.status, answer: await response.json() };
  } catch {
    return { failed: true };
  }
}

/** What a request to a tally came to: `{ total }`; `{ sent }` for a
 *  message that was taken in; `{ refused }` if the shard did not take it
 *  (it has stopped, or is not open yet); `{ failed }` if it may or may
 *  not have come through: no answer, an error of the platform, or a
 *  tally that did not answer in time; and `{ said }` for anything else,
 *  which is wrong. */
async function tally(to, does, k) {
  const atom = { atom: to };
  const got =
    does === "send"
      ? await call(`/gateway/${to}/send`, { message: { tuple: [{ atom: "add" }, k] } })
      : await call(`/gateway/${to}/request`, { module: "tally", function: does, args: does === "add" ? [atom, k] : [atom] });
  const error = got.answer?.error;
  // A refusal the gateway has no name for is an answer of the shard.
  if (got.status === 500 && typeof error === "string" && error.startsWith("refused with ")) return { said: error };
  if (got.failed || got.status === 500) return { failed: true };
  if (got.status === 503 && (error === "stopped" || error === "not_open")) return { refused: true };
  if (got.status !== 200 || got.answer === null || typeof got.answer !== "object") return { said: `${got.status} ${error ?? JSON.stringify(got.answer)}` };
  if (does === "send") return got.answer.sent === true ? { sent: true } : { said: JSON.stringify(got.answer) };
  const { how, reason } = got.answer;
  if (how === 2 && reason?.atom === "timeout") return { failed: true };
  const total = reason?.tuple?.[1];
  if (how === 2 && reason?.tuple?.[0]?.atom === "total" && Number.isSafeInteger(total)) return { total };
  return { said: `${how} ${JSON.stringify(reason)}` };
}

/** A tally of this run under `name`, at 0: one that a run left is
 *  stopped first, and its name waited for to be free. */
async function begin(name) {
  let stopped;
  for (let tries = 0; tries < 40 && stopped?.status !== 404; tries += 1) {
    if (tries > 0) await sleep(100);
    stopped = await call(`/gateway/${name}/send`, { message: { atom: "stop" } });
  }
  // A tally that a run left is stopped at once: an answer that stays
  // another is of a shard that is not open, or of a wrong token.
  if (stopped.status !== 404) {
    throw new Error(`${name} was not free: the gateway answers a stop with ${stopped.status ?? "nothing"} (is the shard open with its modules, by npm run bootstrap?)`);
  }
  // A start that failed may have come through: the one after it then
  // ends at the name, which is taken, and the tally is there all the same.
  let started;
  for (let tries = 0; tries < 3 && started?.status !== 200; tries += 1) {
    started = await call(`/gateway/${name}/start`, { module: "tally", function: "start", args: [{ atom: name }], durable: true });
  }
  if (started.status !== 200) throw new Error(`${name} was not started: ${started.status ?? "no answer"}`);
  for (let tries = 0; tries < 40; tries += 1) {
    if ((await tally(name, "read")).total === 0) return;
    await sleep(100);
  }
  throw new Error(`${name} did not begin at 0`);
}

const wrong = [];
/** For each tally: what was added and came through for certain, what
 *  may have, and the totals that requests which add were answered with. */
const tallies = new Map([...Array.from({ length: CLIENTS }, (_, client) => `c${client}`), ...SHARED].map((name) => [name, { added: 0, maybe: 0, totals: [] }]));
/** The requests that were made, those of the scenarios and with
 *  `--lose` the reads beside them, and what they came to; of the steps
 *  of the scenarios alone, how many came through and how many did not. */
const counts = { requests: 0, answered: 0, sent: 0, failed: 0, refused: 0, steps_through: 0, steps_not: 0 };
let done = 0;
/** Until the losses are over, a client keeps its last quarter back. */
let lost = !lose;

async function play(client) {
  /** For each tally, what this client saw last, what it has added for
   *  certain since then, and what it has added since the run began, for
   *  certain and perhaps. */
  const mine = new Map();
  const own = `c${client}`;
  const one = async (step, where, beside = false) => {
    const seen = mine.get(step.to) ?? mine.set(step.to, { last: 0, since: 0, added: 0, maybe: 0 }).get(step.to);
    const of = tallies.get(step.to);
    const adds = step.does === "read" ? 0 : step.k;
    const came = await tally(step.to, step.does, step.k);
    counts.requests += 1;
    if (!beside) counts[came.sent || came.total !== undefined ? "steps_through" : "steps_not"] += 1;
    if (came.said !== undefined) wrong.push(`${where}: answered ${came.said}`);
    else if (came.refused) counts.refused += 1;
    else if (came.failed) {
      counts.failed += 1;
      seen.maybe += adds;
      of.maybe += adds;
    } else {
      seen.added += adds;
      seen.since += adds;
      of.added += adds;
      if (came.sent) {
        counts.sent += 1;
        return;
      }
      counts.answered += 1;
      const { total } = came;
      if (step.does === "add") {
        if (of.totals.includes(total)) wrong.push(`${where}: the total ${total} was answered twice`);
        of.totals.push(total);
      }
      // In this client's order: never less than before, and with what
      // it added itself in it; of its own tally, no more than that.
      if (total < seen.last + seen.since) wrong.push(`${where}: ${total} after ${seen.last}, and ${seen.since} added since`);
      if (total < seen.added) wrong.push(`${where}: ${total}, and this client added ${seen.added}`);
      if (step.to === own && total > seen.added + seen.maybe) {
        wrong.push(`${where}: ${total} of its own tally, to which it added ${seen.added} and perhaps ${seen.maybe} more`);
      }
      seen.last = total;
      seen.since = 0;
    }
  };
  for (const [at, step] of scenario(client).entries()) {
    // Its last quarter is kept until the losses are over. It reads its
    // own tally meanwhile, so that the shard is asked while it is lost:
    // that is no step of the scenario, and is held like one.
    while (!lost && at >= (STEPS * 3) / 4) {
      await one({ to: own, does: "read" }, `client ${client} while it waits (read ${own})`, true);
      await sleep(100);
    }
    if (step.pause_ms > 0) await sleep(step.pause_ms);
    await one(step, `client ${client} step ${at} (${step.does} ${step.to})`);
    done += 1;
  }
}

/** The losses, while the clients play: the object ended after a quarter
 *  of the steps, the deploy if there is a Worker to deploy, and the
 *  object ended again, which brings the new version. */
async function losses() {
  const noted = { ended: 0, deployed: false, new_version: false };
  const all = CLIENTS * STEPS;
  /** A call of the door for the losses, tried three times. */
  const door = async (path) => {
    for (let tries = 0; tries < 3; tries += 1) {
      const answer = await ask(path, undefined, REQUEST_MS).catch(() => null);
      if (answer !== null) return answer;
    }
    return {};
  };
  // The shards the tallies are on, by the slot table: all of them are
  // lost, and the first says which version it is.
  const home = await homes();
  const shards = [...new Set([...tallies.keys()].map(home))].sort();
  const end = async () => (await Promise.all(shards.map((shard) => door(`${shard}/end`)))).every((answer) => "ended" in answer);
  /** The versions of the objects, in their order as one text; null
   *  when one does not say. */
  const versions = async () => {
    const said = await Promise.all(shards.map(async (shard) => (await door(`${shard}/watch`)).version ?? null));
    return said.includes(null) ? null : said;
  };
  while (done < all / 4) await sleep(20);
  if (await end()) noted.ended += 1;
  // The version of the next life: what the deploy must change.
  const before = await versions();
  if (worker) {
    const root = join(dirname(fileURLToPath(import.meta.url)), "..");
    const code = await new Promise((closed) => {
      spawn("npx", ["wrangler", "deploy", "--name", worker, ...CONFIG, "--containers-rollout=none"], { cwd: root, stdio: ["ignore", "ignore", "inherit"], timeout: 180_000 })
        .on("error", () => closed(1))
        .on("close", closed);
    });
    noted.deployed = code === 0;
    if (!noted.deployed) wrong.push("the deploy failed");
  }
  if (await end()) noted.ended += 1;
  if (noted.deployed) {
    // The object that was ended is built again as the new version. A
    // deploy is not everywhere at once (platform.md §9.2): an object
    // that came back as the old one is ended again.
    for (let tries = 0; before !== null && tries < 40 && !noted.new_version; tries += 1) {
      const now = await versions();
      // Every object is the new one.
      noted.new_version = now !== null && now.every((version, at) => version !== before[at]);
      if (noted.new_version) break;
      await sleep(250);
      if (now !== null) await end();
    }
    if (before === null) wrong.push("the object did not say its version before the deploy");
    else if (!noted.new_version) wrong.push("the object is not the new version after the deploy");
  }
  if (noted.ended !== 2) wrong.push(`the object was ended ${noted.ended} times of 2`);
  return noted;
}

const result = { ...(await about()), seed, clients: CLIENTS, steps_each: STEPS, lose };
try {
  // Every one is waited for, so that none is started after a failure
  // has had the tallies stopped.
  const begun = await Promise.allSettled([...tallies.keys()].map(begin));
  const not = begun.find(({ status }) => status === "rejected");
  if (not) throw not.reason;
  const began = Date.now();
  const brief = (error) => error.brief ?? error.message;
  // A client that fails is a failure of the run, and the others go on.
  const playing = Promise.all(
    Array.from({ length: CLIENTS }, (_, client) => play(client).catch((error) => wrong.push(`client ${client} failed: ${brief(error)}`))),
  );
  if (lose) {
    // The clients are let go on whatever becomes of the losses.
    result.losses = await losses()
      .catch((error) => (wrong.push(`the losses failed: ${brief(error)}`), null))
      .finally(() => (lost = true));
  }
  await playing;
  result.seconds = Math.round((Date.now() - began) / 100) / 10;
  Object.assign(result, counts);

  // Each tally at the end: the sum of what came through, and more by at
  // most what may have. A message is taken in before it is counted, and
  // the read is behind it in the mailbox.
  result.tallies = {};
  for (const [name, of] of tallies) {
    let total, said;
    for (let tries = 0; total === undefined && said === undefined && tries < 40; tries += 1) {
      if (tries > 0) await sleep(250);
      ({ total, said } = await tally(name, "read"));
    }
    result.tallies[name] = { added: of.added, perhaps_more: of.maybe, total: total ?? null };
    if (said !== undefined) wrong.push(`${name} at the end: answered ${said}`);
    else if (total === undefined) wrong.push(`${name} did not say its total`);
    else if (total < of.added || total > of.added + of.maybe) {
      wrong.push(`${name} is at ${total}, and ${of.added} was added to it${of.maybe > 0 ? `, perhaps ${of.maybe} more` : ""}`);
    }
  }
  // A loss may take with it the requests that are under way, and no
  // more: two of each client's steps, and six of its reads meanwhile.
  const beside_not = counts.failed + counts.refused - counts.steps_not;
  // Without a loss the platform may still fail a request or two.
  if (counts.steps_not > (lose ? CLIENTS * 2 : 4)) wrong.push(`${counts.steps_not} steps did not come through`);
  if (beside_not > CLIENTS * 6) wrong.push(`${beside_not} reads beside the steps did not come through`);
} catch (error) {
  wrong.push(`the run failed: ${error.brief ?? error.message}`);
} finally {
  // The tallies are stopped: they are durable, and would stay.
  await Promise.all([...tallies.keys()].map((name) => call(`/gateway/${name}/send`, { message: { atom: "stop" } })));
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
console.log(wrong.length === 0 ? `seed ${seed}: holds` : `seed ${seed}: ${wrong.length} wrong; run it again with the seed`);
await keep(as, result);
if (wrong.length > 0) process.exit(1);
