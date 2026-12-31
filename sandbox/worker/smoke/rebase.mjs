// Smoke test of moving a sandbox to a new base image (specification §5.8).
// It has two halves, with a change of the Worker's image between them:
//
//   node worker/smoke/rebase.mjs <URL> before <name>    on the old image
//   node worker/smoke/rebase.mjs <URL> after <name>     on the new image
//
// `worker/smoke/rebase.sh` does all of it on local `workerd`: it builds a
// second image, which differs from the Worker's in known ways (below), and
// runs the two halves with a restart between them.
//
// What the second image must differ in: it has the file
// /usr/share/new-image/hello ("hello from the new image\n"), another
// /etc/gitconfig, with the line "# new image", and no /usr/bin/jq.
// The Worker's token is read from worker/.dev.vars. It needs the bucket.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const [base, half, box] = process.argv.slice(2);
if (!base || !["before", "after"].includes(half) || !/^[\w-]{1,50}$/.test(box ?? "")) {
  console.error("usage: node worker/smoke/rebase.mjs <URL of the Worker> before|after <name>");
  process.exit(2);
}
const secret = readFileSync(new URL("../.dev.vars", import.meta.url), "utf8")
  .match(/^SANDBOX_TOKEN=(.*)$/m)[1]
  .trim();
const fork = `${box}-fork`;

