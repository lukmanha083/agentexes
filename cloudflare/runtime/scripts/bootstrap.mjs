// What a deployment is given before it takes requests (specification
// §10.3, §10.7, docs/ravm/platform.md §18, §24): the modules of
// `deployment.json` are kept in R2 under their identities, the deployment
// is written to the registry in D1, and what the registry then has is
// what the shards are given: each opened with its parameters, and each
// the release of the deployment (specification §11). So a shard that the
// registry had before is opened as the registry has it, whatever the file
// says of it now. The gateway opens no shard: this does, once for a
// deployment, and again without harm. A shard that is open already is
// not opened again: it keeps the number and the parameters it was first
// opened with. The modules of the file are a release: when they are
// other than those of the release before, every shard is given the new
// one here, its new root actors are of it, and the actors it has stay
// on theirs until they are asked to go (`{upgrade, Release}`). A shard
// that this run does not reach comes to the release with the first
// request the gateway sends it (docs/ravm/platform.md §35).
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run bootstrap -- [--move-slots] [--test-shards]
//
// `--test-shards` takes what the file marks `"test"` too: the small
// shard of the placement test (`scripts/place.mjs`), and the resources
// and entries of the test of the keys (`scripts/keys.mjs`).
//
// A slot table that gives a slot to another shard than the one that
// holds it is written only with `--move-slots`: the actors that hold the
// names of such a slot stay where they are, and are not found from
// outside after (specification §10.3, §10.6). Without it the table that
// holds is kept, and the run fails.
//
// `deployment.json` is what is written to the registry:
//   shards   the name of each object, its number, and its parameters by
//            their id (contract 07 §3.2). Each is told which object is
//            which shard, so that they find each other (contract 08
//            §11.1): again at every run, since a deployment may have
//            gained a shard
//   slots    the slot table: ranges of the 4,096 slots, each on a shard
//            by its number. Ranges other than those that hold are a new
//            version of the table
//   modules  RASM sources, from the root of the repository: the release
//            of the deployment. Modules other than those of the release
//            before are the next release
//   resources  what the programs of the deployment may reach (contract 09
//            §2.1): a name, a kind, rights, a scope, and what stands
//            behind the name, a binding of the Worker and headers from
//            its secrets by their names. Every shard is given them, for
//            its lives from the next on
//   entries  the ways to start a root actor and to make a request
//            (contract 09 §2.6): a module, a function, and the names of
//            the resources it is granted. The list of the file takes
//            the place of the one before, as that of the resources
//            does; a file without one keeps what the registry has
import { readFileSync } from "node:fs";

import { ask, bytes, spread, transcript } from "./door.mjs";

/** Whether a slot table that gives slots to other shards than the one
 *  that holds may be written. */
const moving = process.argv.slice(2).includes("--move-slots");

const BAD_STATE = -2;
/** A name to ask a shard for, to see whether it is open. */
const PROBE = new TextEncoder().encode("bootstrap");

const deployment = JSON.parse(readFileSync(new URL("../deployment.json", import.meta.url), "utf8"));
// A shard the file has for a test is a shard of the deployment only
// with `--test-shards`: one with few actors would be the first that
// root actors without a name are placed on (specification §10.6).
const taken = (list) => (list ?? []).filter(({ test }) => !test || process.argv.slice(2).includes("--test-shards")).map(({ test, ...rest }) => rest);
deployment.shards = taken(deployment.shards);
/** What every write of the registry has beside its slot table. */
// A file without resources or without entries keeps those the registry
// has; an empty list takes them away.
const listed = (what) => (deployment[what] === undefined ? {} : { [what]: taken(deployment[what]) });
const written = { shards: deployment.shards, ...listed("resources"), ...listed("entries") };
const modules = transcript("assemble", ...deployment.modules).modules.map(bytes);

/** A `uleb` of `n` (contract 02 §2). */
function uleb(n) {
  const out = [];
  let rest = BigInt(n);
  do {
    let group = Number(rest & 0x7fn);
    rest >>= 7n;
    if (rest > 0n) group |= 0x80;
    out.push(group);
  } while (rest > 0n);
  return out;
}

/** The input of `ravm_open` (contract 07 §3.1): the shard's number, the
 *  time, and its parameters in ascending order of their ids. */
function opening(number, config) {
  const head = new DataView(new ArrayBuffer(12));
  head.setUint32(0, number, true);
  head.setBigUint64(4, BigInt(Date.now()), true);
  const pairs = Object.entries(config)
    .map(([id, value]) => [Number(id), value])
    .sort((a, b) => a[0] - b[0]);
  for (const [id, value] of pairs) {
    if (!Number.isInteger(id) || id < 0 || id > 255 || !Number.isSafeInteger(value) || value < 0) {
      throw new Error(`deployment.json: parameter ${id} is an id of one byte with a whole number`);
    }
  }
  return Uint8Array.from([...new Uint8Array(head.buffer), ...uleb(pairs.length), ...pairs.flatMap(([id, value]) => [id, ...uleb(value)])]);
}

