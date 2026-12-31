// Smoke test of checkpoints on a running sandbox: real commands, the real
// file system, the real database and, locally, a real bucket on disk.
// Run: cd worker && wrangler dev --local --port 8799 --var AUTO_CHECKPOINT_MINUTES:0.00001
//      node worker/smoke/checkpoint.mjs http://localhost:8799
// The Worker's token is read from worker/.dev.vars. Each run uses sandboxes
// of its own, named in the first line it prints. It needs no grant and calls
// no tool.
//
// Two parts depend on the deployment and are skipped, with a line that says
// so, where they cannot run: automatic checkpoints need an interval of a few
// milliseconds (the --var above), backups need the bucket BACKUPS. On a
// deployment the backups are real objects in R2; the test deletes the ones
// it makes.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { removed } from "./cleanup.mjs";

const base = process.argv[2];
if (!base) {
  console.error("usage: node worker/smoke/checkpoint.mjs <URL of the Worker>");
  process.exit(2);
}
const secret = readFileSync(new URL("../.dev.vars", import.meta.url), "utf8")
  .match(/^SANDBOX_TOKEN=(.*)$/m)[1]
  .trim();
const box = `checkpoint-${Date.now()}`;
const other = `${box}-copy`;
console.log(`sandboxes ${box} and ${other} at ${base}`);

