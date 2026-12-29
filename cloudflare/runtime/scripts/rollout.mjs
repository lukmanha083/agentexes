// A release of the deployment that is rolled out while its actors are
// used (specification §11, docs/ravm/platform.md §36), for
// `clients.mjs --upgrade`: the two modules `ledger`, one of each
// release, and the deployment written with the first and then with the
// second in the place of it, as a bootstrap of a deployment whose
// module changed writes it. At the end it is written as it was, which
// is a release again: releases go forward only.
import { createHash } from "node:crypto";

import { ask, bytes, transcript } from "./door.mjs";

const SOURCES = ["cloudflare/runtime/modules/ledger.rasm", "cloudflare/runtime/modules/ledger2.rasm"];

/** The deployment as the registry has it, and what writes its releases. */
export async function rollout() {
  const files = transcript("assemble", ...SOURCES).modules.map(bytes);
  const [first, second] = files.map((file) => createHash("sha256").update(file).digest("hex"));
  for (const file of files) await ask("/modules", file);
  const { registry } = await ask("/registry");
  if (registry === null || registry.slots.length === 0) throw new Error("the registry has no slot table: npm run bootstrap first");
  const deployed = { shards: registry.shards.map(({ name, number, config }) => ({ name, number, config })), modules: registry.modules };
  // Without the ledgers, which a run that was broken off may have left.
  const others = registry.modules.filter((identity) => identity !== first && identity !== second);
  const write = async (modules) => (await ask("/registry", JSON.stringify({ ...deployed, modules }))).registry.release;
  return {
    /** The release of the deployment before this. */
    was: registry.release,
    /** Writes the deployment with the ledger of the first release, or
     *  of the second: the number of that release. */
    first: () => write([...others, first]),
    second: () => write([...others, second]),
    /** Gives the shard at `door` a release, as the bootstrap does. */
    give: (door, release) => ask(`${door}/release`, JSON.stringify({ release })),
    /** The deployment as it was. */
    restore: () => write(deployed.modules),
  };
}
