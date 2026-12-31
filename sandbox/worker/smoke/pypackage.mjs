// Smoke test of Python packages brought in by transfer (specification
// §5.10): this file plays the outside, which hands a wheel to the sandbox;
// the sandbox unpacks it where Python looks for a user's packages, compiles
// it and imports it. The wheel is made here, of two small modules, so the
// test downloads nothing.
// Run: cd worker && wrangler dev --local --port 8799
//      node worker/smoke/pypackage.mjs http://localhost:8799 [wheel files]
// Wheels named after the address are real packages to try as well (fetch
// them from PyPI yourself, in the order their imports need): each is handed
// in, unpacked, compiled and imported, and its cost is printed. They must
// be `…-none-any.whl`: a package with compiled parts cannot run here.
// The Worker's token is read from worker/.dev.vars. It needs the bucket
// BACKUPS, and deletes the transfers it makes.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { basename } from "node:path";
import { crc32 } from "node:zlib";
import { removed } from "./cleanup.mjs";

const [base, ...wheels] = process.argv.slice(2);
if (!base) {
  console.error("usage: node worker/smoke/pypackage.mjs <URL of the Worker> [wheel files]");
  process.exit(2);
}
const secret = readFileSync(new URL("../.dev.vars", import.meta.url), "utf8")
  .match(/^SANDBOX_TOKEN=(.*)$/m)[1]
  .trim();
const box = `pypackage-${Date.now()}`;
console.log(`sandbox ${box} at ${base}`);
const headers = { authorization: `Bearer ${secret}` };
const SITE = "/root/.local/lib/python3.12/site-packages";

async function exec(cmd) {
  const response = await fetch(`${base}/${box}/exec`, {
    method: "POST",
    headers: { ...headers, "content-type": "application/json" },
    body: JSON.stringify({ cmd }),
  });
  return { ...(await response.json()), http: response.status };
}
// Runs a command and returns its answer; it must exit with 0.
async function run(cmd) {
  const r = await exec(cmd);
  assert.deepEqual([r.http, r.status, r.code], [200, "exited", 0], `${cmd}: ${JSON.stringify(r)}`);
  return r;
}
async function transfer(method, name, body) {
  const response = await fetch(`${base}/${box}/transfer?name=${encodeURIComponent(name)}`, {
    method,
    headers,
    body,
  });
  assert.equal(response.status, 200, `${method} ${name}: ${await response.text()}`);
}
const cost = (r) =>
  `${Math.round(r.instructions / 1e6)} million instructions, ${r.peakMemory >> 20} MiB` +
  (r.attempts > 1 ? `, ${r.attempts} attempts` : "");

// A zip archive of `files` ({ name: text }), without compression: all a
// wheel is.
function zip(files) {
  const parts = [];
  const directory = [];
  let offset = 0;
  for (const [name, text] of Object.entries(files)) {
    const data = Buffer.from(text);
    const file = Buffer.from(name);
    const head = Buffer.alloc(30);
    head.writeUInt32LE(0x04034b50, 0);
    head.writeUInt16LE(20, 4);
    head.writeUInt32LE(crc32(data), 14);
    head.writeUInt32LE(data.length, 18);
    head.writeUInt32LE(data.length, 22);
    head.writeUInt16LE(file.length, 26);
    const entry = Buffer.alloc(46);
    entry.writeUInt32LE(0x02014b50, 0);
    entry.writeUInt16LE(20, 4);
    entry.writeUInt16LE(20, 6);
    head.copy(entry, 10, 8, 30);
    entry.writeUInt32LE(offset, 42);
    parts.push(head, file, data);
    directory.push(entry, file);
    offset += 30 + file.length + data.length;
  }
  const size = directory.reduce((n, b) => n + b.length, 0);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(directory.length / 2, 8);
  end.writeUInt16LE(directory.length / 2, 10);
  end.writeUInt32LE(size, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...parts, ...directory, end]);
}

const WHEEL = "smokepkg-1.0-py3-none-any.whl";
const wheel = zip({
  "smokepkg/__init__.py": 'from .table import render\n__version__ = "1.0"\n',
  "smokepkg/table.py":
    "import json, statistics\n\n" +
    "def render(rows):\n" +
    '    """Rows of (name, numbers) as lines of name, count and mean."""\n' +
    '    return "\\n".join(f"{name} {len(v)} {statistics.mean(v):.2f}" for name, v in sorted(rows))\n',
  "smokepkg-1.0.dist-info/METADATA": "Metadata-Version: 2.1\nName: smokepkg\nVersion: 1.0\n",
  "smokepkg-1.0.dist-info/WHEEL": "Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n",
});
// The steps of specification §5.10, for the transfer `name`.
const install = (name) =>
  `mkdir -p ${SITE} && transfer get ${name} > /tmp/p.whl && unzip -q -o /tmp/p.whl -d ${SITE} && rm /tmp/p.whl`;

