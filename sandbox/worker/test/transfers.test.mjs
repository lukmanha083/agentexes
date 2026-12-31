// Tests of transfers.js on a bucket in memory.
// Run: node --test worker/test/*.test.mjs

import assert from "node:assert/strict";
import { test } from "node:test";
import { Backups } from "../src/backups.js";
import { CheckpointError } from "../src/checkpoints.js";
import { MAX_TRANSFER_BYTES, MAX_TRANSFERS, Transfers } from "../src/transfers.js";

// A bucket in memory with the methods of R2 that transfers.js uses.
function bucket() {
  const objects = new Map();
  let clock = 1_800_000_000_000;
  return {
    objects,
    async put(key, value) {
      objects.set(key, { bytes: new Uint8Array(value).slice(), uploaded: new Date((clock += 1000)) });
    },
    async head(key) {
      return objects.has(key) ? { key } : null;
    },
    async get(key) {
      const object = objects.get(key);
      if (!object) return null;
      return { arrayBuffer: async () => object.bytes.slice().buffer };
    },
    // Two objects a page, so that a list of more is read in pages.
    async list({ prefix, cursor = 0 }) {
      const keys = [...objects.keys()].filter((k) => k.startsWith(prefix)).sort();
      const page = keys.slice(cursor, cursor + 2);
      return {
        objects: page.map((key) => ({ key, size: objects.get(key).bytes.length, uploaded: objects.get(key).uploaded })),
        truncated: cursor + 2 < keys.length,
        cursor: cursor + 2,
      };
    },
    async delete(key) {
      for (const k of [key].flat()) objects.delete(k);
    },
  };
}

const bytes = (text) => new TextEncoder().encode(text);
const rejects = (promise, code) =>
  assert.rejects(promise, (e) => e instanceof CheckpointError && e.code === code);

test("a transfer is stored under the sandbox's name, read back, listed and deleted", async () => {
  const store = bucket();
  const transfers = new Transfers({ bucket: store });
  assert.deepEqual(await transfers.list("box"), []);
  assert.deepEqual(await transfers.put("box", "project.tgz", bytes("archive")), { name: "project.tgz", bytes: 7 });
  await transfers.put("box", "a.txt", bytes("a"));
  await transfers.put("box", "result_1.tar.gz", new Uint8Array([0, 255, 10, 13]));
  assert.deepEqual([...store.objects.keys()].sort(), [
    "transfers/box/a.txt",
    "transfers/box/project.tgz",
    "transfers/box/result_1.tar.gz",
  ]);
  assert.deepEqual(await transfers.get("box", "project.tgz"), bytes("archive"));
  // Bytes come back as they went in.
  assert.deepEqual(await transfers.get("box", "result_1.tar.gz"), new Uint8Array([0, 255, 10, 13]));
  const listed = await transfers.list("box");
  assert.deepEqual(listed.map((t) => [t.name, t.bytes]), [["a.txt", 1], ["project.tgz", 7], ["result_1.tar.gz", 4]]);
  assert.ok(listed.every((t) => t.uploaded > 1_800_000_000_000));

  // A second one of the same name takes the place of the first.
  await transfers.put("box", "a.txt", bytes("again"));
  assert.deepEqual(await transfers.get("box", "a.txt"), bytes("again"));
  assert.equal((await transfers.list("box")).length, 3);

  assert.deepEqual(await transfers.remove("box", "a.txt"), { name: "a.txt" });
  await rejects(transfers.get("box", "a.txt"), "no_transfer");
  await rejects(transfers.remove("box", "a.txt"), "no_transfer");
  assert.equal((await transfers.list("box")).length, 2);
});

test("a sandbox sees only its own transfers", async () => {
  const transfers = new Transfers({ bucket: bucket() });
  await transfers.put("box", "x", bytes("of box"));
  await transfers.put("box-2", "x", bytes("of box-2"));
  assert.deepEqual(await transfers.get("box", "x"), bytes("of box"));
  assert.deepEqual((await transfers.list("box")).map((t) => t.name), ["x"]);
  // "bo" is the start of "box" but not its name.
  assert.deepEqual(await transfers.list("bo"), []);
  await rejects(transfers.get("bo", "x"), "no_transfer");
});

