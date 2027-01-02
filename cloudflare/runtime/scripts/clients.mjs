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
// release), and the object is ended again, which mostly brings it back
// as the new version; the run says whether it did. The same must hold.
//
// With `--upgrade` a release is rolled out meanwhile too (specification
// §11, docs/ravm/platform.md §36; the exit criterion of M8): the
// tallies are ledgers (`modules/ledger.rasm`), which say the number of
// their module with every total, and the deployment is written with
// the `ledger` of a second release (`ledger2.rasm`) once the objects
// were ended. One shard is given the release as the bootstrap gives
// it, the others come to it with a request of the gateway, and every
// ledger is asked to go there, `{upgrade, Release}`, until it says it
// is of the second module; the clients go on adding all the while.
// Beside what holds without it:
//
// - no client sees a ledger of the first module after it saw it of the
//   second;
// - every ledger is of the second module at the end, with all that was
//   added to it in either;
// - the release before is taken away from the shards then.
//
// With `--beset` the losses are another's: the rehearsal of an upgrade
// ends the objects and deploys the Worker while the clients run, and a
// request that does not come through is counted and is no fault.
//
// A chain of durable actors (`--crowd=N`, 1,000 without it) is started
// in the first release and asked to go to the second after the
// clients, for what an upgrade of many actors takes.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run clients -- [SEED] [--lose] [--upgrade] [--beset] [--crowd=N] [--save[=AS]]
//
// The deployment has the module `tally` and its shard open (`npm run
// bootstrap`). Tallies that an earlier run left are stopped first.
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { about, ask, homes, keep, saving } from "./door.mjs";
import { rollout } from "./rollout.mjs";

/** The configuration a release deployed the Worker with, which names its
 *  database of the registry (`scripts/release.mjs`): a deploy from here uses the same. */
const CONFIG = process.env.RUNTIME_CONFIG ? ["--config", process.env.RUNTIME_CONFIG] : [];

const given = process.argv.slice(2);
const upgrade = given.includes("--upgrade");
const lose = upgrade || given.includes("--lose");
/** The objects are ended and the Worker deployed by another meanwhile
 *  (`scripts/upgrade.mjs`): a request may fail at any time. */
const beset = given.includes("--beset");
const as = saving(given, upgrade ? "clients-upgrade" : lose ? "clients-lose" : "clients");
/** The module of the tallies: one that goes to another release, for
 *  `--upgrade`. */
const MODULE = upgrade ? "ledger" : "tally";
/** The members behind the head of the chain of `--upgrade`, and its name. */
const CROWD = Number(given.find((word) => /^--crowd=[0-9]+$/.test(word))?.slice("--crowd=".length) ?? 1_000);
const CHAIN = "crowd";
/** How long every ledger has to say that it is of the second module,
 *  from the write of the release: the gateway reads the registry every
 *  30 seconds, and a deploy is in the middle. */
const UPGRADE_MS = 240_000;
const seed = Number(given.find((word) => /^[0-9]+$/.test(word)) ?? Date.now() % 1_000_000);

/** How many clients, how many steps each plays, and the tallies they
 *  share. A client's own tally is `c` and its number. */
const CLIENTS = 8;
const STEPS = 60;
const SHARED = ["s0", "s1"];
/** How long a request may take: one that takes longer has failed. */
const REQUEST_MS = 30_000;
/** How long after a loss a request may still fail by it: the object is
 *  built again and its shard recovers in that time. */
const LOSS_MS = 10_000;
/** How long the objects are waited for to be the new version, from the
 *  end after the deploy. An end mostly brings it at once, and now and
 *  then not for more than a minute (platform.md §9.2, §21.2): a busy
 *  object may keep the old one for five. So the run says whether they
 *  were, and holds nothing of it: the replacement by a deploy is what
 *  `losses.mjs` waits for and holds. */
const NEW_VERSION_MS = 15_000;
/** How many requests the platform may fail by itself, at no loss: those
 *  that are under way when it takes an object, one of each client. */
const STRAY = CLIENTS;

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
 *  if the Worker gave none. Not made again when no connection was made
 *  (`reach` of `door.mjs`): a request that fails is held against the
 *  losses by when it was made. */
async function call(path, json, within = REQUEST_MS) {
  try {
    const response = await fetch(new URL(path, url), {
      method: "POST",
      headers: { Authorization: `Bearer ${process.env.RUNTIME_TOKEN}`, "Content-Type": "application/json" },
      body: JSON.stringify(json),
      signal: AbortSignal.timeout(within),
    });
    return { status: response.status, answer: await response.json() };
  } catch {
    return { failed: true };
  }
}