let passed = 0;
async function check(name, work) {
  await work();
  passed += 1;
  console.log(`ok   ${name}`);
}

await check("before it is brought in, the package is not there", async () => {
  const r = await exec("python3 -c 'import smokepkg'");
  assert.equal(r.code, 1, JSON.stringify(r));
  assert.match(r.stderr, /No module named 'smokepkg'/);
});

await check("a wheel handed in as a transfer is unpacked, compiled and imported", async () => {
  await transfer("PUT", WHEEL, wheel);
  await run(install(WHEEL));
  const compiled = await run(`python3 -m compileall -q ${SITE} && find ${SITE} -name '*.pyc' | wc -l`);
  assert.equal(compiled.stdout.trim(), "2", JSON.stringify(compiled));
  const r = await run(
    `python3 -c 'import smokepkg; print(smokepkg.__version__); print(smokepkg.render([("b", [1, 2]), ("a", [3, 4, 8])]))'`,
  );
  assert.equal(r.stdout, "1.0\na 3 5.00\nb 2 1.50\n", JSON.stringify(r));
  assert.equal(r.stderr, "");
  console.log(`     ${cost(r)}`);
});

await check("it is still there after a checkpoint is restored over its removal", async () => {
  const made = await fetch(`${base}/${box}/checkpoint`, {
    method: "POST",
    headers: { ...headers, "content-type": "application/json" },
    body: JSON.stringify({ name: "with the package", backup: false }),
  }).then((r) => r.json());
  assert.equal(made.ok, true, JSON.stringify(made));
  await run("rm -rf /root/.local");
  assert.equal((await exec("python3 -c 'import smokepkg'")).code, 1);
  const restored = await fetch(`${base}/${box}/restore`, {
    method: "POST",
    headers: { ...headers, "content-type": "application/json" },
    body: JSON.stringify({ id: made.checkpoint.id }),
  }).then((r) => r.json());
  assert.equal(restored.ok, true, JSON.stringify(restored));
  assert.equal((await run("python3 -c 'import smokepkg; print(smokepkg.__version__)'")).stdout, "1.0\n");
  const gone = await fetch(`${base}/${box}/checkpoint?id=${made.checkpoint.id}`, { method: "DELETE", headers });
  assert.equal(gone.status, 200, await gone.text());
});

await check("a script in /work uses it", async () => {
  const r = await run(
    "cd /work && printf 'import smokepkg, sys\\nprint(smokepkg.render([(\"x\", [2, 4])]))\\n' > use.py && python3 use.py",
  );
  assert.equal(r.stdout, "x 2 3.00\n", JSON.stringify(r));
});
await transfer("DELETE", WHEEL);

// Real packages, when named: not checks of this file, but measurements.
for (const path of wheels) {
  const name = basename(path);
  assert.match(name, /-none-any\.whl$/, `${name} has compiled parts, or is not a wheel`);
  const module = readFileSync(path).length && name.split("-")[0].replace(/^python_/, "");
  await transfer("PUT", name, readFileSync(path));
  const unpacked = await run(install(name));
  await transfer("DELETE", name);
  console.log(`${name}: unpacked, ${cost(unpacked)}`);
  // Compiling and importing may end at a limit: that is a result, not a failure of this file.
  const compiled = await exec(`python3 -m compileall -q ${SITE}`);
  console.log(`     compile: ${compiled.status ?? compiled.error?.code} ${compiled.code ?? ""}, ${cost(compiled)}`);
  const imported = await exec(`python3 -c 'import ${module}; print("imported")'`);
  console.log(
    `     import ${module}: ${imported.status ?? imported.error?.code} ${imported.code ?? ""}, ${cost(imported)}` +
      (imported.stderr ? `, ${imported.stderr.trim().split("\n").pop()}` : ""),
  );
}
if (wheels.length) {
  const r = await run(`du -sk /root/.local | cut -f1; df -k /work | tail -1 | awk '{print $4}'`);
  const [used, free] = r.stdout.trim().split("\n");
  console.log(`packages on disk: ${used} KiB; free in the sandbox: ${free} KiB`);
}

// What this test made is deleted (specification §5.13); a failed test leaves
// it to be looked at.
for (const name of [box]) {
  await removed(base, name, { authorization: `Bearer ${secret}` });
}
console.log(`${passed} checks passed`);