test("names cannot be paths or options, and nothing is stored for a bad one", async () => {
  const store = bucket();
  const transfers = new Transfers({ bucket: store });
  for (const name of ["", ".", "..", "../x", "a/b", ".hidden", "-rf", "a b", "x".repeat(65), 5, null]) {
    await rejects(transfers.put("box", name, bytes("x")), "invalid_arguments");
    await rejects(transfers.get("box", name), "invalid_arguments");
    await rejects(transfers.remove("box", name), "invalid_arguments");
  }
  for (const sandbox of ["", "a/b", "../box", "x".repeat(65), undefined]) {
    await rejects(transfers.put(sandbox, "x", bytes("x")), "invalid_arguments");
    await rejects(transfers.list(sandbox), "invalid_arguments");
  }
  assert.equal(store.objects.size, 0);
});

test("the size and the number of transfers are bounded", async () => {
  const store = bucket();
  const transfers = new Transfers({ bucket: store });
  await rejects(transfers.put("box", "big", new Uint8Array(MAX_TRANSFER_BYTES + 1)), "too_large");
  assert.equal(store.objects.size, 0);
  assert.equal((await transfers.put("box", "big", new Uint8Array(MAX_TRANSFER_BYTES))).bytes, MAX_TRANSFER_BYTES);
  await transfers.remove("box", "big");

  for (let i = 0; i < MAX_TRANSFERS; i++) await transfers.put("box", `t${i}`, bytes("x"));
  await rejects(transfers.put("box", "one-too-many", bytes("x")), "too_many_transfers");
  // One that is there can still be written again, and another sandbox has room.
  await transfers.put("box", "t0", bytes("new"));
  await transfers.put("other", "t0", bytes("x"));
  await transfers.remove("box", "t1");
  await transfers.put("box", "fits-again", bytes("x"));
  assert.equal((await transfers.list("box")).length, MAX_TRANSFERS);
});

test("everything of one sandbox is deleted, and nothing of another whose name starts the same", async () => {
  const b = bucket();
  const transfers = new Transfers({ bucket: b });
  for (const name of ["a.tgz", "b.tgz", "c.tgz"]) await transfers.put("box", name, bytes("x"));
  await transfers.put("box2", "a.tgz", bytes("x"));
  for (const key of [
    "sandboxes/box/b1/manifest.json",
    "sandboxes/box/b1/part-0",
    "sandboxes/box/b2/manifest.json",
    "sandboxes/box/b2/part-0",
    "sandboxes/box/b3/part-0",
    "sandboxes/box2/b1/manifest.json",
    "images/abc.img",
  ]) {
    await b.put(key, bytes("x"));
  }
  assert.equal(await transfers.removeAll("box"), 3);
  assert.equal(await new Backups({ bucket: b }).removeAll("box"), 2);
  assert.deepEqual([...b.objects.keys()].sort(), ["images/abc.img", "sandboxes/box2/b1/manifest.json", "transfers/box2/a.tgz"]);
  assert.equal(await transfers.removeAll("box"), 0);
  assert.equal(await new Backups({ bucket: b }).removeAll("box"), 0);
  await rejects(transfers.removeAll("../box2"), "invalid_arguments");
  await rejects(new Backups({ bucket: b }).removeAll("box/../box2"), "invalid_arguments");
});

test("a transfer without a name is refused, not stored under the folder", async () => {
  const b = bucket();
  const transfers = new Transfers({ bucket: b });
  await rejects(transfers.put("box", undefined, bytes("x")), "invalid_arguments");
  await rejects(transfers.get("box", undefined), "invalid_arguments");
  await rejects(transfers.remove("box", undefined), "invalid_arguments");
  assert.equal(b.objects.size, 0);
});

test("transfers put at the same time do not pass the number together", async () => {
  const store = bucket();
  const transfers = new Transfers({ bucket: store });
  for (let i = 0; i < MAX_TRANSFERS - 1; i++) await transfers.put("box", `t${i}`, bytes("x"));
  const done = await Promise.allSettled([
    transfers.put("box", "new-a", bytes("x")),
    transfers.put("box", "new-b", bytes("x")),
    // One that is there is written again whatever the number.
    transfers.put("box", "t0", bytes("again")),
  ]);
  assert.deepEqual(done.map((r) => r.status), ["fulfilled", "rejected", "fulfilled"]);
  assert.equal(done[1].reason.code, "too_many_transfers");
  assert.equal((await transfers.list("box")).length, MAX_TRANSFERS);
});
