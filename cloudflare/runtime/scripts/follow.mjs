// A namespace that follows a release (specification §11,
// docs/ravm/platform.md §35):
//
// - A shard that is open comes to a release of the registry when it is
//   asked to (`POST /shard/NAME/follow`): it reads the modules of the
//   release from the registry and from R2 itself. One that is ended
//   between the modules and the release, or right after the release, is
//   on the release it had or on the new one in its next life, and comes
//   to the new one when it is asked again. A release that is none
//   leaves it where it is, and one that is not open follows nothing.
// - The deployment is written with two modules more, which is its next
//   release: every shard that holds names comes to it with the first
//   request the gateway sends it, without being told, also one whose
//   object was ended and one that was ended in the middle of coming to
//   it, and a new root actor is of it.
// - A shard comes to the release of the shard that sends it a batch,
//   before it looks at the batch, if that is a release of the
//   deployment.
//
// The deployment is written as it was at the end, which is a release
// again: releases go forward only.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run follow -- [--save[=AS]]
import { createHash } from "node:crypto";

import { about, ask, bytes, keep, saving, shard as named, slotOf, transcript } from "./door.mjs";

const as = saving(process.argv.slice(2), "follow");
const inputs = transcript("releases");
const files = inputs.modules.map(bytes);
const [versions, one, two] = files.map((file) => createHash("sha256").update(file).digest("hex"));
const [ONE, TWO] = inputs.answers;
/** How long the gateway uses its copy of the registry (`TABLE_AGE_MS`). */
const TABLE_AGE_MS = 31_000;

/** A request to the door whose answer may be a refusal or a failure:
 *  its status, and what it answered. */
async function attempt(path, body) {
  try {
    return { status: 200, ...(await ask(path, body)) };
  } catch (error) {
    const [, status, text] = /: (\d{3}) (.*)$/s.exec(error.message) ?? [];
    if (status === undefined) throw error;
    let answer = {};
    try {
      answer = JSON.parse(text);
    } catch {
      // An object that was ended answers with no JSON.
    }
    return { status: Number(status), ...answer };
  }
}

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** `again` until it gives something, a few times: an object that is
 *  still ending fails a call. */
async function patient(again) {
  for (let tries = 1; ; tries += 1) {
    try {
      return await again();
    } catch (error) {
      if (tries === 10) throw error;
      await sleep(300);
    }
  }
}

/** What a new root actor of the shard says its `lib` is. */
const root = (shard) =>
  patient(async () => {
    const answer = await ask(`${shard}/request`, bytes(inputs.which));
    if (answer.result !== 0) throw new Error(`the request was refused: ${answer.result}`);
    return answer.reason;
  });
/** The release the shard is of, as its object says. */
const releaseOf = (shard) => patient(async () => (await ask(`${shard}/watch`)).release);
const follow = (shard, release, end) => attempt(`${shard}/follow`, JSON.stringify({ release, ...(end ? { end } : {}) }));

const result = await about();
const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);