async function send(method, action, body, sandbox = box) {
  const response = await fetch(`${base}/${sandbox}/${action}`, {
    method,
    headers: { authorization: `Bearer ${secret}`, "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  // `http`, because the answer of a command has a `status` of its own.
  return { ...(await response.json()), http: response.status };
}
const post = (action, body = {}, sandbox) => send("POST", action, body, sandbox);
const get = (action, sandbox) => send("GET", action, undefined, sandbox);
const remove = (id, sandbox) => send("DELETE", `checkpoint?id=${id}`, undefined, sandbox);
// The checkpoints a caller made; the sandbox may have made others.
const mine = async (sandbox) => (await get("checkpoints", sandbox)).checkpoints.filter((c) => !c.auto);

// Runs a command that must succeed, and returns what it printed.
async function sh(cmd, more = {}, sandbox = box) {
  const r = await post("exec", { cmd, ...more }, sandbox);
  assert.deepEqual([r.http, r.status, r.code, r.stderr], [200, "exited", 0, ""], `${cmd}: ${JSON.stringify(r)}`);
  return r.stdout;
}

// Everything under /work and /etc, with modes, link targets and contents, and
// whether the image's /bin/busybox links are there: two file systems with the
// same answer are the same for this test.
const PICTURE =
  "cd / && find work etc | sort | while read f; do " +
  'if [ -L "$f" ]; then echo "$f -> $(readlink "$f")"; ' +
  'elif [ -f "$f" ]; then echo "$f $(stat -c %a "$f") $(md5sum < "$f")"; ' +
  'else echo "$f/ $(stat -c %a "$f")"; fi; done; ls /bin | wc -l; ls /bin/uname /bin/cat 2>&1; true';
const picture = (more, sandbox) => sh(PICTURE, more, sandbox);

let passed = 0;
async function check(name, work) {
  await work();
  passed += 1;
  console.log(`ok   ${name}`);
}
function skip(name, why) {
  console.log(`skip ${name}: ${why}`);
}

const settings = await get("checkpoints");
const autoOn = settings.automatic.minutes > 0 && settings.automatic.minutes * 60_000 < 5;

let first;
let pictureFirst;

await check("a new sandbox has no checkpoints", async () => {
  assert.deepEqual([settings.http, settings.ok, settings.checkpoints], [200, true, []]);
  assert.equal(typeof settings.backups, "boolean");
});

await check("a checkpoint is made of files, a link, a mode and a removal", async () => {
  await sh(
    "mkdir -p /work/src && echo 'version 1' > /work/src/app.txt && " +
      "ln -s src/app.txt /work/current && chmod 600 /work/src/app.txt && " +
      // More than one stored row of 1 MB.
      "yes abcdefg | head -c 2500000 > /work/big && " +
      // A file of the base image removed, and one changed.
      "rm /bin/uname && echo 'sandbox' > /etc/hostname",
  );
  pictureFirst = await picture();
  assert.match(pictureFirst, /work\/current -> src\/app.txt/);
  assert.match(pictureFirst, /work\/src\/app.txt 600 /);
  assert.match(pictureFirst, /uname: No such file/);

  const made = await post("checkpoint", { name: "version 1" });
  assert.deepEqual([made.http, made.backupError], [200, undefined], JSON.stringify(made));
  first = made.checkpoint;
  assert.deepEqual([first.name, first.auto], ["version 1", false]);
  assert.ok(first.id >= 1 && first.inodes >= 5 && first.bytes > 2_500_000, JSON.stringify(first));
  assert.equal(typeof first.backup, settings.backups ? "string" : "object");
  assert.deepEqual(await mine(), [first]);
  // Making a checkpoint changes nothing.
  assert.equal(await picture(), pictureFirst);
});

let second;
let pictureSecond;

await check("restoring undoes changes, additions and removals", async () => {
  await sh(
    "echo 'version 2' > /work/src/app.txt && chmod 644 /work/src/app.txt && " +
      "rm /work/current /work/big && mkdir /work/new && echo added > /work/new/file && " +
      "ln -s /bin/busybox /bin/uname && rm /bin/cat && rm /etc/hostname",
  );
  pictureSecond = await picture();
  assert.notEqual(pictureSecond, pictureFirst);
  second = (await post("checkpoint", { name: "version 2" })).checkpoint;
  assert.ok(second.id > first.id);

  const restored = await post("restore", { id: first.id });
  assert.deepEqual([restored.http, restored.checkpoint], [200, first], JSON.stringify(restored));
  assert.equal(await picture(), pictureFirst);
  assert.equal(await sh("cat /work/current; wc -c < /work/big"), "version 1\n2500000\n");
});

await check("the restored file system takes new work, and a later checkpoint is still there", async () => {
  // New files must get inode numbers that no restored file has.
  await sh("for i in 1 2 3 4 5; do echo $i > /work/n$i; done; mkdir /work/d && mv /work/n1 /work/d/");
  assert.equal(await sh("cat /work/d/n1 /work/n5 /work/src/app.txt"), "1\n5\nversion 1\n");
  assert.equal(await sh("wc -c < /work/big"), "2500000\n");

  const forward = await post("restore", { id: second.id });
  assert.equal(forward.http, 200, JSON.stringify(forward));
  assert.equal(await picture(), pictureSecond);
  // Version 2 has no /bin/cat: the applet is called through busybox itself.
  assert.equal(
    await sh("busybox cat /work/src/app.txt /work/new/file; ls /work/d 2>&1 | grep -c 'No such file'"),
    "version 2\nadded\n1\n",
  );
  // And back once more: a checkpoint is not used up.
  await post("restore", { id: first.id });
  assert.equal(await picture(), pictureFirst);
});

await check("a restore waits for the command that is running", async () => {
  // The command writes its file at its end; the restore is asked for while
  // it runs, so it must come after and remove the file. (A command does not
  // return to the event loop, so the restore is not even heard before.)
  const running = post("exec", {
    cmd: "i=0; while [ $i -lt 30000 ]; do i=$((i+1)); done; echo late > /work/late; cat /work/late",
  });
  await new Promise((resolve) => setTimeout(resolve, 150));
  const restoring = post("restore", { id: first.id });
  assert.equal((await running).stdout, "late\n");
  assert.equal((await restoring).http, 200);
  assert.equal(await sh("ls /work/late 2>&1 | grep -c 'No such file'"), "1\n");
  assert.equal(await picture(), pictureFirst);
});

await check("a guest program reads files of a checkpoint with the command `checkpoint`", async () => {
  // The sandbox is at version 1; the checkpoint `second` holds version 2.
  const listed = await sh("checkpoint");
  assert.match(listed, new RegExp(`^${first.id}\\tmanual\\t\\S+Z\\t${first.bytes}\\tversion 1$`, "m"));
  assert.match(listed, new RegExp(`^${second.id}\\tmanual\\t.*\\tversion 2$`, "m"));

  assert.equal(await sh(`checkpoint cat ${second.id} /work/src/app.txt; cat /work/src/app.txt`), "version 2\nversion 1\n");
  // A path from the working directory of the command, and more than one file.
  assert.equal(
    await sh(`cd /work/src && checkpoint cat ${second.id} app.txt ../new/file`),
    "version 2\nadded\n",
  );
  // In a pipe, against the present file: what changed since.
  assert.equal(
    await sh(`checkpoint cat ${second.id} /work/src/app.txt | diff - /work/src/app.txt | grep -c '^[-+]version'`),
    "2\n",
  );
  // Bytes arrive as they are: the large file of version 1, read from the
  // checkpoint after the sandbox has gone on to version 2 and deleted it.
  const sum = await sh("md5sum < /work/big");
  await post("restore", { id: second.id });
  assert.equal(await sh(`checkpoint cat ${first.id} /work/big | md5sum`), sum);
  assert.equal(await sh(`checkpoint cat ${first.id} /work/big > /work/big && md5sum < /work/big`), sum);
  await post("restore", { id: first.id });

  // A file too large to hand over is refused whole, never cut short.
  await sh("yes 0123456789abcde | head -c 9000000 > /work/huge");
  const huge = (await post("checkpoint", { name: "huge" })).checkpoint;
  const cut = await post("exec", { cmd: `checkpoint cat ${huge.id} /work/huge | wc -c; rm /work/huge` });
  assert.deepEqual([cut.stdout, cut.stderr], ["0\n", "checkpoint: more than 8 MiB: read it in pieces, or restore the checkpoint\n"]);
  assert.equal((await remove(huge.id)).http, 200);
  await post("restore", { id: first.id });

  const names = await sh(`checkpoint ls ${second.id} /work`);
  assert.match(names, /^d\S+ .* new$/m);
  assert.doesNotMatch(names, / big$/m);

  // What it cannot do says so, and the command goes on.
  const missing = await post("exec", { cmd: `checkpoint cat 9999 /etc/passwd; echo "exit $?"` });
  assert.deepEqual([missing.stdout, missing.stderr], ["exit 1\n", "checkpoint: there is no checkpoint 9999\n"]);
  const absent = await post("exec", { cmd: `checkpoint cat ${first.id} /nowhere; echo "exit $?"` });
  assert.equal(absent.stdout, "exit 1\n");
  assert.match(absent.stderr, /nowhere': No such file/);
  const usage = await post("exec", { cmd: `checkpoint restore ${first.id}; echo "exit $?"` });
  assert.equal(usage.stdout, "exit 2\n");
  assert.match(usage.stderr, /^usage: checkpoint/);
  assert.equal(await picture(), pictureFirst);
});

await check("a command can run on a checkpoint, and nothing of it is kept", async () => {
  assert.equal(await picture({ checkpoint: second.id }), pictureSecond);
  const ran = await post("exec", {
    cmd: "busybox cat /work/src/app.txt; echo scratch > /work/scratch; rm -r /work/new; ls /work",
    checkpoint: second.id,
  });
  assert.deepEqual([ran.http, ran.stdout, ran.checkpoint], [200, "version 2\nscratch\nsrc\n", second.id]);
  // Neither the checkpoint nor the sandbox has changed.
  assert.equal(await picture({ checkpoint: second.id }), pictureSecond);
  assert.equal(await picture(), pictureFirst);
  const missing = await post("exec", { cmd: "true", checkpoint: 9999 });
  assert.deepEqual([missing.http, missing.error.code], [404, "no_checkpoint"]);
});

await check("what cannot be done is refused, and changes nothing", async () => {
  const missing = await post("restore", { id: 9999 });
  assert.deepEqual([missing.http, missing.error.code], [404, "no_checkpoint"]);
  for (const body of [{}, { id: "1" }, { id: 0 }, { id: 1.5 }]) {
    const bad = await post("restore", body);
    assert.deepEqual([bad.http, bad.error.code], [400, "invalid_arguments"], JSON.stringify(body));
  }
  const name = await post("checkpoint", { name: 5 });
  assert.deepEqual([name.http, name.error.code], [400, "invalid_arguments"]);
  assert.equal(await picture(), pictureFirst);

  const unauthorized = await fetch(`${base}/${box}/restore`, { method: "POST", body: '{"id":1}' });
  assert.equal(unauthorized.status, 401);
});

if (settings.backups) {
  await check("a checkpoint has a backup, which another sandbox can restore", async () => {
    const listed = await get("backups");
    assert.equal(listed.http, 200, JSON.stringify(listed));
    assert.deepEqual(
      listed.backups.map((b) => [b.backup, b.name, b.sandbox, b.usable, b.bytes]),
      [
        [first.backup, "version 1", box, true, first.bytes],
        [second.backup, "version 2", box, true, second.bytes],
      ],
    );
    // The other sandbox has never run a command, and has no backups.
    assert.deepEqual((await get("backups", other)).backups, []);
    const restored = await post("restore", { backup: first.backup, from: box }, other);
    assert.equal(restored.http, 200, JSON.stringify(restored));
    assert.deepEqual(
      [restored.checkpoint.name, restored.checkpoint.bytes, restored.checkpoint.backup],
      ["version 1", first.bytes, null],
    );
    assert.equal(await picture({}, other), pictureFirst);
    assert.equal(await sh("cat /work/current; wc -c < /work/big", {}, other), "version 1\n2500000\n");

    // The two go their own ways from here.
    await sh("echo 'the copy' > /work/src/app.txt && echo 1 > /work/only-here", {}, other);
    assert.equal(await picture(), pictureFirst);
    assert.equal((await mine(other)).length, 1);
    // The copy is a checkpoint of the other sandbox, which it can go back to.
    await post("restore", { id: restored.checkpoint.id }, other);
    assert.equal(await picture({}, other), pictureFirst);
  });

  await check("a backup that is here already is not fetched again, and wrong ones are refused", async () => {
    const before = (await mine()).length;
    const own = await post("restore", { backup: second.backup });
    assert.deepEqual([own.http, own.checkpoint.id], [200, second.id], JSON.stringify(own));
    assert.equal((await mine()).length, before);
    assert.equal(await picture(), pictureSecond);
    await post("restore", { id: first.id });

    const unknown = await post("restore", { backup: "00000000-0000-4000-8000-000000000000" });
    assert.deepEqual([unknown.http, unknown.error.code], [404, "no_backup"]);
    // The backup is this sandbox's, not the other's.
    const elsewhere = await post("restore", { backup: first.backup, from: other }, other);
    assert.deepEqual([elsewhere.http, elsewhere.error.code], [404, "no_backup"]);
    for (const body of [{ backup: "../x" }, { backup: first.backup, from: "a/b" }, { backup: 7 }]) {
      const bad = await post("restore", body);
      assert.deepEqual([bad.http, bad.error.code], [400, "invalid_arguments"], JSON.stringify(body));
    }
    assert.equal(await picture(), pictureFirst);
  });
} else {
  skip("backups", "this deployment has no bucket BACKUPS");
}

await check("a deleted checkpoint is gone, with its backup; the others and the files stay", async () => {
  const gone = await remove(second.id);
  assert.deepEqual([gone.http, gone.checkpoint, gone.backupError], [200, second, undefined], JSON.stringify(gone));
  assert.deepEqual(await mine(), [first]);
  assert.equal((await post("restore", { id: second.id })).http, 404);
  assert.equal((await remove(second.id)).http, 404);
  if (settings.backups) {
    assert.deepEqual((await get("backups")).backups.map((b) => b.backup), [first.backup]);
    assert.equal((await post("restore", { backup: second.backup })).http, 404);
  }
  assert.equal(await picture(), pictureFirst);
});

if (autoOn) {
  await check("the sandbox makes a checkpoint of its own before a command, after a change", async () => {
    const autos = async () => (await get("checkpoints")).checkpoints.filter((c) => c.auto);
    await post("restore", { id: first.id });
    // The file system is what a checkpoint holds: none is made.
    const clean = await post("exec", { cmd: "echo 'step 1' > /work/steps" });
    assert.equal(clean.autoCheckpoint, undefined);
    // Now it has changed: the next command is preceded by a checkpoint.
    const next = await post("exec", { cmd: "echo 'step 2' > /work/steps; rm /work/big" });
    assert.equal(typeof next.autoCheckpoint, "number", JSON.stringify(next));
    const made = (await autos()).find((c) => c.id === next.autoCheckpoint);
    assert.deepEqual([made.auto, made.name, made.backup], [true, "", null]);
    // A command that changes nothing leaves nothing to keep.
    await sh("cat /work/steps");
    assert.equal((await post("exec", { cmd: "true" })).autoCheckpoint, undefined);

    // Going back to it gives the files as they were before that command.
    assert.equal(await sh(`checkpoint cat ${made.id} /work/steps`), "step 1\n");
    assert.equal((await post("restore", { id: made.id })).http, 200);
    assert.equal(await sh("cat /work/steps; wc -c < /work/big"), "step 1\n2500000\n");

    // Only the newest are kept, and the caller's checkpoints are not touched.
    for (let i = 0; i < settings.automatic.keep + 3; i++) await sh(`echo ${i} > /work/steps`);
    const kept = await autos();
    assert.equal(kept.length, settings.automatic.keep);
    assert.ok(kept.every((c) => c.id > made.id));
    assert.deepEqual(await mine(), [first]);
    await post("restore", { id: first.id });
    assert.equal(await picture(), pictureFirst);
  });
} else {
  skip("automatic checkpoints", `the interval is ${settings.automatic.minutes} minutes; see the top of this file`);
}

await check("the number of checkpoints is bounded", async () => {
  let last;
  for (let i = 0; i < 40 && (!last || last.http === 200); i++) last = await post("checkpoint", {});
  assert.deepEqual([last.http, last.error.code], [409, "too_many_checkpoints"]);
  // Leave nothing behind: the sandboxes are not used again, and on a
  // deployment their backups would be paid for.
  for (const sandbox of [box, other]) {
    for (const c of await mine(sandbox)) assert.equal((await remove(c.id, sandbox)).http, 200);
    assert.deepEqual(await mine(sandbox), []);
  }
  if (settings.backups) assert.deepEqual((await get("backups")).backups, []);
});

// What this test made is deleted (specification §5.13); a failed test leaves
// it to be looked at.
// Both are tried, also when the first is not deleted.
const left = [];
for (const name of [box, other]) {
  await removed(base, name, { authorization: `Bearer ${secret}` }).catch((error) => left.push(error.message));
}
if (left.length > 0) throw new Error(left.join("; "));
console.log(`${passed} checks passed`);
