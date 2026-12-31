// Smoke test of transfers: files handed from a sandbox to something outside
// it and back, as they would be to a Container (contract 01, §8). This file
// plays the outside: it fetches the archive the sandbox made, unpacks it with
// the host's `tar`, does some work on the files, packs the result and hands
// it back.
// Run: cd worker && wrangler dev --local --port 8799
//      node worker/smoke/transfer.mjs http://localhost:8799
// The Worker's token is read from worker/.dev.vars. It needs the bucket
// BACKUPS, and deletes the transfers it makes.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { removed } from "./cleanup.mjs";

const base = process.argv[2];
if (!base) {
  console.error("usage: node worker/smoke/transfer.mjs <URL of the Worker>");
  process.exit(2);
}
const secret = readFileSync(new URL("../.dev.vars", import.meta.url), "utf8")
  .match(/^SANDBOX_TOKEN=(.*)$/m)[1]
  .trim();
const box = `transfer-${Date.now()}`;
console.log(`sandbox ${box} at ${base}`);
const headers = { authorization: `Bearer ${secret}` };

async function json(method, action, body) {
  const response = await fetch(`${base}/${box}/${action}`, {
    method,
    headers: { ...headers, "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  return { ...(await response.json()), http: response.status };
}
// Runs a command and returns its answer; it must exit with 0.
async function run(cmd) {
  const r = await json("POST", "exec", { cmd });
  assert.deepEqual([r.http, r.status, r.code], [200, "exited", 0], `${cmd}: ${JSON.stringify(r)}`);
  return r;
}
const sh = async (cmd) => (await run(cmd)).stdout;
const upload = async (name, bytes) => {
  const response = await fetch(`${base}/${box}/transfer?name=${encodeURIComponent(name)}`, {
    method: "PUT",
    headers,
    body: bytes,
  });
  return { ...(await response.json()), http: response.status };
};
const download = (name) => fetch(`${base}/${box}/transfer?name=${encodeURIComponent(name)}`, { headers });
const names = async () => (await json("GET", "transfers")).transfers.map((t) => t.name);

let passed = 0;
async function check(name, work) {
  await work();
  passed += 1;
  console.log(`ok   ${name}`);
}

const scratch = mkdtempSync(join(tmpdir(), "sandbox-transfer-"));
try {
  await check("a sandbox packs a directory and hands it out", async () => {
    assert.deepEqual(await json("GET", "transfers"), { ok: true, transfers: [], http: 200 });
    await sh(
      "mkdir -p /work/project/src && cd /work/project && echo 'print(40 + 2)' > src/main.py && " +
        "printf 'one\\ntwo\\nthree\\n' > data.txt && ln -s src/main.py entry && chmod 750 src && " +
        // Bytes that are not text, and more than a megabyte.
        "head -c 1500000 /dev/urandom > blob.bin",
    );
    const put = await run("tar -czf - -C /work project | transfer put project.tgz");
    assert.match(put.stderr, /^transfer: project.tgz: \d+ bytes\n$/);
    const listed = await sh("transfer");
    assert.match(listed, /^project.tgz\t\d+\t\S+Z\n$/);
    assert.deepEqual(await names(), ["project.tgz"]);
  });

  let sum;
  await check("the outside gets the same bytes, works on the files, and hands a result back", async () => {
    sum = (await sh("md5sum < /work/project/blob.bin")).split(" ")[0];
    const response = await download("project.tgz");
    assert.equal(response.status, 200);
    writeFileSync(join(scratch, "in.tgz"), new Uint8Array(await response.arrayBuffer()));
    execFileSync("tar", ["-xzf", "in.tgz"], { cwd: scratch });
    const project = join(scratch, "project");
    assert.equal(readFileSync(join(project, "src/main.py"), "utf8"), "print(40 + 2)\n");
    assert.equal(readFileSync(join(project, "entry"), "utf8"), "print(40 + 2)\n");
    assert.equal(execFileSync("md5sum", [join(project, "blob.bin")]).toString().split(" ")[0], sum);

    // The work a Container would do: here, counting lines and adding a file.
    const lines = readFileSync(join(project, "data.txt"), "utf8").trim().split("\n").length;
    writeFileSync(join(project, "report.txt"), `data.txt has ${lines} lines\n`);
    writeFileSync(join(project, "data.txt"), "one\ntwo\nthree\nfour\n");
    execFileSync("tar", ["-czf", "out.tgz", "project"], { cwd: scratch });
    const put = await upload("result.tgz", readFileSync(join(scratch, "out.tgz")));
    assert.deepEqual([put.http, put.transfer.name], [200, "result.tgz"], JSON.stringify(put));
  });

  await check("the sandbox takes the result in, and keeps it", async () => {
    await sh("transfer get result.tgz | tar -xzf - -C /work");
    // A second command: what was taken in is stored, not only in memory.
    assert.equal(
      await sh("cd /work/project && cat report.txt && wc -l < data.txt && readlink entry && stat -c %a src && md5sum < blob.bin"),
      `data.txt has 3 lines\n4\nsrc/main.py\n750\n${sum}  -\n`,
    );
    // One file of an archive, without unpacking the rest.
    assert.equal(await sh("transfer get result.tgz | tar -xzOf - project/report.txt"), "data.txt has 3 lines\n");
  });

  await check("what cannot be done is refused, in the sandbox and outside", async () => {
    const missing = await json("POST", "exec", { cmd: 'transfer get nothing.tgz | wc -c; transfer rm nothing.tgz; echo "exit $?"' });
    assert.equal(missing.stdout, "0\nexit 1\n");
    assert.match(missing.stderr, /there is no transfer "nothing.tgz"/);
    const path = await json("POST", "exec", { cmd: 'echo x | transfer put ../escape; echo "exit $?"; transfer frobnicate; echo "exit $?"' });
    assert.equal(path.stdout, "exit 1\nexit 2\n");

    assert.equal((await download("nothing.tgz")).status, 404);
    assert.equal((await upload("../escape", new Uint8Array(1))).http, 400);
    assert.equal((await upload(".hidden", new Uint8Array(1))).http, 400);
    const large = await upload("large.bin", new Uint8Array((16 << 20) + 1));
    assert.deepEqual([large.http, large.error.code], [413, "too_large"]);
    const unauthorized = await fetch(`${base}/${box}/transfer?name=project.tgz`);
    assert.equal(unauthorized.status, 401);
    assert.deepEqual(await names(), ["project.tgz", "result.tgz"]);
  });

  await check("transfers are deleted from either side", async () => {
    await sh("transfer rm project.tgz");
    assert.deepEqual(await names(), ["result.tgz"]);
    const gone = await json("DELETE", "transfer?name=result.tgz");
    assert.deepEqual([gone.http, gone.transfer], [200, { name: "result.tgz" }]);
    assert.deepEqual(await names(), []);
    assert.equal(await sh("transfer | wc -l"), "0\n");
    // The files taken in are the sandbox's own and stay.
    assert.equal(await sh("cat /work/project/report.txt"), "data.txt has 3 lines\n");
  });
} finally {
  rmSync(scratch, { recursive: true, force: true });
}

// What this test made is deleted (specification §5.13); a failed test leaves
// it to be looked at.
for (const name of [box]) {
  await removed(base, name, { authorization: `Bearer ${secret}` });
}
console.log(`${passed} checks passed`);