/** What a request to a tally came to: `{ total }`, with the `version`
 *  of a ledger, the number of its module; `{ sent }` for a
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
      : await call(`/gateway/${to}/request`, { module: MODULE, function: does, args: does === "add" ? [atom, k] : [atom] });
  const error = got.answer?.error;
  // A refusal the gateway has no name for is an answer of the shard.
  if (got.status === 500 && typeof error === "string" && error.startsWith("refused with ")) return { said: error };
  if (got.failed || got.status === 500) return { failed: true };
  if (got.status === 503 && (error === "stopped" || error === "not_open")) return { refused: true };
  if (got.status !== 200 || got.answer === null || typeof got.answer !== "object") return { said: `${got.status} ${error ?? JSON.stringify(got.answer)}` };
  if (does === "send") return got.answer.sent === true ? { sent: true } : { said: JSON.stringify(got.answer) };
  const { how, reason } = got.answer;
  if (how === 2 && reason?.atom === "timeout") return { failed: true };
  const [tag, total, version, ...more] = reason?.tuple ?? [];
  const versioned = upgrade ? version === 1 || version === 2 : version === undefined;
  if (how === 2 && tag?.atom === "total" && Number.isSafeInteger(total) && versioned && more.length === 0) return { total, version };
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
    started = await call(`/gateway/${name}/start`, { module: MODULE, function: "start", args: [{ atom: name }], durable: true });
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
/** With `--upgrade`: the totals that were answered by a ledger of the
 *  first module and of the second. */
const answeredBy = [0, 0];
/** With `--upgrade`: what writes the releases, the release with the
 *  ledger of the first module, and the one with the second. */
let roll = null;
let release = null;
let done = 0;
/** With `--lose`: each loss, from when to when it was brought about, and
 *  the requests that did not come through, from when they were made to
 *  when that was known. */
const marks = [];
const missed = [];
/** Until the losses are over, a client keeps its last quarter back. */
let lost = !lose;

