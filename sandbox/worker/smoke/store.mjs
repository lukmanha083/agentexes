// Smoke test of the store (contract 03; specification §5.14), against a
// running Worker with its bucket.
// Run: cd worker && wrangler dev --local --port 8799
//      node worker/smoke/store.mjs http://localhost:8799
// The Worker's token is read from worker/.dev.vars. The sandbox it makes is
// deleted at the end, with its store.

import assert from "node:assert/strict";
import { createHash, randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import { removed } from "./cleanup.mjs";

const base = process.argv[2];
if (!base) {
  console.error("usage: node worker/smoke/store.mjs <URL of the Worker>");
  process.exit(2);
}
const secret = readFileSync(new URL("../.dev.vars", import.meta.url), "utf8")
  .match(/^SANDBOX_TOKEN=(.*)$/m)[1]
  .trim();
const box = `store-${Date.now()}`;
console.log(`sandbox ${box} at ${base}`);

const headers = { authorization: `Bearer ${secret}` };
const at = (name, more = "") => `${base}/${box}/store${name === undefined ? "" : `?name=${name}`}${more}`;
const send = (method, url, body) => fetch(url, { method, headers, body });
async function json(method, url, body) {
  const response = await send(method, url, body);
  return { ...(await response.json()), http: response.status };
}
async function exec(cmd) {
  const r = await json("POST", `${base}/${box}/exec`, JSON.stringify({ cmd }));
  assert.deepEqual([r.http, r.status], [200, "exited"], `${cmd}: ${JSON.stringify(r)}`);
  return r;
}
const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
const millions = (r) => `${Math.round(r.instructions / 1e6)} million instructions`;
let passed = 0;
async function check(name, work) {
  await work();
  passed += 1;
  console.log(`ok   ${name}`);
}

// Lines of text, 20 MB: more than a sandbox holds of its own.
const LINE = "2026-12-17,sensor-07,21.5,ok\n";
const LINES = 700_000;
const big = Buffer.from(LINE.repeat(LINES));

await check("a guest puts a file in its store, lists it, and reads it back after removing its own copy", async () => {
  const r = await exec(
    "head -c 3000000 /dev/urandom > /work/data.bin; sha256sum < /work/data.bin | cut -d' ' -f1; store-put data.bin < /work/data.bin; rm /work/data.bin; " +
      "store | cut -f1,2; store size data.bin; store get data.bin > /work/back.bin; sha256sum < /work/back.bin | cut -d' ' -f1",
  );
  const [made, listed, size, back] = r.stdout.trim().split("\n");
  assert.deepEqual([listed, size, back], ["data.bin\t3000000", "3000000", made], JSON.stringify(r));
  assert.match(r.stderr, /store-put: data\.bin: 3000000 bytes/);
});

await check("an object larger than a sandbox is put from outside, and read from outside in a range", async () => {
  const put = await json("PUT", at("big.csv"), big);
  assert.deepEqual([put.http, put.stored], [200, { name: "big.csv", bytes: big.length }], JSON.stringify(put));
  const listed = await json("GET", at());
  assert.deepEqual(listed.objects.map((o) => [o.name, o.bytes]), [["big.csv", big.length], ["data.bin", 3000000]]);
  assert.equal(listed.used, big.length + 3000000);
  assert.ok(listed.limit >= listed.used);
  const whole = await send("GET", at("big.csv"));
  assert.equal(sha(Buffer.from(await whole.arrayBuffer())), sha(big));
  const part = await send("GET", at("big.csv", `&offset=${LINE.length}&length=${LINE.length}`));
  assert.deepEqual([await part.text(), part.headers.get("x-store-size")], [LINE, String(big.length)]);
});

await check("a command reads it in ranges through a pipe, without it ever being a file", async () => {
  const before = (await exec("true")).files.used;
  // Ranges written one after another into one pipe are the object again:
  // no line is cut. Counting lines is what a command can do with 20 MB;
  // awk manages about 5 MB in a command's instructions (contract 03, §7).
  const r = await exec(
    "n=$(store size big.csv); o=0; while [ $o -lt $n ]; do store get big.csv $o 8388608; o=$((o+8388608)); done | wc -l; " +
      `store get big.csv 0 ${LINE.length * 20000} | awk -F, '{ s += $3 } END { print NR, s }'`,
  );
  assert.equal(r.stdout, `${LINES}\n20000 ${20000 * 21.5}\n`, JSON.stringify(r).slice(0, 600));
  assert.equal(r.files.used, before, "nothing of it was stored in the sandbox");
  console.log(`     ${big.length} bytes in 3 ranges and 20,000 lines through awk: ${millions(r)}, ${Math.round(r.peakMemory / (1 << 20))} MiB of guest memory`);
});

await check("what is too much for one get, for one command, and for the sandbox's own room is refused", async () => {
  const whole = await exec("store get big.csv | wc -c; store get big.csv 0 8388609 | wc -c");
  assert.equal(whole.stdout, "0\n0\n");
  assert.match(whole.stderr, /read it in ranges/);
  // A second sandbox's worth through one command: the bound of a command is 64 MiB by default.
  const many = await exec("i=0; while [ $i -lt 9 ]; do store get big.csv 0 8388608 > /work/part; stat -c %s /work/part; i=$((i+1)); done; rm /work/part");
  assert.match(many.stdout, /^(8388608\n){8}0\n$/, JSON.stringify(many).slice(0, 400));
  assert.match(many.stderr, /go on in another command/);
  // The next command starts counting anew.
  assert.equal((await exec("store get big.csv 0 100 | wc -c")).stdout, "100\n");
  // More than fits as a file is not a file: the pipe ends, the command goes on.
  const full = await exec("o=0; while [ $o -lt 20300000 ]; do store get big.csv $o 4194304; o=$((o+4194304)); done > /work/all.csv; echo $?; rm -f /work/all.csv");
  assert.match(full.stderr, /No space left/, JSON.stringify(full).slice(0, 400));
});

await check("refusals from outside, and a restore that leaves the store as it is", async () => {
  const codes = async (method, url, body) => {
    const r = await json(method, url, body);
    return `${r.http} ${r.error?.code}`;
  };
  assert.equal(await codes("GET", at("nothing")), "404 no_stored");
  assert.equal(await codes("DELETE", at("nothing")), "404 no_stored");
  assert.equal(await codes("PUT", at("..%2Fx"), "x"), "400 invalid_arguments");
  assert.equal(await codes("PUT", `${base}/${box}/store`, "x"), "400 invalid_arguments");
  assert.equal(await codes("GET", at("big.csv", "&offset=x")), "400 invalid_arguments");
  assert.equal((await fetch(at("big.csv"))).status, 401);
  const made = await json("POST", `${base}/${box}/checkpoint`, JSON.stringify({ name: "before" }));
  assert.equal(made.ok, true, JSON.stringify(made));
  await exec("echo kept | store-put note.txt; store rm data.bin");
  const restored = await json("POST", `${base}/${box}/restore`, JSON.stringify({ id: made.checkpoint.id }));
  assert.equal(restored.ok, true);
  assert.equal((await exec("store | cut -f1")).stdout, "big.csv\nnote.txt\n");
});

await check("deleting the sandbox empties its store", async () => {
  const r = await json("DELETE", `${base}/${box}`);
  assert.equal(r.ok, true, JSON.stringify(r));
  assert.equal(r.deleted.stored, 2, JSON.stringify(r));
  const listed = await json("GET", at());
  assert.deepEqual([listed.objects, listed.used], [[], 0]);
  await removed(base, box, { authorization: `Bearer ${secret}` });
});

console.log(`${passed} checks passed`);
