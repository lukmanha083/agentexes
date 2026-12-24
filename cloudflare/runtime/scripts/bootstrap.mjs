// What a deployment is given before it takes requests (specification
// §10.7, docs/ravm/platform.md §18): the modules of `deployment.json`, kept
// in R2 under their identities and given to each of its shards, and each
// shard opened with its parameters. The gateway opens no shard: this does,
// once for a deployment, and again without harm. A shard that is open
// already is given the modules it does not have, and is not opened again:
// it keeps the number and the parameters it was first opened with, and the
// module it has of a name when the source of that module has changed
// (releases of actor code are M9). To have the new, its storage is cleared.
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run bootstrap
//
// `deployment.json`:
//   shards   the name of each object (the gateway's slot table names "0"),
//            its number, and its parameters by their id (contract 07 §3.2).
//            Each is told which object is which shard, so that they find
//            each other (contract 08 §11.1): again at every run, since a
//            deployment may have gained a shard
//   modules  RASM sources, from the root of the repository
import { readFileSync } from "node:fs";

import { ask, bytes, transcript } from "./door.mjs";

const BAD_STATE = -2;
const BAD_MODULE = -9;
/** A name to ask a shard for, to see whether it is open. */
const PROBE = new TextEncoder().encode("bootstrap");
const LOADED = 32;

const deployment = JSON.parse(readFileSync(new URL("../deployment.json", import.meta.url), "utf8"));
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
const result = { modules: identities, shards: {} };
for (const { name, number, config } of deployment.shards) {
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
  const kept = [];
  for (const identity of identities) {
    const given = await ask(`/shard/${name}/module`, bytes(identity));
    // A shard that runs keeps the module it has of a name, whatever the
    // bytes of the new one (contract 07 §3.1): it is said, and is no failure.
    if (open && given.result === BAD_MODULE && given.error === undefined) kept.push(identity);
    else if (given.result !== LOADED) wrong.push(`shard ${name} was not given ${identity}: ${given.result} ${given.error ?? ""}`);
  }
  if (open) {
    result.shards[name] = kept.length === 0 ? "open already" : { "open already, with its own module in place of": kept };
    continue;
  }
  const opened = await ask(`/shard/${name}/call/open`, opening(number, config ?? {}));
  if (opened.result < 0) wrong.push(`shard ${name} did not open: ${opened.result}`);
  result.shards[name] = opened.result < 0 ? "failed" : "opened";
}

// Which object is which shard of the namespace: what a channel finds its
// stub by. Told to a shard that did not open too; it is no harm there.
const peers = JSON.stringify(Object.fromEntries(deployment.shards.map(({ name, number }) => [number, name])));
for (const { name } of deployment.shards) {
  try {
    await ask(`/shard/${name}/peers`, peers);
  } catch (error) {
    wrong.push(`shard ${name} was not told its peers: ${error.brief ?? error.message}`);
  }
}

result.wrong = wrong;
console.log(JSON.stringify(result, null, 2));
if (wrong.length > 0) process.exit(1);