const wrong = [];
const identities = [];
for (const module of modules) {
  const kept = await ask("/modules", module);
  identities.push(kept.identity);
}
// The registry is written, and read: what it has is the deployment. The
// shards and the modules first, without the slot table: the table that
// holds is kept until the shards of the new one are open, so that the
// gateway sends no name to a shard that is not (specification §10.3).
let registry;
try {
  ({ registry } = await ask("/registry", JSON.stringify({ ...written, modules: identities })));
} catch (error) {
  console.error(`the registry was not written: ${error.brief ?? error.message}`);
  process.exit(1);
}
// Said at the end.
const keeping = registry.kept_config.map((name) => `shard ${name} keeps the parameters the registry has of it, which are not those of deployment.json`);
// A namespace that has no table, with shards that are all open: a
// deployment from before the registry, whose gateway had its table in the
// Worker, every slot on the object "0". That table is written at once,
// since the gateway answers no name without one, and not the table of
// the file: one that gives slots to other shards is then held against
// it at the end, as against any table that holds (`--move-slots`). A new
// deployment whose first bootstrap opened its shards and failed after
// looks the same, and is treated the same. A write that fails here is
// not the last word: the one at the end is.
const FIRST = deployment.shards.find(({ name }) => name === "0");
const early = FIRST && !moving ? [{ first: 0, last: 4095, shard: FIRST.number }] : deployment.slots;
const answering = async (name) => {
  try {
    return (await ask(`/shard/${name}/give/whereis`, Uint8Array.from([PROBE.length, ...PROBE]))).result !== BAD_STATE;
  } catch {
    return false;
  }
};
if (registry.table_version === 0 && (await Promise.all(registry.shards.map(({ name }) => answering(name)))).every((open) => open)) {
  try {
    ({ registry } = await ask("/registry", JSON.stringify({ ...written, slots: early, modules: identities })));
  } catch (error) {
    console.error(`the slot table was not written early: ${error.brief ?? error.message}`);
  }
}
const result = {
  modules: registry.modules,
  registry: { table_version: registry.table_version, release: registry.release, shards: registry.shards.length },
  shards: {},
};
for (const { name, number, config } of registry.shards) {
  // The resources of the deployment, before anything brings the shard
  // into memory: a life that begins after this has them (contract 09
  // §2.1), and one that runs keeps its own until it ends.
  try {
    const given = await ask(`/shard/${name}/resources`, "");
    if (given.result < 0) throw new Error(`refused with ${given.result}`);
    if (given.changed && given.running) (result.later ??= []).push(`shard ${name} has the new resources from its next life`);
  } catch (error) {
    // Not opened without them: a shard that is opened so has none for
    // its whole first life.
    wrong.push(`shard ${name} was not given the resources: ${error.brief ?? error.message}`);
    result.shards[name] = "failed";
    continue;
  }
  // A shard that was opened before is brought into memory first, so that
  // nothing below is taken for the opening of a new one. Asking where a
  // name is does that, and waits for one commit and not until the shard
  // is idle: an object with no open shard answers `bad_state`, and an open
  // one anything else. A shard that does not come back is said, and the
  // others are gone on with.
  let found;
  try {
    found = await ask(`/shard/${name}/give/whereis`, Uint8Array.from([PROBE.length, ...PROBE]));
  } catch (error) {
    wrong.push(`shard ${name} did not come back: ${error.message}`);
    result.shards[name] = "failed";
    continue;
  }
  const open = found.result !== BAD_STATE;
  if (!open) {
    const opened = await ask(`/shard/${name}/call/open`, opening(number, config ?? {}));
    if (opened.result < 0) {
      wrong.push(`shard ${name} did not open: ${opened.result}`);
      result.shards[name] = "failed";
      continue;
    }
  }
  // The release of the deployment, to the shard that runs: its modules
  // from R2, those it does not hold, and the release declared. A shard
  // that has it is as it was.
  // A deployment without modules has no release to give.
  if (registry.modules.length === 0) {
    result.shards[name] = open ? "open already" : "opened";
    continue;
  }
  try {
    const given = await ask(`/shard/${name}/release`, JSON.stringify({ release: registry.release }));
    if (given.result < 0) throw new Error(`refused with ${given.result} ${given.error ?? ""} ${given.identity ?? ""}`);
    result.shards[name] = open ? "open already" : "opened";
  } catch (error) {
    wrong.push(`shard ${name} was not given the release ${registry.release}: ${error.brief ?? error.message}`);
    result.shards[name] = "failed";
  }
}

// Which object is which shard of the namespace: what a channel finds its
// stub by. Told to a shard that did not open too; it is no harm there.
const peers = JSON.stringify(Object.fromEntries(registry.shards.map(({ name, number }) => [number, name])));
for (const { name } of registry.shards) {
  try {
    await ask(`/shard/${name}/peers`, peers);
  } catch (error) {
    wrong.push(`shard ${name} was not told its peers: ${error.brief ?? error.message}`);
  }
}

// The slot table, now that its shards are open; not after a shard that
// failed, which a name would be sent to.
const moves = registry.table_version > 0 && spread(registry.slots) !== spread(deployment.slots);
if (moves && !moving) {
  wrong.push("the slot table of deployment.json gives slots to other shards than the table that holds: it was not written (--move-slots writes it, and leaves the actors of those slots unreachable by their names)");
} else if (wrong.length === 0) {
  try {
    const before = registry.table_version;
    // Held against the version that was looked at: a table that
    // another wrote meanwhile is not the one that was checked for moves.
    ({ registry } = await ask("/registry", JSON.stringify({ ...written, slots: deployment.slots, modules: identities, if_table_version: before })));
    result.registry.table_version = registry.table_version;
    // A table in the place of another is used by every place the gateway
    // answers from only when their copies of the old one are past their
    // time (`TABLE_AGE_MS` of `src/registry.ts`): waited for here, so
    // that what runs after the bootstrap finds one table everywhere.
    if (before > 0 && registry.table_version !== before) {
      console.error("a new slot table: waiting 31 s until the gateway uses it everywhere");
      await new Promise((done) => setTimeout(done, 31_000));
    }
  } catch (error) {
    wrong.push(`the slot table was not written: ${error.brief ?? error.message}`);
  }
} else {
  wrong.push("the slot table of deployment.json was not written: the table before holds");
}

// No failure: a shard keeps what it was opened with (contract 07 §3.1).
if (keeping.length > 0) result.kept = keeping;
result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
if (wrong.length > 0) process.exit(1);
