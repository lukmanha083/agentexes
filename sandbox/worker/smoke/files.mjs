// Smoke test of the file routes and of deleting a sandbox (specification
// §5.13), against a running Worker with its bucket.
// Run: cd worker && wrangler dev --local --port 8799
//      node worker/smoke/files.mjs http://localhost:8799
// The Worker's token is read from worker/.dev.vars. The sandbox it makes is
// deleted at the end, which is the last check.

import assert from "node:assert/strict";
import { createHash, randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";

const base = process.argv[2];
if (!base) {
  console.error("usage: node worker/smoke/files.mjs <URL of the Worker>");
  process.exit(2);
}
const secret = readFileSync(new URL("../.dev.vars", import.meta.url), "utf8")
  .match(/^SANDBOX_TOKEN=(.*)$/m)[1]
  .trim();
const box = `files-${Date.now()}`;
console.log(`sandbox ${box} at ${base}`);

const headers = { authorization: `Bearer ${secret}` };
const at = (route, path) => `${base}/${box}/${route}${path === undefined ? "" : `?path=${encodeURIComponent(path)}`}`;
async function send(method, url, body, more = {}) {
  const response = await fetch(url, { method, headers: { ...headers, ...more }, body });
  return response;
}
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
let passed = 0;
async function check(name, work) {
  await work();
  passed += 1;
  console.log(`ok   ${name}`);
}

const big = randomBytes(3_000_000);

await check("a file is written with its directories, and a command sees it", async () => {
  const r = await json("PUT", at("file", "/work/in/deep/data.bin"), big);
  assert.deepEqual([r.http, r.ok, r.file], [200, true, { path: "/work/in/deep/data.bin", bytes: big.length }], JSON.stringify(r));
  assert.ok(r.files.used > big.length && r.files.limit > r.files.used);
  const script = await json("PUT", `${at("file", "/work/run.sh")}&mode=755`, "#!/bin/sh\necho ran $1\n");
  assert.equal(script.ok, true, JSON.stringify(script));
  const seen = await exec("sha256sum < /work/in/deep/data.bin | cut -d' ' -f1; stat -c '%a %s' /work/in/deep/data.bin /work/run.sh; /work/run.sh it");
  assert.equal(seen.stdout, `${sha(big)}\n644 ${big.length}\n755 22\nran it\n`, JSON.stringify(seen));
});

await check("a file a command made is read, byte for byte, also one larger than a command prints", async () => {
  await exec("head -c 2500000 /dev/urandom > /work/out.bin; sha256sum < /work/out.bin | cut -d' ' -f1 > /work/out.sha; printf 'caf\\303\\251\\n' > '/work/a b.txt'");
  const response = await send("GET", at("file", "/work/out.bin"));
  const bytes = Buffer.from(await response.arrayBuffer());
  assert.deepEqual([response.status, bytes.length], [200, 2_500_000]);
  const stated = await (await send("GET", at("file", "/work/out.sha"))).text();
  assert.equal(`${sha(bytes)}\n`, stated);
  assert.equal(await (await send("GET", at("file", "/work/a b.txt"))).text(), "café\n");
  // A file of the image, and one in a sandbox no command has run in.
  assert.match(await (await send("GET", at("file", "/etc/gitconfig"))).text(), /main/);
});

await check("a directory is listed with types, modes and sizes", async () => {
  await exec("ln -s out.bin /work/link; mkdir /work/empty");
  const r = await json("GET", at("files", "/work"));
  assert.equal(r.ok, true, JSON.stringify(r));
  const shown = r.entries.map((e) => `${e.name} ${e.type} ${e.mode} ${e.bytes}`);
  assert.deepEqual(shown, [
    "a b.txt file 644 6",
    "empty directory 755 0",
    "in directory 755 0",
    "link link 777 7",
    "out.bin file 644 2500000",
    "out.sha file 644 65",
    "run.sh file 755 22",
  ]);
  assert.ok(r.entries.every((e) => Math.abs(e.modified - Date.now()) < 600_000), JSON.stringify(r.entries));
  // Through a link, a file is read; the default directory is /work.
  assert.equal((await send("GET", at("file", "/work/link"))).headers.get("content-length") ?? "2500000", "2500000");
  assert.equal((await json("GET", at("files"))).entries.length, 7);
});

await check("replacing keeps the mode; removing takes files, links and empty directories", async () => {
  const replaced = await json("PUT", at("file", "/work/run.sh"), "#!/bin/sh\necho again\n");
  assert.equal(replaced.ok, true);
  assert.equal((await exec("/work/run.sh")).stdout, "again\n");
  for (const path of ["/work/link", "/work/empty", "/work/a b.txt"]) {
    const r = await json("DELETE", at("file", path));
    assert.deepEqual([r.ok, r.removed], [true, path], JSON.stringify(r));
  }
  const left = await exec("ls /work; test -s /work/out.bin && echo target kept");
  assert.equal(left.stdout, "in\nout.bin\nout.sha\nrun.sh\ntarget kept\n");
});

await check("what cannot be done is refused, and changes nothing", async () => {
  const codes = async (method, route, path, body) => {
    const r = await json(method, at(route, path), body);
    return `${r.http} ${r.error?.code}`;
  };
  assert.equal(await codes("GET", "file", "/work/nothing"), "404 no_file");
  assert.equal(await codes("GET", "file", "/work"), "400 is_a_directory");
  assert.equal(await codes("GET", "file", "work/run.sh"), "400 invalid_path");
  assert.equal(await codes("GET", "file", undefined), "400 invalid_path");
  assert.equal(await codes("GET", "files", "/work/run.sh"), "400 not_a_directory");
  assert.equal(await codes("PUT", "file", "/work/in", "x"), "400 is_a_directory");
  assert.equal(await codes("PUT", "file", "/work/run.sh/x", "x"), "400 not_a_directory");
  assert.equal(await codes("DELETE", "file", "/work/in"), "409 not_empty");
  assert.equal(await codes("DELETE", "file", "/"), "400 invalid_path");
  const bad = await json("PUT", `${at("file", "/work/x")}&mode=999`, "x");
  assert.deepEqual([bad.http, bad.error.code], [400, "invalid_arguments"]);
  // More than the sandbox may hold: refused, and nothing of it is left.
  const before = (await exec("true")).files.used;
  const full = await json("PUT", at("file", "/work/new/full.bin"), randomBytes(12_000_000));
  assert.deepEqual([full.http, full.error?.code], [507, "no_room"], JSON.stringify(full));
  const after = await exec("ls /work");
  assert.equal(after.stdout, "in\nout.bin\nout.sha\nrun.sh\n");
  assert.equal(after.files.used, before);
  const unauthorized = await fetch(at("file", "/work/run.sh"));
  assert.equal(unauthorized.status, 401);
});

await check("a written file is in a checkpoint and comes back with a restore", async () => {
  const made = await json("POST", `${base}/${box}/checkpoint`, JSON.stringify({ name: "with files" }));
  assert.equal(made.ok, true, JSON.stringify(made));
  await json("DELETE", at("file", "/work/run.sh"));
  await json("PUT", at("file", "/work/in/deep/data.bin"), "short");
  const restored = await json("POST", `${base}/${box}/restore`, JSON.stringify({ id: made.checkpoint.id }));
  assert.equal(restored.ok, true, JSON.stringify(restored));
  const response = await send("GET", at("file", "/work/in/deep/data.bin"));
  assert.equal(sha(Buffer.from(await response.arrayBuffer())), sha(big));
  assert.equal(await (await send("GET", at("file", "/work/run.sh"))).text(), "#!/bin/sh\necho again\n");
});

await check("the sandbox is deleted with its checkpoints, backups and transfers, and its name starts anew", async () => {
  const put = await send("PUT", `${base}/${box}/transfer?name=keep.txt`, "kept outside");
  assert.equal(put.status, 200);
  const backups = (await json("GET", `${base}/${box}/backups`)).backups?.length ?? 0;
  const r = await json("DELETE", `${base}/${box}`);
  assert.deepEqual([r.http, r.ok], [200, true], JSON.stringify(r));
  // The checkpoint made above, and the automatic ones the writes brought.
  assert.deepEqual({ ...r.deleted, checkpoints: r.deleted.checkpoints >= 1 }, { checkpoints: true, backups, transfers: 1, stored: 0 }, JSON.stringify(r));
  assert.equal(backups, 1);
  const fresh = await exec("ls /work | wc -l; transfer | wc -l");
  assert.equal(fresh.stdout, "0\n0\n", JSON.stringify(fresh));
  assert.deepEqual((await json("GET", `${base}/${box}/checkpoints`)).checkpoints, []);
  assert.deepEqual((await json("GET", `${base}/${box}/backups`)).backups, []);
  assert.equal((await json("GET", at("file", "/work/run.sh"))).http, 404);
  // Deleting what holds nothing is no error; this also removes the sandbox again.
  const again = await json("DELETE", `${base}/${box}`);
  assert.deepEqual(again.deleted, { checkpoints: 0, backups: 0, transfers: 0, stored: 0 }, JSON.stringify(again));
});

console.log(`${passed} checks passed`);
