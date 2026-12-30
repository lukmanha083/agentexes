// Releases (specification §11, docs/ravm/platform.md §34):
//
// - Modules that are a release are registered under the next number,
//   the same modules again are the release they were, and modules that
//   are none (two of one name, one that was not kept) are refused.
// - A shard that was opened with the standard library alone is given a
//   release, and a durable keeper started in it answers with the `lib`
//   of that release. Given the next release, a keeper that is started
//   then answers with the other `lib`, a child is of the release of its
//   parent, and a new root actor of the release that was given last.
// - The object is ended: in the next life every keeper is on its own
//   release still, and the shard has both.
// - A shard that a host is to open is given its releases before the
//   opening.
// - A release no actor is of is taken away from a shard, and its
//   module that no other release names with it: also from what the
//   object activates the shard with. An actor that then calls a closure
//   of that module waits for it in its turn, the object fetches it from
//   the bucket, and the actor goes on (contract 05 §10), in the next
//   life of the object too.
//
// Each run registers two releases, which stay in the registry: nothing
// takes a release away from there.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run releases -- [--save[=AS]]
import { createHash, randomBytes } from "node:crypto";

import { about, ask, bytes, keep, saving, shard as named, transcript } from "./door.mjs";

const as = saving(process.argv.slice(2), "releases");
const inputs = transcript("releases");
const files = inputs.modules.map(bytes);
const [versions, one, two] = files.map((file) => createHash("sha256").update(file).digest("hex"));
const [ONE, TWO] = inputs.answers;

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

/** What the actor of a request ends with. */
async function ended(shard, input) {
  for (let tries = 1; ; tries += 1) {
    try {
      const answer = await ask(`${shard}/request`, bytes(input));
      if (answer.result !== 0) throw new Error(`the request was refused: ${answer.result}`);
      return answer.reason;
    } catch (error) {
      // An object that is still ending fails a call.
      if (tries === 10) throw error;
      await sleep(200);
    }
  }
}

/** What each of the four keepers answers with, and a new root actor. */
async function answers(shard, names = Object.keys(inputs.ask)) {
  const said = {};
  for (const name of names) said[name] = await ended(shard, inputs.ask[name]);
  said.root = await ended(shard, inputs.which);
  return said;
}

/** Starts the keeper `name` and its child, and waits until both have
 *  their names. */
async function family(shard, name) {
  const started = await ask(`${shard}/give/spawn`, bytes(inputs.family[name]));
  if (started.result < 0) throw new Error(`the keeper ${name} was refused: ${started.result}`);
  await ask(`${shard}/settle`);
}

const release = (shard, number) => attempt(`${shard}/release`, JSON.stringify({ release: number }));
const register = (modules) => attempt("/releases", JSON.stringify({ modules }));

const result = await about();
const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);