const [a, b, closed, peer] = ["follow-a", "follow-b", "follow-closed", "follow-peer"].map(named);
let deployed = null;
try {
  for (const file of files) await ask("/modules", file);
  const first = await ask("/releases", JSON.stringify({ modules: [versions, one] }));
  const second = await ask("/releases", JSON.stringify({ modules: [versions, two] }));
  expect(second.release > first.release, "two releases are registered");

  // A shard of its own, asked to follow.
  for (const shard of [a, b, peer]) {
    const opened = await ask(`${shard}/call/open`, bytes(inputs.open));
    expect(opened.result >= 0, "a shard opens with the standard library alone");
  }
  const began = performance.now();
  const came = await follow(a, first.release);
  const came_ms = Math.round(performance.now() - began);
  expect(came.followed === true && came.release === first.release, `a shard comes to a release by itself: ${JSON.stringify(came)}`);
  expect((await root(a)) === ONE, "and a root actor is of it");
  const same = await follow(a, first.release);
  expect(same.followed === true && same.release === first.release, "a release it is of is followed already");

  // Ended between the modules and the release: the next life is of
  // the release before, and comes to the new one when asked again.
  const held = await follow(a, second.release, "held");
  expect(held.status !== 200, "the object is ended in the middle");
  // The request first: it brings the shard back into memory.
  const between = { root: await root(a), release: await releaseOf(a) };
  expect(between.release === first.release && between.root === ONE, `ended before the release, the shard is of the one before: ${JSON.stringify(between)}`);
  const then = await follow(a, second.release);
  expect(then.followed === true && then.release === second.release && (await root(a)) === TWO, "and comes to the new one when it is asked again");

  // Ended right after the release: the next life has it.
  await follow(b, first.release);
  const declared = await follow(b, second.release, "declared");
  expect(declared.status !== 200, "the object is ended after the release");
  const after = { root: await root(b), release: await releaseOf(b) };
  expect(after.release === second.release && after.root === TWO, `ended after the release, the shard is of it: ${JSON.stringify(after)}`);
  // A lesser release is none to come to.
  const back = await follow(b, first.release);
  expect(back.followed === true && back.release === second.release && (await root(b)) === TWO, "a shard goes to no release before its own");

  // What is no release, and what is no shard.
  const none = await follow(b, second.release + 1_000_000);
  expect(none.status === 200 && none.followed === false && none.release === second.release, "a release that is not registered leaves the shard where it is");
  expect((await root(b)) === TWO, "and the shard goes on");
  const shut = await follow(closed, second.release);
  expect(shut.status === 200 && shut.followed === false && shut.error === "not_open", "a shard that is not open follows nothing");
  const bad = await attempt(`${b}/follow`, JSON.stringify({ release: 0 }));
  expect(bad.status === 400, "the release 0 is none to follow");

  result.asked = { came_ms, between, after, none: none.error ?? null };

  // The deployment: its next release is its modules and two more.
  const { registry } = await ask("/registry");
  if (registry === null || registry.slots.length === 0) throw new Error("the registry has no slot table: npm run bootstrap first");
  // Written back as it was; the release between is its modules without
  // those of this test, which a run before may have left, and two more.
  deployed = { shards: registry.shards.map(({ name, number, config }) => ({ name, number, config })), modules: registry.modules };
  const others = registry.modules.filter((identity) => ![versions, one, two].includes(identity));
  const objects = new Map(registry.shards.map(({ number, name }) => [number, name]));
  // A name of each shard that holds slots.
  const names = new Map();
  const holders = new Set(registry.slots.map(({ shard }) => shard));
  for (let n = 0; names.size < holders.size && n < 10_000; n += 1) {
    const name = `follow-${n}`;
    const slot = slotOf(name);
    const { shard } = registry.slots.find((range) => range.first <= slot && slot <= range.last);
    if (!names.has(shard)) names.set(shard, name);
  }
  expect(names.size === holders.size, `a name was found for ${names.size} of the ${holders.size} shards that hold slots`);
  /** What a root actor that the gateway starts in the shard of each
   *  name says its `lib` is, and the release of each of those shards. */
  const through = async () => {
    const said = {};
    for (const [shard, name] of names) {
      const answer = await patient(() => ask(`/gateway/${name}/request`, JSON.stringify({ module: "versions", function: "which", args: [] })));
      said[shard] = { lib: JSON.stringify(answer.reason), release: await releaseOf(`/shard/${objects.get(shard)}`) };
    }
    return said;
  };
  // Its next release. One shard loses its memory first, and another is
  // ended in the middle of coming to the release; the rest are not told.
  const written = await ask("/registry", JSON.stringify({ ...deployed, modules: [...others, versions, one] }));
  const release = written.registry.release;
  expect(release > registry.release, "other modules are the next release of the deployment");
  const [lost, broken] = names.keys();
  await attempt(`/shard/${objects.get(lost)}/end`);
  if (broken !== undefined) await follow(`/shard/${objects.get(broken)}`, release, "held");
  // Until every place the gateway answers from has read the registry.
  await sleep(TABLE_AGE_MS);
  const said = await through();
  for (const [shard, { release: of, lib }] of Object.entries(said)) {
    expect(of === release, `the shard ${shard} came to the release ${release} of the deployment with a request: ${of}`);
    expect(lib === "1", `and a root actor of the shard ${shard} is of it: ${lib}`);
  }
  // A batch of a shard of that release: the receiver comes to it
  // before it looks at the batch, which is none here (two versions,
  // the sender, and nothing).
  await ask(`${peer}/peers`, JSON.stringify({ 1: "follow-self", 7: "follow-other" }));
  const batch = await attempt(`${peer}/deliver?release=${release}`, Uint8Array.from([1, 1, 7]));
  const told = await releaseOf(peer);
  expect(told === release && (await root(peer)) === ONE, `a shard comes to the release of a shard that sends to it: ${told} ${JSON.stringify(batch)}`);
  // Not to a release that is not the deployment's, which a caller of
  // the door may have given the sender alone; nor to that of a sender
  // that is no shard of the namespace.
  const later = await ask("/releases", JSON.stringify({ modules: [versions, two] }));
  expect(later.release > release, "a release is registered after the deployment's");
  const trial = await attempt(`${peer}/deliver?release=${later.release}`, Uint8Array.from([1, 1, 7]));
  expect((await releaseOf(peer)) === release, `a shard comes to no release beyond the deployment's for a sender: ${JSON.stringify(trial)}`);
  await sleep(5_500);
  const stranger = await attempt(`${peer}/deliver?release=${later.release}`, Uint8Array.from([1, 1, 9]));
  expect((await releaseOf(peer)) === release, `nor to that of a sender that is no shard of the namespace: ${JSON.stringify(stranger)}`);
  result.deployment = { shards: names.size, release: release - registry.release, said: Object.values(said).map(({ lib }) => lib) };
} finally {
  // The deployment as it was, which is its next release.
  if (deployed !== null) {
    try {
      await ask("/registry", JSON.stringify(deployed));
    } catch (error) {
      wrong.push(`the deployment was not written back: ${error.brief ?? error.name}`);
    }
  }
  for (const shard of [a, b, closed, peer]) {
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
