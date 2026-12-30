// The registry in D1 (specification §10.3, docs/ravm/platform.md §24):
// what a deployment has of shards, of a slot table and of modules, as the
// bootstrap wrote it from `deployment.json`, and the gateway choosing a
// shard by it.
//
// - What the registry has is what `deployment.json` says.
// - A deployment that is none is refused and changes nothing: ranges
//   that leave a slot out, a range on a shard the namespace does not
//   have, a shard under the number of another, a module that was not
//   kept, a resource or an entry that is none (contract 09 §2).
// - The same deployment written again is no new version of anything,
//   and one without resources or entries keeps those there are.
// - With `--move`, a new slot table, with the slot of one name on another
//   shard: the gateway asks that shard for the name, in every place it
//   answers from, within the time its copy of the table is good for.
//   Then the table is put back. This needs two shards, and is not for a
//   deployment that others use: every name of that slot is asked of the
//   other shard meanwhile.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run registry -- [--move] [--save[=AS]]
//
// The deployment's shards are open with their modules (`npm run
// bootstrap`, which a release runs): this run opens nothing.
import { readFileSync } from "node:fs";

import { about, ask, keep, reach, saving, slotOf, spread } from "./door.mjs";

const as = saving(process.argv.slice(2), "registry");
const move = process.argv.slice(2).includes("--move");
const deployment = JSON.parse(readFileSync(new URL("../deployment.json", import.meta.url), "utf8"));
const url = new URL(process.env.RUNTIME_URL);

/** How long the gateway uses its copy of the slot table (`TABLE_AGE_MS`
 *  of `src/registry.ts`), and how long a new table is waited for. */
const TABLE_AGE_MS = 30_000;
const WAIT_MS = TABLE_AGE_MS + 15_000;
/** How many requests in a row must be answered by the new table: they
 *  are answered from more than one place, each with a copy of its own. */
const IN_A_ROW = 20;

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const wrong = [];
const expect = (holds, what) => holds || wrong.push(what);

/** A write to the registry: its status, and what it answered. */
async function write(wanted) {
  const response = await reach(new URL("/registry", url), {
    method: "POST",
    headers: { Authorization: `Bearer ${process.env.RUNTIME_TOKEN}` },
    body: JSON.stringify(wanted),
    signal: AbortSignal.timeout(60_000),
  });
  return { status: response.status, answer: await response.json() };
}

/** The object the gateway asks for `name`: a message to a name nobody
 *  holds is answered by the shard of its slot with `no_actor`. */
async function chosen(name) {
  const response = await reach(new URL(`/gateway/${name}/send`, url), {
    method: "POST",
    headers: { Authorization: `Bearer ${process.env.RUNTIME_TOKEN}` },
    body: JSON.stringify({ message: { atom: "ok" } }),
    signal: AbortSignal.timeout(60_000),
  });
  await response.arrayBuffer();
  return { status: response.status, shard: response.headers.get("Ravm-Shard") };
}

/** Asks the gateway until it has chosen `object` for `name` so many
 *  times in a row: how long that took, or null if it did not come. */
async function routed(name, object) {
  const began = Date.now();
  let row = 0;
  let since = began;
  while (Date.now() - began < WAIT_MS) {
    const { shard } = await chosen(name);
    if (shard === object) {
      if (row === 0) since = Date.now();
      row += 1;
      if (row === IN_A_ROW) return since - began;
    } else row = 0;
    await sleep(100);
  }
  return null;
}

const result = await about();
const { registry: first } = await ask("/registry");
if (first === null) {
  console.error("the registry has no namespace: npm run bootstrap first");
  process.exit(1);
}
const byNumber = new Map(first.shards.map((shard) => [shard.number, shard]));
// What is written back at the end, and held everything against.
const held = { shards: first.shards, slots: first.slots, modules: first.modules };
result.registry = { table_version: first.table_version, release: first.release, shards: first.shards.length, ranges: first.slots.length, modules: first.modules.length };