const running = named("releases");
const later = named("releases-before");
const retiring = named("releases-retired");
try {
  // The modules, and the releases of them.
  for (const file of files) {
    const kept = await attempt("/modules", file);
    expect(kept.status === 200, "a module of the test is kept");
  }
  const first = await register([versions, one]);
  expect(first.status === 200 && Number.isSafeInteger(first.release) && first.release >= 1, "modules that are a release are registered");
  const again = await register([one, versions]);
  expect(again.status === 200 && again.release === first.release && again.registered === false, "the same modules again are the release they were");
  const second = await register([versions, two]);
  expect(second.status === 200 && second.release === first.release + 1 && second.registered === true, "other modules are the next release");
  const two_of_a_name = await register([one, two]);
  expect(two_of_a_name.status === 422 && two_of_a_name.error === "bad_release", "two modules of one name are no release");
  const unknown = createHash("sha256").update(randomBytes(32)).digest("hex");
  const not_kept = await register([versions, unknown]);
  expect(not_kept.status === 404 && not_kept.error === "absent", "a module that was not kept is in no release");
  const twice = await register([versions, versions]);
  const none = await register([]);
  const not_hex = await register(["lib"]);
  expect([twice, none, not_hex].every((refused) => refused.status === 400), "what is no list of identities is refused");
  const listed = await ask("/releases");
  expect(listed.releases[0]?.release === second.release && listed.releases[0]?.modules === 2, "the releases are listed, the last first");
  expect(listed.release < first.release, "and the release of the deployment is what it was");
  result.registered = {
    again: again.registered,
    next: second.release - first.release,
    two_of_a_name: { status: two_of_a_name.status, error: two_of_a_name.error },
    not_kept: { status: not_kept.status, error: not_kept.error },
    not_a_list: [twice.status, none.status, not_hex.status],
  };

  // A shard that runs is given the first release, and then the second.
  const opened = await ask(`${running}/call/open`, bytes(inputs.open));
  expect(opened.result >= 0, "a shard opens with the standard library alone");
  const before = await attempt(`${running}/give/spawn`, bytes(inputs.which));
  expect(before.result === -4, "without a release, a spawn of its module is undef");
  const began = performance.now();
  const given = await release(running, first.release);
  const given_ms = Math.round(performance.now() - began);
  expect(given.status === 200 && given.result === 0, "the shard is given the first release");
  await family(running, "old");
  const alone = await answers(running, ["old", "old_child"]);
  expect(alone.old === ONE && alone.old_child === ONE && alone.root === ONE, "its actors call the lib of the first release");
  const next = await release(running, second.release);
  expect(next.status === 200 && next.result === 0, "the shard is given the second release");
  const same = await release(running, second.release);
  expect(same.status === 200 && same.result === 0, "a release the shard has is the same again");
  await family(running, "new");
  const side_by_side = await answers(running);
  const each = (said) => said.old === ONE && said.old_child === ONE && said.new === TWO && said.new_child === TWO && said.root === TWO;
  expect(each(side_by_side), "actors of two releases run side by side, each with the lib of its own");

  // The object ends; the next life is given both releases before its
  // opening, and reads which each actor is of from its row.
  await ask(`${running}/end`);
  const after = await answers(running);
  expect(each(after), "and each is on its own release after the object was ended");

  // Refusals.
  const no_such = await release(running, second.release + 1_000_000);
  expect(no_such.status === 404, "a release that was not registered is not given");
  const not_a_number = await attempt(`${running}/release`, JSON.stringify({ release: 0 }));
  expect(not_a_number.status === 400, "nor the release 0");
  const still = await answers(running);
  expect(each(still), "and the shard goes on");

  result.running = {
    spawn_without_release: before.result,
    given: { result: given.result, ms: given_ms },
    first_release: alone,
    side_by_side,
    after_end: after,
    no_such: no_such.status,
  };

  // A shard that a host is to open is given its releases before the
  // opening.
  const early = [await release(later, first.release), await release(later, second.release)];
  expect(early.every((answer) => answer.status === 200 && answer.result === 0), "releases are given before the opening");
  const opening = await ask(`${later}/call/open`, bytes(inputs.open));
  expect(opening.result >= 0, "and the shard opens with them");
  const root = await ended(later, inputs.which);
  expect(root === TWO, "and a root actor is of the last");
  await ask(`${later}/end`);
  const root_after = await ended(later, inputs.which);
  expect(root_after === TWO, "in its next life too");
  result.before_open = { root, root_after };

  // A lender of the first release sends two holders of the second a
  // closure of its `lib`, and ends: no actor is of the first release
  // then, and none stands in its `lib`.
  const spawned = async (shard, input, what) => {
    const started = await ask(`${shard}/give/spawn`, bytes(input));
    expect(started.result >= 0, `${what} is started`);
    await ask(`${shard}/settle`);
  };
  expect((await ask(`${retiring}/call/open`, bytes(inputs.open))).result >= 0, "a third shard opens");
  expect((await release(retiring, first.release)).result === 0, "and is given the first release");
  await spawned(retiring, inputs.lend, "a lender of the first release");
  expect((await release(retiring, second.release)).result === 0, "and the second");
  for (const input of inputs.hold) await spawned(retiring, input, "a holder of the second release");
  const early_retire = await ask(`${retiring}/retire`);
  expect(early_retire.done === true && early_retire.releases.length === 0 && early_retire.modules.length === 0, "a release an actor is of stays");
  for (const input of inputs.nudge) expect((await ended(retiring, input)) === inputs.sent, "the lender is told");
  await ask(`${retiring}/settle`);
  // With the row of the module, which a shard that comes to a release
  // by itself leaves for a release of the runtime before this one.
  const retired = await ask(`${retiring}/retire?rows=1`);
  expect(retired.done === true && retired.releases.length === 1 && retired.releases[0] === first.release, "the release no actor is of is taken away");
  expect(retired.modules.length === 1 && retired.modules[0] === one, "and its module that no release names is forgotten");
  // The next life is activated without them, and a holder that calls
  // the closure waits for the module, which the object fetches.
  await ask(`${retiring}/end`);
  const [, , holder, other] = Object.keys(inputs.ask);
  const began_wait = performance.now();
  const fetched = await ended(retiring, inputs.ask[holder]);
  const wait_ms = Math.round(performance.now() - began_wait);
  expect(fetched === ONE, "an actor that calls a closure of a forgotten module waits for it and goes on");
  const watched = await ask(`${retiring}/watch`);
  expect(watched.fetched.wanted === 1 && watched.fetched.held === 1 && watched.fetched.absent === 0, "the object fetched it once");
  expect(watched.release === second.release, "and the shard is of the second release");
  // No actor stands in it: it goes again, and is fetched again.
  const again_retired = await ask(`${retiring}/retire?rows=1`);
  expect(again_retired.done === true && again_retired.releases.length === 0 && again_retired.modules[0] === one, "the module is forgotten again");
  const again_fetched = await ended(retiring, inputs.ask[other]);
  expect(again_fetched === ONE, "and waited for again");
  const root_of_two = await ended(retiring, inputs.which);
  expect(root_of_two === TWO, "a new root actor is of the second release");
  result.retired = { early: early_retire, retired, fetched: watched.fetched, wait_ms, again: again_retired.modules.length };
} finally {
  for (const shard of [running, later, retiring]) {
    try {
      await ask(`${shard}/clear`);
    } catch (error) {
      wrong.push(`cleanup: ${error.brief ?? error.name}`);
    }
  }
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) process.exit(1);