async function call(name, method, action, body) {
  const response = await fetch(`${base}/${name}/${action}`, {
    method,
    headers: { authorization: `Bearer ${secret}`, "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  return { ...(await response.json()), http: response.status };
}
// Runs a command, which must exit with 0, and returns the whole answer.
async function run(cmd, extra = {}, name = box) {
  const r = await call(name, "POST", "exec", { cmd, ...extra });
  assert.deepEqual([r.http, r.status, r.code], [200, "exited", 0], `${cmd}: ${JSON.stringify(r)}`);
  return r;
}
const sh = async (cmd, extra, name) => (await run(cmd, extra, name)).stdout;

let passed = 0;
async function check(name, work) {
  await work();
  passed += 1;
  console.log(`ok   ${name}`);
}

// What the sandbox holds after the first half, as one command prints it.
const STATE =
  "cd /work && cat notes.txt && git -C repo log --format=%s && cat repo/a.txt && readlink link && " +
  "stat -c %a secret && cat /etc/hostname && ls /bin/unzip 2>&1 | grep -c 'No such' && md5sum < blob.bin";

if (half === "before") {
  await check("the old image: a sandbox adds files, changes one of the image's and removes one", async () => {
    await sh(
      "cd /work && echo 'kept across images' > notes.txt && ln -s notes.txt link && " +
        "echo s > secret && chmod 600 secret && head -c 1200000 /dev/urandom > blob.bin && md5sum blob.bin > blob.md5 && " +
        "mkdir repo && cd repo && git init -q && echo one > a.txt && git add a.txt && git commit -qm first && " +
        // A file of the image changed, and one removed.
        "echo renamed-by-agent > /etc/hostname && rm /bin/unzip && " +
        // Used below to show the old image is still there for old checkpoints.
        "jq --version > /dev/null && test ! -e /usr/share/new-image/hello",
    );
  });
  await check("a checkpoint with a backup, then more work", async () => {
    const made = await call(box, "POST", "checkpoint", { name: "first" });
    assert.equal(made.http, 200, JSON.stringify(made));
    assert.ok(made.checkpoint.backup, `no backup: ${JSON.stringify(made)}`);
    await sh("cd /work/repo && echo two >> a.txt && git commit -qam second && echo later > /work/later.txt");
    console.log(`     state: ${JSON.stringify(await sh(STATE))}`);
  });
  console.log(`${passed} checks passed; now change the Worker's image and run the second half`);
  process.exit(0);
}

let from;
await check("the first command on the new image moves the sandbox and says so", async () => {
  const r = await run("cat /work/later.txt");
  assert.equal(r.stdout, "later\n");
  assert.ok(r.rebased, `not moved: ${JSON.stringify(r)}`);
  assert.match(r.rebased.from, /^[0-9a-f]{64}$/);
  assert.match(r.rebased.to, /^[0-9a-f]{64}$/);
  assert.notEqual(r.rebased.from, r.rebased.to);
  assert.ok(r.rebased.paths >= 8, JSON.stringify(r.rebased));
  from = r.rebased.from;
  console.log(`     ${r.rebased.paths} paths carried over`);
  // Once: the next command is an ordinary one.
  assert.equal((await run("true")).rebased, undefined);
});

await check("its own files, its change to an image's file and its removal are kept", async () => {
  const state = await sh(STATE);
  const lines = state.split("\n");
  assert.deepEqual(lines.slice(0, 8), [
    "kept across images",
    "second",
    "first",
    "one",
    "two",
    "notes.txt",
    "600",
    "renamed-by-agent",
  ]);
  assert.equal(lines[8], "1");
  // The large file is the one that was written: its checksum was kept
  // beside it under the old image, and both came over.
  assert.match(lines[9], /^[0-9a-f]{32}\b/);
  assert.equal((await sh("cd /work && cat blob.md5")).trim(), `${lines[9].split(/\s/)[0]}  blob.bin`);
  assert.equal((await sh("cd /work && wc -c < blob.bin")).trim(), "1200000");
  // The repository is whole, read by the new image's git.
  await sh("cd /work/repo && git fsck --strict 2>&1 && git status --short | wc -l | grep -qx 0");
});

await check("what it did not touch is the new image's: added, changed and dropped", async () => {
  assert.equal(await sh("cat /usr/share/new-image/hello"), "hello from the new image\n");
  assert.equal(await sh("grep -c '# new image' /etc/gitconfig"), "1\n");
  const jq = await call(box, "POST", "exec", { cmd: "jq --version" });
  assert.equal(jq.code, 127, JSON.stringify(jq));
  // And it takes new work, which is there after a new start of the file system.
  await sh("cd /work/repo && echo three >> a.txt && git commit -qam third && bash -c 'echo ${BASH_VERSION%%.*}'");
});

let first;
await check("checkpoints made on the old image are listed and read as they were, on the old image", async () => {
  const listed = await call(box, "GET", "checkpoints");
  first = listed.checkpoints.find((c) => c.name === "first");
  assert.ok(first, JSON.stringify(listed));
  const safety = listed.checkpoints.find((c) => c.name === "before the move to a new image");
  assert.ok(safety?.auto, JSON.stringify(listed));
  assert.equal(await sh(`checkpoint cat ${first.id} /work/notes.txt`), "kept across images\n");
  assert.equal(await sh(`checkpoint cat ${safety.id} /work/later.txt`), "later\n");
  // A command on the old checkpoint has the old image's programs.
  const old = await run("jq --version && test ! -e /usr/share/new-image/hello && cat /work/repo/a.txt", {
    checkpoint: first.id,
  });
  assert.match(old.stdout, /^jq-[\d.]+\none\n$/);
});

await check("restoring a checkpoint of the old image moves it too", async () => {
  const restored = await call(box, "POST", "restore", { id: first.id });
  assert.equal(restored.http, 200, JSON.stringify(restored));
  assert.equal(restored.rebased?.from, from);
  assert.equal(
    await sh("cd /work && git -C repo log --format=%s && cat /etc/hostname && ls later.txt 2>&1 | grep -c 'No such'"),
    "first\nrenamed-by-agent\n1\n",
  );
  assert.equal(await sh("cat /usr/share/new-image/hello"), "hello from the new image\n");
  // The checkpoint itself is as it was made, and can be restored again.
  assert.equal((await call(box, "POST", "restore", { id: first.id })).rebased?.from, from);
});

await check("a backup of the old image is restored into another sandbox, on the new image", async () => {
  const listed = await call(box, "GET", "backups");
  const backup = listed.backups.find((b) => b.name === "first");
  assert.ok(backup, JSON.stringify(listed));
  assert.deepEqual([backup.usable, backup.moves], [true, true]);
  const restored = await call(fork, "POST", "restore", { backup: backup.backup, from: box });
  assert.equal(restored.http, 200, JSON.stringify(restored));
  assert.equal(restored.rebased?.from, from);
  assert.equal(
    await sh("cat /work/notes.txt /etc/hostname /usr/share/new-image/hello && git -C /work/repo log --format=%s", {}, fork),
    "kept across images\nrenamed-by-agent\nhello from the new image\nfirst\n",
  );
  // A checkpoint made now is of the new image: restoring it moves nothing.
  const made = await call(fork, "POST", "checkpoint", { name: "on the new image" });
  assert.equal((await call(fork, "POST", "restore", { id: made.checkpoint.id })).rebased, undefined);
});

console.log(`${passed} checks passed`);