// What the registry has is the deployment of the file. A shard keeps the
// parameters it was first written with, so those are not held here.
// A shard of the file that is for a test is in a deployment that was
// written with it only (`npm run bootstrap -- --test-shards`).
for (const { name, number, test } of deployment.shards) {
  if (test && !byNumber.has(number)) continue;
  expect(byNumber.get(number)?.name === name, `the registry has the shard ${number} as ${name}`);
}
// Slot by slot: the registry has neighbours of one shard as one range.
expect(spread(first.slots) === spread(deployment.slots), `the registry has the slot table of the file: ${JSON.stringify(first.slots)}`);
expect(first.modules.length === deployment.modules.length, "the registry has a module for each of the file");
// The resources and the entries, those for a test where the deployment
// was written with them.
for (const [what, list] of [["resources", first.resources], ["entries", first.entries]]) {
  // As the registry keeps them: the rights in their order, a grant once.
  const kept = (value) => JSON.stringify(Array.isArray(value) ? [...new Set(value)].sort() : value);
  const wanted = (deployment[what] ?? []).filter(({ test }) => !test || list.some(({ name }) => (deployment[what] ?? []).some((of) => of.test && of.name === name)));
  expect(
    wanted.length === list.length && wanted.every(({ test, ...of }) => list.some((has) => Object.entries(of).every(([field, value]) => kept(has[field]) === kept(value)))),
    `the registry has the ${what} of the file: ${JSON.stringify(list.map(({ name }) => name))}`,
  );
}
expect(first.slot_count === 4096 && first.table_version >= 1 && first.release >= 1, "the namespace has its slots, a table and a release");
expect(first.deployments.length >= 1 && typeof first.deployments[0].worker_version === "string", "the registry says which Worker wrote it");

// Deployments that are none.
const some = first.shards[0];
const refusals = {
  "ranges that leave a slot out": [{ ...held, slots: [{ first: 0, last: 4094, shard: some.number }] }, 400],
  "ranges that have a slot twice": [{ ...held, slots: [{ first: 0, last: 2000, shard: some.number }, { first: 2000, last: 4095, shard: some.number }] }, 400],
  "a range on a shard that is none": [{ ...held, slots: [{ first: 0, last: 4095, shard: 4_000_000_000 }] }, 400],
  "a shard under the number of another": [{ ...held, shards: [{ name: "registry-test-other", number: some.number, config: {} }] }, 409],
  "a module that was not kept": [{ ...held, modules: ["00".repeat(32)] }, 422],
  "no shards": [{ ...held, shards: [] }, 400],
  "a shard that is null": [{ ...held, shards: [null] }, 400],
  "a range that is null": [{ ...held, slots: [null] }, 400],
  "a table held against a version that is not the one": [{ ...held, if_table_version: first.table_version + 7 }, 409],
  "a resource of no kind": [{ ...held, resources: [{ name: "a", kind: "disk" }] }, 400],
  "two resources of one name": [{ ...held, resources: [{ name: "a", kind: "clock" }, { name: "a", kind: "log" }] }, 400],
  "a prefix of URLs that could be continued": [{ ...held, resources: [{ name: "a", kind: "http", rights: ["read"], scope: "https://api.example/v1" }] }, 400],
  "a clock with a scope": [{ ...held, resources: [{ name: "a", kind: "clock", scope: "x" }] }, 400],
  "a header that is given its secret": [{ ...held, resources: [{ name: "a", kind: "http", scope: "https://api.example/", headers: { Authorization: { secret: "Bearer abc" } } }] }, 400],
  "an entry with more grants than a start takes": [{ ...held, entries: [{ name: "a", module: "m", function: "f", grants: Array.from({ length: 33 }, (_, n) => `r${n}`) }] }, 400],
  "an entry without a function": [{ ...held, entries: [{ name: "a", module: "m" }] }, 400],
  "what is no deployment": [[1, 2, 3], 400],
};
result.refused = {};
for (const [what, [wanted, status]] of Object.entries(refusals)) {
  const answered = await write(wanted);
  result.refused[what] = answered.status;
  expect(answered.status === status, `${what} is refused with ${status}: ${answered.status} ${JSON.stringify(answered.answer)}`);
}
const { registry: after } = await ask("/registry");
expect(
  after.table_version === first.table_version &&
    after.release === first.release &&
    after.shards.length === first.shards.length &&
    JSON.stringify([after.resources, after.entries]) === JSON.stringify([first.resources, first.entries]),
  "a deployment that is refused changes nothing",
);