async function play(client) {
  /** For each tally, what this client saw last, what it has added for
   *  certain since then, and what it has added since the run began, for
   *  certain and perhaps. */
  const mine = new Map();
  const own = `c${client}`;
  const one = async (step, where, beside = false) => {
    const seen = mine.get(step.to) ?? mine.set(step.to, { last: 0, since: 0, added: 0, maybe: 0, version: 1 }).get(step.to);
    const of = tallies.get(step.to);
    const adds = step.does === "read" ? 0 : step.k;
    const from = Date.now();
    const came = await tally(step.to, step.does, step.k);
    counts.requests += 1;
    if (came.refused || came.failed) missed.push({ from, to: Date.now() });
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
      // A ledger goes forward: of the first module no more, once this
      // client saw it of the second.
      if (upgrade) {
        if (came.version < seen.version) wrong.push(`${where}: of the module ${came.version} after it was of ${seen.version}`);
        seen.version = came.version;
        answeredBy[came.version - 1] += 1;
      }
    }
  };
  // What it does while it waits, with `--upgrade`: steps like those
  // of its scenario, so that the ledgers are added to while they go to
  // the release.
  const next = numbers(seed * 1000 + 500 + client);
  for (const [at, step] of scenario(client).entries()) {
    // Its last quarter is kept until the losses are over. It reads its
    // own tally meanwhile, so that the shard is asked while it is lost:
    // that is no step of the scenario, and is held like one.
    while (!lost && at >= (STEPS * 3) / 4) {
      if (upgrade) {
        const beside = { to: next(2) === 0 ? own : SHARED[next(SHARED.length)], does: ["add", "send", "read"][next(3)], k: 1 + next(9) };
        await one(beside, `client ${client} while it waits (${beside.does} ${beside.to})`, true);
        await sleep(250);
        continue;
      }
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
 *  object ended again, which mostly brings the new version. */
async function losses() {
  const noted = { ended: 0, ended_again: 0, deployed: false, new_version: false, new_version_ms: null };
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
  const end = async (what = "end") => {
    const mark = { what, from: Date.now() };
    marks.push(mark);
    // An end that is not known to have ended every object is a loss of
    // the moment it was asked for, and of no longer.
    let ended = false;
    try {
      ended = (await Promise.all(shards.map((shard) => door(`${shard}/end`)))).every((answer) => "ended" in answer);
    } finally {
      mark.to = ended ? Date.now() : mark.from;
    }
    return ended;
  };
  /** The versions of the objects, in their order as one text; null
   *  when one does not say. */
  const versions = async () => {
    const said = await Promise.all(shards.map(async (shard) => (await door(`${shard}/watch`)).version ?? null));
    return said.includes(null) ? null : said;
  };
  while (done < all / 4) await sleep(20);
  if (await end()) noted.ended += 1;
  // The next release of the deployment, with the objects just ended:
  // one shard is given it, as by a bootstrap that was broken off after
  // the first, and every ledger is asked to go there from now on.
  const upgrading = upgrade ? upgraded(shards).catch((error) => (wrong.push(`the upgrade failed: ${error.brief ?? error.message}`), null)) : null;
  // The version of the next life: what the deploy must change.
  const before = await versions();
  if (worker) {
    const root = join(dirname(fileURLToPath(import.meta.url)), "..");
    const mark = { what: "deploy", from: Date.now(), to: Infinity };
    marks.push(mark);
    const code = await new Promise((closed) => {
      spawn("npx", ["wrangler", "deploy", "--name", worker, ...CONFIG, "--containers-rollout=none"], { cwd: root, stdio: ["ignore", "ignore", "inherit"], timeout: 180_000 })
        .on("error", () => closed(1))
        .on("close", closed);
    });
    mark.to = Date.now();
    noted.deployed = code === 0;
    if (!noted.deployed) wrong.push("the deploy failed");
  }
  if (await end()) noted.ended += 1;
  if (noted.deployed) {
    // The object that was ended is mostly built again as the new
    // version (platform.md §9.2): one that came back as the old one is
    // ended again, a second later, so that the clients are answered
    // between two ends, and after `NEW_VERSION_MS` left as it is.
    const from = Date.now();
    let now = null;
    while (before !== null) {
      now = await versions();
      // Every object is the new one.
      noted.new_version = now !== null && now.every((version, at) => version !== before[at]);
      if (noted.new_version) noted.new_version_ms = Date.now() - from;
      // No end is begun that would be after the time.
      if (noted.new_version || Date.now() - from + 1_000 > NEW_VERSION_MS) break;
      await sleep(1_000);
      if (now !== null && (await end("end again"))) noted.ended_again += 1;
    }
    if (before === null) wrong.push("the object did not say its version before the deploy");
    else if (now === null) wrong.push("the object did not say its version after the deploy");
  }
  if (noted.ended !== 2) wrong.push(`the object was ended ${noted.ended} times of 2`);
  if (upgrading !== null) noted.upgrade = await upgrading;
  // The clients are let go when every ledger has gone.
  return noted;
}

const median = (times) => [...times].sort((a, b) => a - b)[Math.floor(times.length / 2)];

/** A request about the chain: `[Ones, Twos]`, its members by the
 *  number of their module, or what was answered instead, as text. */
async function crowd(does, ...args) {
  // The request waits a minute for the last member (`poll/1`).
  const got = await call(`/gateway/${CHAIN}/request`, { module: MODULE, function: does, args: [{ atom: CHAIN }, ...args] }, 90_000);
  const [tag, ones, twos] = got.answer?.reason?.tuple ?? [];
  if (got.status === 200 && got.answer.how === 2 && tag?.atom === "crowd") return [ones, twos];
  return got.failed ? "no answer" : `${got.status} ${JSON.stringify(got.answer?.reason ?? got.answer?.error ?? null)}`;
}

/** The chain, started in the release the shards are of: how long until
 *  every member was there, and how long a count of them takes. */
async function chained() {
  // One that a run left is stopped first, and its name waited for.
  if (!(await unchained())) throw new Error("a chain that a run left was not stopped");
  const began = performance.now();
  let started;
  for (let tries = 0; tries < 3 && started?.status !== 200; tries += 1) {
    if (tries > 0) await sleep(500);
    started = await call(`/gateway/${CHAIN}/start`, { module: MODULE, function: "chain", args: [{ atom: CHAIN }, CROWD], durable: true });
  }
  if (started.status !== 200) throw new Error(`the chain was not started: ${started.status ?? "no answer"}`);
  const first = await crowd("poll");
  const started_ms = Math.round(performance.now() - began);
  if (String(first) !== `${CROWD + 1},0`) throw new Error(`the chain of ${CROWD + 1} is ${first}`);
  const again = performance.now();
  const second = await crowd("poll");
  if (String(second) !== `${CROWD + 1},0`) throw new Error(`the chain of ${CROWD + 1} is ${second} when it is counted again`);
  return { members: CROWD + 1, started_ms, poll_ms: Math.round(performance.now() - again) };
}

/** Stops the chain, head first, until nobody holds its name: whether
 *  that came. */
async function unchained() {
  for (let tries = 0; tries < 40; tries += 1) {
    if ((await call(`/gateway/${CHAIN}/send`, { message: { atom: "stop" } })).status === 404) return true;
    await sleep(100);
  }
  return false;
}

/** The release with the second ledger, rolled out: written, given to
 *  the first of the shards, and every ledger asked to go there until
 *  it says that it is of the second module. */
async function upgraded(shards) {
  const began = performance.now();
  const since = () => Math.round(performance.now() - began);
  const to = await roll.second();
  const noted = { to, releases: to - release, given_ms: null, ledgers_ms: {}, asked: 0 };
  // The release of a shard that is asked through the door, as the
  // bootstrap does; the others come to it with a request of the gateway.
  for (let tries = 0; tries < 5 && noted.given_ms === null; tries += 1) {
    const before = since();
    const given = await roll.give(shards[0], to).catch(() => null);
    if (given !== null && given.result >= 0) noted.given_ms = since() - before;
    else await sleep(500);
  }
  if (noted.given_ms === null) wrong.push("no shard was given the release");
  // Every ledger is asked, and asked again while its shard has not
  // come to the release, in which it stays as it is.
  const left = new Set(tallies.keys());
  while (left.size > 0 && since() < UPGRADE_MS) {
    await Promise.all(
      [...left].map(async (name) => {
        noted.asked += 1;
        await call(`/gateway/${name}/send`, { message: { tuple: [{ atom: "upgrade" }, to] } });
        if ((await tally(name, "read")).version !== 2) return;
        noted.ledgers_ms[name] = since();
        left.delete(name);
      }),
    );
    if (left.size > 0) await sleep(500);
  }
  if (left.size > 0) wrong.push(`${[...left].join(", ")} did not go to the release in ${UPGRADE_MS / 1000} s`);
  noted.all_ms = since();
  return noted;
}

/** After the clients and the losses: the chain asked to go to the
 *  release `to`, and what the shards take away then. */
async function crowded(to) {
  const noted = {};
  const home = await homes();
  const shards = new Set([...tallies.keys(), CHAIN].map(home));
  /** A call of the door that an object which is still ending may fail. */
  const door = async (path, body) => {
    for (let tries = 0; tries < 5; tries += 1) {
      const answer = await ask(path, body, REQUEST_MS).catch(() => null);
      if (answer !== null) return answer;
      await sleep(500);
    }
    return null;
  };
  // Every shard is of the release by now, or comes to it here; the
  // count behind the upgrade is answered when the last member has gone.
  for (const shard of shards) await door(`${shard}/follow`, JSON.stringify({ release: to }));
  const rows = async () => (await ask(`${home(CHAIN)}/watch`, undefined, REQUEST_MS).catch(() => null))?.written?.rows_written ?? null;
  const written = await rows();
  const rolling = performance.now();
  let went = await crowd("roll", to);
  // The time of an upgrade that was asked once and answered.
  const roll_ms = String(went) === `0,${CROWD + 1}` ? Math.round(performance.now() - rolling) : null;
  // A request that failed may have come through: the count says, and
  // a chain of which none went is asked again.
  for (let tries = 0; tries < 10 && String(went) !== `0,${CROWD + 1}`; tries += 1) {
    await sleep(500);
    went = await crowd(String(went) === `${CROWD + 1},0` ? "roll" : "poll", ...(String(went) === `${CROWD + 1},0` ? [to] : []));
  }
  if (String(went) !== `0,${CROWD + 1}`) wrong.push(`the chain of ${CROWD + 1} went to the release as ${went}`);
  const after = await rows();
  const polling = performance.now();
  const counted = await crowd("poll");
  const poll_ms = String(counted) === `0,${CROWD + 1}` ? Math.round(performance.now() - polling) : null;
  noted.chain = { roll_ms, poll_ms, rows_written: written === null || after === null || after < written ? null : after - written };

  // Nothing is of the release before: the shards take it away.
  noted.retired = [];
  for (const shard of shards) {
    const asking = performance.now();
    const retired = await door(`${shard}/retire`);
    const ms = Math.round(performance.now() - asking);
    // But a shard with more durable actors than it reads the rows of
    // for this (`RETIRE_ROWS` of `shard.ts`), which keeps its releases.
    if (shard === home(CHAIN) && CROWD + 1 + [...tallies.keys()].filter((name) => home(name) === shard).length > 10_000) {
      if (retired?.done !== false) wrong.push(`a shard of more than 10,000 durable actors took releases away: ${JSON.stringify(retired)}`);
    } else if (retired === null || retired.done !== true || !retired.releases.includes(release)) {
      wrong.push(`a shard did not take the release before away: ${JSON.stringify(retired)}`);
    }
    noted.retired.push({ ms, done: retired?.done ?? null, releases: retired?.releases.length ?? null, modules: retired?.modules.length ?? null });
  }
  return noted;
}

const result = { ...(await about()), seed, clients: CLIENTS, steps_each: STEPS, lose };
try {
  if (upgrade) {
    // The ledger of the first release is the deployment's, and every
    // shard that holds a name is of it before a ledger is started.
    roll = await rollout();
    release = await roll.first();
    const home = await homes();
    for (const shard of new Set([...tallies.keys(), CHAIN].map(home))) await roll.give(shard, release);
    result.chain = await chained();
  }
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
  // The chain after the clients, so that what it takes is its own.
  if (upgrade && result.losses?.upgrade) Object.assign(result.losses.upgrade, await crowded(result.losses.upgrade.to).catch((error) => (wrong.push(`the chain failed: ${error.brief ?? error.message}`), {})));
  result.seconds = Math.round((Date.now() - began) / 100) / 10;
  Object.assign(result, counts);
  if (upgrade) result.answered_by = { first: answeredBy[0], second: answeredBy[1] };

  // Each tally at the end: the sum of what came through, and more by at
  // most what may have. A message is taken in before it is counted, and
  // the read is behind it in the mailbox.
  result.tallies = {};
  for (const [name, of] of tallies) {
    let total, said, version;
    for (let tries = 0; total === undefined && said === undefined && tries < 40; tries += 1) {
      if (tries > 0) await sleep(250);
      ({ total, said, version } = await tally(name, "read"));
    }
    result.tallies[name] = { added: of.added, perhaps_more: of.maybe, total: total ?? null };
    if (upgrade && total !== undefined && version !== 2) wrong.push(`${name} is not of the second module at the end`);
    if (said !== undefined) wrong.push(`${name} at the end: answered ${said}`);
    else if (total === undefined) wrong.push(`${name} did not say its total`);
    else if (total < of.added || total > of.added + of.maybe) {
      wrong.push(`${name} is at ${total}, and ${of.added} was added to it${of.maybe > 0 ? `, perhaps ${of.maybe} more` : ""}`);
    }
  }
  // A request that did not come through is of the last end that began
  // before it was known and was over at most `LOSS_MS` before it was
  // made: an end takes the requests that are under way, and those of the
  // time its object needs to be there again, however many the clients
  // make in it. A deploy by itself fails none (platform.md §9.2), and
  // without a loss the platform may still fail a request or two.
  const within = (miss) => (mark) => mark.from <= miss.to && miss.from <= mark.to + LOSS_MS;
  const by = (miss) => marks.findLast((mark) => mark.what !== "deploy" && within(miss)(mark));
  if (result.losses) {
    result.losses.at = marks.map((mark) => {
      // Of the deploy: those of no end that were under way in it.
      const mine = missed.filter((miss) => (mark.what === "deploy" ? by(miss) === undefined && mark.from <= miss.to && miss.from <= mark.to : by(miss) === mark));
      return {
        what: mark.what,
        at_ms: mark.from - began,
        took_ms: mark.to - mark.from,
        not_through: mine.length,
        // From the loss to the last request that failed by it.
        away_ms: mine.length > 0 ? Math.max(...mine.map((miss) => miss.to)) - mark.from : 0,
      };
    });
  }
  const stray = missed.filter((miss) => by(miss) === undefined).length;
  result.stray = stray;
  if (stray > STRAY && !beset) wrong.push(`${stray} requests did not come through at no loss`);
  // Of the steps of the scenarios an end takes those under way, one of
  // each client: a shard that stays away after it takes more. The ends
  // for the new version are made when the steps wait for the losses.
  if (lose && counts.steps_not > CLIENTS * 2) wrong.push(`${counts.steps_not} steps did not come through`);
} catch (error) {
  wrong.push(`the run failed: ${error.brief ?? error.message}`);
} finally {
  // The tallies are stopped: they are durable, and would stay.
  await Promise.all([...tallies.keys()].map((name) => call(`/gateway/${name}/send`, { message: { atom: "stop" } })));
  if (upgrade) {
    // The chain ends member by member, and the deployment is written
    // as it was.
    if (!(await unchained())) wrong.push("the chain was not stopped");
    if (roll !== null) await roll.restore().catch((error) => wrong.push(`the deployment was not written back: ${error.brief ?? error.name}`));
  }
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
console.log(wrong.length === 0 ? `seed ${seed}: holds` : `seed ${seed}: ${wrong.length} wrong; run it again with the seed`);
await keep(as, result);
if (wrong.length > 0) process.exit(1);
