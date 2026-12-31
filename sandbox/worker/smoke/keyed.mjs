// Smoke test of a command with a key (the header `Idempotency-Key`),
// against a running Worker with its bucket.
// Run: cd worker && wrangler dev --local --port 8799
//      node worker/smoke/keyed.mjs http://localhost:8799
// The Worker's token is read from worker/.dev.vars. The sandbox it makes is
// deleted at the end.
//
// The same request again is answered with what came of the first, and its
// command is not run a second time: the command counts its runs in a file.
// Run it after a change to `exec`, `execKept`, `persist` or `execRoute`.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { removed, removedAfter } from "./cleanup.mjs";

const base = process.argv[2];
if (!base) {
  console.error("usage: node worker/smoke/keyed.mjs <URL of the Worker>");
  process.exit(2);
}
const secret = readFileSync(new URL("../.dev.vars", import.meta.url), "utf8")
  .match(/^SANDBOX_TOKEN=(.*)$/m)[1]
  .trim();
const box = `keyed-${Date.now()}`;
console.log(`sandbox ${box} at ${base}`);

async function exec(cmd, key) {
  const response = await fetch(`${base}/${box}/exec`, {
    method: "POST",
    headers: { authorization: `Bearer ${secret}`, ...(key === undefined ? {} : { "Idempotency-Key": key }) },
    body: JSON.stringify({ cmd }),
  });
  return { ...(await response.json()), http: response.status };
}
const count = "echo x >> /work/runs; wc -l < /work/runs";

try {
  const first = await exec(count, "a");
  assert.deepEqual([first.http, first.status, first.stdout.trim(), first.again], [200, "exited", "1", undefined], JSON.stringify(first));
  // The same key: the first answer, and no second run.
  const again = await exec(count, "a");
  assert.deepEqual([again.http, again.stdout.trim(), again.again], [200, "1", true], JSON.stringify(again));
  assert.equal(again.instructions, first.instructions);
  // The key is the command's, whatever is sent with it the second time.
  const other = await exec("echo other", "a");
  assert.deepEqual([other.stdout.trim(), other.again], ["1", true]);
  // Another key, and no key, are commands of their own.
  const second = await exec(count, "b");
  assert.deepEqual([second.stdout.trim(), second.again], ["2", undefined]);
  const bare = await exec(count);
  assert.deepEqual([bare.stdout.trim(), bare.again], ["3", undefined]);
  // A command that changes no file is kept too.
  const quiet = await exec("echo quiet; exit 3", "c");
  const quieter = await exec("echo quiet; exit 3", "c");
  assert.deepEqual([quiet.code, quieter.code, quieter.stdout, quieter.again], [3, 3, "quiet\n", true]);
  // The first key is still answered after the others.
  const late = await exec(count, "a");
  assert.deepEqual([late.stdout.trim(), late.again], ["1", true]);
  // Output of a megabyte on each stream is kept whole, with the files the
  // command wrote.
  const loud = "head -c 1100000 /dev/zero | tr '\\0' x | tee /dev/stderr /work/loud | cat";
  const big = await exec(loud, "d");
  const bigger = await exec(loud, "d");
  assert.deepEqual([big.status, big.stdout.length > 1000000, big.stderr.length > 1000000], ["exited", true, true], `${big.status} ${big.stdout?.length} ${big.stderr?.length} ${JSON.stringify(big.error)}`);
  assert.deepEqual([bigger.again, bigger.stdout.length, bigger.stderr.length], [true, big.stdout.length, big.stderr.length]);
  const held = await exec("wc -c < /work/loud");
  assert.equal(held.stdout.trim(), "1100000");
  const bad = await exec("true", "a key");
  assert.equal(bad.http, 400);
  console.log("ok: a key is answered with what came of its first command, which ran once");
} catch (error) {
  await removedAfter(error, base, box, { authorization: `Bearer ${secret}` });
}
await removed(base, box, { authorization: `Bearer ${secret}` });