// The same again is no new version, and neither is one without a table,
// which keeps the one that holds.
for (const [what, wanted] of [["the same deployment again", held], ["a deployment without a table", { shards: held.shards, modules: held.modules }]]) {
  const again = await write(wanted);
  expect(
    again.status === 200 &&
      again.answer.registry.table_version === first.table_version &&
      again.answer.registry.release === first.release &&
      JSON.stringify(again.answer.registry.slots) === JSON.stringify(first.slots) &&
      JSON.stringify([again.answer.registry.resources, again.answer.registry.entries]) === JSON.stringify([first.resources, first.entries]),
    `${what} is the same table and release: ${again.status}`,
  );
}

// A new slot table, and the gateway by it.
if (!move) {
  result.moved = "not asked for (--move)";
} else if (first.shards.length < 2) {
  result.moved = "the deployment has one shard: no slot is moved";
} else {
  const name = "registry-probe";
  const slot = slotOf(name);
  const from = byNumber.get(first.slots.find((range) => range.first <= slot && slot <= range.last).shard);
  const to = first.shards.find((shard) => shard.number !== from.number);
  // The table that holds, with that one slot on the other shard.
  const moved = first.slots.flatMap((range) => {
    if (slot < range.first || slot > range.last) return [range];
    return [
      ...(range.first < slot ? [{ first: range.first, last: slot - 1, shard: range.shard }] : []),
      { first: slot, last: slot, shard: to.number },
      ...(slot < range.last ? [{ first: slot + 1, last: range.last, shard: range.shard }] : []),
    ];
  });
  const before = await chosen(name);
  expect(before.status === 404 && before.shard === from.name, `a name nobody holds is asked of the shard of its slot: ${before.status} ${before.shard}`);
  // Whether the table may be this run's: not after a move that was
  // refused, which wrote nothing.
  let written = { status: 0, answer: {} };
  try {
    written = await write({ ...held, slots: moved, if_table_version: first.table_version });
    expect(written.status === 200 && written.answer.registry.table_version === first.table_version + 1, `a new table is a new version: ${written.status}`);
    const there = await routed(name, to.name);
    expect(there !== null, `the gateway asks ${to.name} for the name within ${WAIT_MS} ms of the new table`);
    // Another name's slot is where it was.
    const other = ["registry-probe-2", "registry-probe-3", "registry-probe-4"].find((candidate) => slotOf(candidate) !== slot);
    const stayed = await chosen(other);
    const home = byNumber.get(first.slots.find((range) => range.first <= slotOf(other) && slotOf(other) <= range.last).shard);
    expect(stayed.shard === home.name, `a name of another slot is asked where it was: ${stayed.shard}`);
    result.moved = { slot, from: from.name, to: to.name, used_after_ms: there };
  } finally {
    // Put back only over the table this run wrote: one that another
    // wrote meanwhile is left. Tried again when the request fails, since
    // nothing else puts the table back.
    let back = { status: 0, answer: {} };
    const refused = written.status >= 400 && written.status < 500;
    for (let tried = 1; !refused && tried <= 5 && back.status !== 200 && back.status !== 409; tried += 1) {
      back = await write({ ...held, if_table_version: first.table_version + 1 }).catch((error) => ({ status: 0, answer: { error: error.message } }));
      if (back.status !== 200 && back.status !== 409) await sleep(2000 * tried);
    }
    // What the table is now says whether it is back: a write whose
    // answer was lost may have come through, and is then refused when
    // it is made again.
    let now = back.status === 200 ? back.answer.registry?.slots : null;
    for (let tried = 1; now == null && tried <= 5; tried += 1) {
      now = await ask("/registry").then(({ registry }) => registry.slots, () => null);
      if (now == null) await sleep(1000 * tried);
    }
    const restored = JSON.stringify(now) === JSON.stringify(first.slots);
    if (!restored) {
      // Said in full, for whoever puts it back by hand.
      console.error(`the slot table is not the one before (${back.status}): that was ${JSON.stringify(first.slots)}, and this run moved the slot ${slot} to the shard ${to.number}`);
    }
    expect(restored, `the table is the one before: ${back.status}`);
    const home = await routed(name, from.name);
    expect(home !== null, "the gateway asks the first shard again after the table is put back");
    result.moved = { ...(typeof result.moved === "object" ? result.moved : {}), back_after_ms: home, table_version: back.answer.registry?.table_version ?? null };
  }
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
if (wrong.length > 0) process.exit(1);
