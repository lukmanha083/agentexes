// Tests of checkpoints.js on a database in memory.
// Run: node --test worker/test/*.test.mjs

import assert from "node:assert/strict";
import { DatabaseSync } from "node:sqlite";
import { test } from "node:test";
import { Backups } from "../src/backups.js";
import { CheckpointError, Checkpoints, MAX_CHECKPOINTS, MAX_NAME } from "../src/checkpoints.js";

// The identity of an image is a SHA-256.
const IMAGE = "a".repeat(64);

// A database with the tables of a sandbox (index.js) and its checkpoints.
// `put` and `drop` change the stored file system as a command would; `state`
// reads it back.
function setup() {
  const db = new DatabaseSync(":memory:");
  db.exec("CREATE TABLE inodes (ino INTEGER, seq INTEGER, data BLOB, PRIMARY KEY (ino, seq))");
  db.exec("CREATE TABLE removed (ino INTEGER PRIMARY KEY)");
  const sql = { exec: (query, ...values) => db.prepare(query).all(...values) };
  const world = { db, sql, time: 1_800_000_000_000, reloads: 0 };
  world.transaction = (work) => {
    db.exec("BEGIN");
    try {
      work();
      db.exec("COMMIT");
    } catch (e) {
      db.exec("ROLLBACK");
      throw e;
    }
  };
  world.checkpoints = new Checkpoints({
    sql,
    now: () => world.time,
    transaction: world.transaction,
  });
  // What `persist` of index.js does after a command that changed files.
  world.command = (work) => {
    work();
    world.checkpoints.touch();
  };
  world.put = (ino, ...chunks) => {
    sql.exec("DELETE FROM inodes WHERE ino = ?", ino);
    sql.exec("DELETE FROM removed WHERE ino = ?", ino);
    chunks.forEach((text, seq) =>
      sql.exec("INSERT INTO inodes (ino, seq, data) VALUES (?, ?, ?)", ino, seq, Buffer.from(text)),
    );
  };
  world.drop = (ino) => {
    sql.exec("DELETE FROM inodes WHERE ino = ?", ino);
    sql.exec("INSERT OR REPLACE INTO removed (ino) VALUES (?)", ino);
  };
  world.state = () => ({
    inodes: sql
      .exec("SELECT ino, seq, data FROM inodes ORDER BY ino, seq")
      .map((r) => [r.ino, r.seq, Buffer.from(r.data).toString()]),
    removed: sql.exec("SELECT ino FROM removed ORDER BY ino").map((r) => r.ino),
  });
  world.reload = () => {
    world.reloads += 1;
  };
  return world;
}

const refuses = (work, code) =>
  assert.throws(work, (e) => e instanceof CheckpointError && e.code === code);

test("a checkpoint records the stored file system and its size", () => {
  const w = setup();
  assert.deepEqual(w.checkpoints.list(), []);
  const empty = w.checkpoints.create(undefined, IMAGE);
  assert.deepEqual(empty, {
    id: 1,
    name: "",
    created: w.time,
    inodes: 0,
    bytes: 0,
    auto: false,
    backup: null,
  });

  w.put(7, "hello ", "world");
  w.put(9, "x");
  w.drop(3);
  w.time += 1000;
  const second = w.checkpoints.create("before the upgrade", IMAGE);
  assert.deepEqual(second, {
    id: 2,
    name: "before the upgrade",
    created: w.time,
    inodes: 2,
    bytes: 12,
    auto: false,
    backup: null,
  });
  assert.deepEqual(w.checkpoints.list(), [empty, second]);
  // The image's identity is kept, but is not the caller's business.
  assert.equal(w.sql.exec("SELECT image FROM checkpoints WHERE id = 2")[0].image, IMAGE);
});

test("restoring puts back changed, added and removed inodes, and reloads", () => {
  const w = setup();
  w.put(7, "hello ", "world");
  w.drop(3);
  const before = w.state();
  const { id } = w.checkpoints.create("a", IMAGE);

  w.put(7, "changed"); // a file rewritten, now in one chunk
  w.put(11, "new file"); // a file added
  w.put(3, "back"); // a removed file of the image created again
  w.drop(5); // another file of the image removed
  assert.notDeepEqual(w.state(), before);

  const restored = w.checkpoints.restore(id, w.reload);
  assert.equal(restored.id, id);
  assert.deepEqual(w.state(), before);
  assert.equal(w.reloads, 1);
});

test("a checkpoint is a copy: later changes and other checkpoints leave it alone", () => {
  const w = setup();
  w.put(7, "one");
  const one = w.checkpoints.create("one", IMAGE).id;
  const stateOne = w.state();
  w.put(7, "two");
  w.put(8, "more");
  const two = w.checkpoints.create("two", IMAGE).id;
  const stateTwo = w.state();
  w.put(7, "three");

  w.checkpoints.restore(one, w.reload);
  assert.deepEqual(w.state(), stateOne);
  // Going back does not lose the later checkpoint, and a checkpoint can be
  // restored more than once.
  w.checkpoints.restore(two, w.reload);
  assert.deepEqual(w.state(), stateTwo);
  w.put(7, "four");
  w.checkpoints.restore(two, w.reload);
  assert.deepEqual(w.state(), stateTwo);
});

test("the reload sees the restored rows, and its failure undoes the restore", () => {
  const w = setup();
  w.put(7, "kept");
  const { id } = w.checkpoints.create("a", IMAGE);
  w.put(7, "current");
  const current = w.state();

  let seen;
  w.checkpoints.restore(id, () => {
    seen = w.state();
  });
  assert.deepEqual(seen.inodes, [[7, 0, "kept"]]);

  w.put(7, "current");
  assert.throws(
    () =>
      w.checkpoints.restore(id, () => {
        throw new Error("stored inode 7 is not valid");
      }),
    /stored inode 7/,
  );
  assert.deepEqual(w.state(), current);
});

test("a restore says which base image the checkpoint was made with", () => {
  const w = setup();
  w.put(7, "old image");
  const { id } = w.checkpoints.create("a", IMAGE);
  assert.equal(w.checkpoints.imageOf(id), IMAGE);
  w.put(7, "current");
  // The rows are the checkpoint's when the image is told, so that they can
  // be moved to another image inside the same transaction.
  let told;
  w.checkpoints.restore(id, (image) => {
    told = [image, w.state().inodes.length];
    w.reload();
  });
  assert.deepEqual(told, [IMAGE, 1]);
  assert.equal(w.checkpoints.stored(id).removed.length, 0);
  refuses(() => w.checkpoints.imageOf(99), "no_checkpoint");
});

test("deleting a checkpoint frees its rows and never reuses its number", () => {
  const w = setup();
  w.put(7, "data");
  const one = w.checkpoints.create("one", IMAGE).id;
  const two = w.checkpoints.create("two", IMAGE).id;
  const current = w.state();

  assert.equal(w.checkpoints.remove(two).name, "two");
  assert.deepEqual(w.checkpoints.list().map((c) => c.id), [one]);
  assert.equal(w.sql.exec("SELECT COUNT(*) AS n FROM checkpoint_inodes WHERE id = ?", two)[0].n, 0);
  assert.deepEqual(w.state(), current);
  refuses(() => w.checkpoints.restore(two, w.reload), "no_checkpoint");
  refuses(() => w.checkpoints.remove(two), "no_checkpoint");
  // A caller that kept the number 2 must not get another checkpoint by it.
  assert.equal(w.checkpoints.create("three", IMAGE).id, 3);
});

test("arguments are checked and the number of checkpoints is bounded", () => {
  const w = setup();
  for (const id of [undefined, null, "1", 0, -1, 1.5, Number.NaN, 2 ** 60]) {
    refuses(() => w.checkpoints.restore(id, w.reload), "invalid_arguments");
    refuses(() => w.checkpoints.remove(id), "invalid_arguments");
  }
  refuses(() => w.checkpoints.restore(1, w.reload), "no_checkpoint");
  refuses(() => w.checkpoints.create(7, IMAGE), "invalid_arguments");
  refuses(() => w.checkpoints.create("x".repeat(MAX_NAME + 1), IMAGE), "invalid_arguments");
  assert.equal(w.reloads, 0);

  for (let i = 0; i < MAX_CHECKPOINTS; i++) w.checkpoints.create(`c${i}`, IMAGE);
  refuses(() => w.checkpoints.create("one too many", IMAGE), "too_many_checkpoints");
  w.checkpoints.remove(1);
  assert.equal(w.checkpoints.create("fits again", IMAGE).id, MAX_CHECKPOINTS + 1);
});

const AUTO = { minutes: 10, keep: 2 };

test("an automatic checkpoint is made after a change, and not more often than asked", () => {
  const w = setup();
  // Nothing has changed: there is nothing to keep.
  assert.equal(w.checkpoints.automatic(IMAGE, AUTO), null);
  w.command(() => w.put(7, "one"));
  // Turned off.
  assert.equal(w.checkpoints.automatic(IMAGE, { minutes: 0, keep: 2 }), null);

  const first = w.checkpoints.automatic(IMAGE, AUTO);
  assert.deepEqual([first.id, first.auto, first.name, first.bytes], [1, true, "", 3]);
  // No change since: none is made, however much time passes.
  w.time += 60 * 60_000;
  assert.equal(w.checkpoints.automatic(IMAGE, AUTO), null);
  // A change, but the last automatic checkpoint is young.
  w.time += 1;
  const young = w.time;
  w.command(() => w.put(7, "two"));
  assert.equal(w.checkpoints.automatic(IMAGE, AUTO).id, 2);
  w.command(() => w.put(7, "three"));
  w.time = young + 9 * 60_000;
  assert.equal(w.checkpoints.automatic(IMAGE, AUTO), null);
  w.time = young + 10 * 60_000;
  assert.equal(w.checkpoints.automatic(IMAGE, AUTO).id, 3);
});

test("only the newest automatic checkpoints are kept, and a caller's are left alone", () => {
  const w = setup();
  w.command(() => w.put(7, "kept by the caller"));
  const mine = w.checkpoints.create("mine", IMAGE);
  for (let i = 0; i < 5; i++) {
    w.time += 11 * 60_000;
    w.command(() => w.put(7, `version ${i}`));
    assert.ok(w.checkpoints.automatic(IMAGE, AUTO));
  }
  assert.deepEqual(
    w.checkpoints.list().map((c) => [c.id, c.auto]),
    [[mine.id, false], [5, true], [6, true]],
  );
  // The rows of the pruned ones are gone too.
  assert.deepEqual(
    w.sql.exec("SELECT DISTINCT id FROM checkpoint_inodes ORDER BY id").map((r) => r.id),
    [1, 5, 6],
  );
  // The newest automatic checkpoint holds what the last command but one left.
  w.command(() => w.put(7, "broken"));
  w.checkpoints.restore(6, w.reload);
  assert.deepEqual(w.state().inodes, [[7, 0, "version 4"]]);
});

test("a caller's checkpoint and a restore count as the last checkpoint", () => {
  const w = setup();
  w.command(() => w.put(7, "one"));
  w.checkpoints.create("mine", IMAGE);
  // The file system is what the caller's checkpoint holds: none is due.
  assert.equal(w.checkpoints.automatic(IMAGE, AUTO), null);
  w.command(() => w.put(7, "two"));
  w.checkpoints.restore(1, w.reload);
  assert.equal(w.checkpoints.automatic(IMAGE, AUTO), null);
  // Automatic checkpoints are not counted against the caller's limit.
  for (let i = 1; i < MAX_CHECKPOINTS; i++) w.checkpoints.create(`c${i}`, IMAGE);
  w.command(() => w.put(7, "three"));
  assert.ok(w.checkpoints.automatic(IMAGE, AUTO).auto);
  refuses(() => w.checkpoints.create("one too many", IMAGE), "too_many_checkpoints");
});

test("a database made before automatic checkpoints is brought up to date", () => {
  const db = new DatabaseSync(":memory:");
  db.exec("CREATE TABLE inodes (ino INTEGER, seq INTEGER, data BLOB, PRIMARY KEY (ino, seq))");
  db.exec("CREATE TABLE removed (ino INTEGER PRIMARY KEY)");
  db.exec(
    "CREATE TABLE checkpoints (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, created INTEGER NOT NULL, image TEXT NOT NULL, inodes INTEGER NOT NULL, bytes INTEGER NOT NULL)",
  );
  db.exec("INSERT INTO checkpoints (name, created, image, inodes, bytes) VALUES ('old', 5, 'image-a', 0, 0)");
  const checkpoints = new Checkpoints({
    sql: { exec: (query, ...values) => db.prepare(query).all(...values) },
    transaction: (work) => work(),
    now: () => 6,
  });
  assert.deepEqual(checkpoints.list(), [
    { id: 1, name: "old", created: 5, inodes: 0, bytes: 0, auto: false, backup: null },
  ]);
});

// A bucket in memory with the methods of R2 that backups.js uses.
function bucket() {
  const objects = new Map();
  const bytesOf = (value) =>
    typeof value === "string" ? new TextEncoder().encode(value) : new Uint8Array(value).slice();
  return {
    objects,
    puts: 0,
    async put(key, value) {
      this.puts += 1;
      if (this.failAt === this.puts) throw new Error("the bucket is not reachable");
      objects.set(key, bytesOf(value));
    },
    async head(key) {
      return objects.has(key) ? { key } : null;
    },
    async get(key) {
      const bytes = objects.get(key);
      if (!bytes) return null;
      return {
        arrayBuffer: async () => bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength),
        text: async () => new TextDecoder().decode(bytes),
      };
    },
    async list({ prefix }) {
      const keys = [...objects.keys()].filter((k) => k.startsWith(prefix)).sort();
      return { objects: keys.map((key) => ({ key })), truncated: false };
    },
    async delete(keys) {
      for (const key of [keys].flat()) objects.delete(key);
    },
  };
}

const IMAGE_BYTES = new Uint8Array([1, 2, 3]);
const rejects = (promise, code) =>
  assert.rejects(promise, (e) => e instanceof CheckpointError && e.code === code);

// Fetches the backup `backup` of `from` into `w` as a checkpoint, as
// `checkpointRestore` of index.js does.
async function fetchBackup(w, backups, from, backup, own = false) {
  const manifest = await backups.manifest(from, backup);
  w.checkpoints.importBegin();
  for await (const part of backups.parts(from, manifest)) w.checkpoints.importPart(part);
  return w.checkpoints.importEnd({ ...manifest, backup: own ? backup : null });
}

test("a backup holds a checkpoint, and another sandbox can restore it", async () => {
  const a = setup();
  const store = bucket();
  const backups = new Backups({ bucket: store });
  a.put(7, "hello ", "world");
  a.put(9, "x".repeat(5000));
  a.drop(3);
  const before = a.state();
  const made = a.checkpoints.create("release", IMAGE);
  // Small parts, so that the rows go into several.
  const backup = await backups.upload("box-a", made, IMAGE, IMAGE_BYTES, a.checkpoints.parts(made.id, 2000));
  assert.match(backup, /^[0-9a-f-]{36}$/);
  assert.equal(a.checkpoints.setBackup(made.id, backup).backup, backup);
  assert.deepEqual(a.checkpoints.findBackup(backup).id, made.id);

  const keys = [...store.objects.keys()].sort();
  assert.deepEqual(keys.slice(0, 1), [`images/${IMAGE}.img`]);
  assert.ok(keys.filter((k) => k.includes("/part-")).length >= 2, keys.join(" "));
  assert.deepEqual(await backups.list("box-a"), [
    { sandbox: "box-a", backup, id: 1, name: "release", created: a.time, inodes: 2, bytes: 5011, image: IMAGE },
  ]);
  assert.deepEqual(await backups.list("box-b"), []);
  // "box" is the start of "box-a" but not its name.
  assert.deepEqual(await backups.list("box"), []);

  // Another sandbox, with nothing in its database.
  const b = setup();
  const copy = await fetchBackup(b, backups, "box-a", backup);
  assert.deepEqual(copy, { ...made, backup: null });
  b.checkpoints.restore(copy.id, b.reload);
  assert.deepEqual(b.state(), before);

  // The same sandbox after it lost its database: the checkpoint is its own
  // again, and deleting it may delete the backup.
  const again = setup();
  assert.equal((await fetchBackup(again, backups, "box-a", backup, true)).backup, backup);

  await backups.remove("box-a", backup);
  assert.deepEqual(await backups.list("box-a"), []);
  assert.deepEqual([...store.objects.keys()], [`images/${IMAGE}.img`]);
  await rejects(backups.manifest("box-a", backup), "no_backup");
});

test("a second backup does not store the base image again, and an empty one is whole", async () => {
  const w = setup();
  const store = bucket();
  const backups = new Backups({ bucket: store });
  const one = w.checkpoints.create("empty", IMAGE);
  const first = await backups.upload("box", one, IMAGE, IMAGE_BYTES, w.checkpoints.parts(one.id));
  const puts = store.puts;
  const second = await backups.upload("box", one, IMAGE, IMAGE_BYTES, w.checkpoints.parts(one.id));
  // One part and the manifest.
  assert.equal(store.puts - puts, 2);
  assert.notEqual(first, second);
  const other = setup();
  other.put(7, "to be replaced");
  const copy = await fetchBackup(other, backups, "box", first);
  other.checkpoints.restore(copy.id, other.reload);
  assert.deepEqual(other.state(), { inodes: [], removed: [] });
});

test("a backup that was changed or cut short is refused, and takes nothing in", async () => {
  const a = setup();
  const store = bucket();
  const backups = new Backups({ bucket: store });
  a.put(7, "hello world");
  const made = a.checkpoints.create("a", IMAGE);
  const backup = await backups.upload("box-a", made, IMAGE, IMAGE_BYTES, a.checkpoints.parts(made.id));
  const partKey = `sandboxes/box-a/${backup}/part-00000`;
  const good = store.objects.get(partKey);

  const b = setup();
  const changed = good.slice();
  changed[changed.length - 1] ^= 1;
  store.objects.set(partKey, changed);
  await rejects(fetchBackup(b, backups, "box-a", backup), "invalid_backup");
  store.objects.delete(partKey);
  await rejects(fetchBackup(b, backups, "box-a", backup), "invalid_backup");
  assert.deepEqual(b.checkpoints.list(), []);

  // Bytes that are not records, should they ever pass the check.
  for (const bytes of [[9], [1, 0, 0], [1, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 99, 0, 0, 0, 1]]) {
    b.checkpoints.importBegin();
    refuses(() => b.checkpoints.importPart(new Uint8Array(bytes)), "invalid_backup");
  }

  // A manifest that counts more than its parts hold, or that lists none.
  store.objects.set(partKey, good);
  const manifestKey = `sandboxes/box-a/${backup}/manifest.json`;
  const manifest = JSON.parse(new TextDecoder().decode(store.objects.get(manifestKey)));
  for (const more of [{ inodes: manifest.inodes + 1 }, { bytes: manifest.bytes - 1 }]) {
    store.objects.set(manifestKey, new TextEncoder().encode(JSON.stringify({ ...manifest, ...more })));
    await rejects(fetchBackup(b, backups, "box-a", backup), "invalid_backup");
  }
  assert.deepEqual(b.checkpoints.list(), []);
  store.objects.set(manifestKey, new TextEncoder().encode(JSON.stringify({ ...manifest, parts: [] })));
  await rejects(backups.manifest("box-a", backup), "invalid_backup");
  store.objects.set(manifestKey, new TextEncoder().encode(JSON.stringify(manifest)));
  assert.equal((await fetchBackup(b, backups, "box-a", backup)).inodes, manifest.inodes);

  store.objects.set(`sandboxes/box-a/${backup}/manifest.json`, new TextEncoder().encode("{}"));
  await rejects(backups.manifest("box-a", backup), "invalid_backup");
  assert.deepEqual(await backups.list("box-a"), []);
});

test("a backup that fails leaves nothing in the bucket, and names are checked", async () => {
  const w = setup();
  const store = bucket();
  const backups = new Backups({ bucket: store });
  w.put(7, "data");
  const made = w.checkpoints.create("a", IMAGE);
  // The image, the part, then the manifest fails.
  store.failAt = 3;
  await assert.rejects(
    backups.upload("box", made, IMAGE, IMAGE_BYTES, w.checkpoints.parts(made.id)),
    /not reachable/,
  );
  assert.deepEqual([...store.objects.keys()], [`images/${IMAGE}.img`]);

  const id = "00000000-0000-4000-8000-000000000000";
  for (const [sandbox, backup] of [["../other", id], ["a/b", id], ["", id], ["box", "../x"], ["box", 5]]) {
    await rejects(backups.manifest(sandbox, backup), "invalid_arguments");
  }
  await rejects(backups.list("a/b"), "invalid_arguments");
  await rejects(backups.manifest("box", id), "no_backup");

  // There is no room for the checkpoint a backup would become.
  for (let i = 1; i < MAX_CHECKPOINTS; i++) w.checkpoints.create(`c${i}`, IMAGE);
  refuses(() => w.checkpoints.importBegin(), "too_many_checkpoints");
});

test("a base image is kept once and read back only if it is what its name says", async () => {
  const store = bucket();
  const backups = new Backups({ bucket: store });
  const bytes = new TextEncoder().encode("an image");
  const digest = [...new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))]
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
  await backups.keepImage(digest, bytes);
  await backups.keepImage(digest, new TextEncoder().encode("not written over"));
  assert.deepEqual([...store.objects.keys()], [`images/${digest}.img`]);
  assert.deepEqual(new Uint8Array(await backups.image(digest)), bytes);
  // One that is missing, one whose bytes are not its name's, a name that is a path.
  await assert.rejects(backups.image("b".repeat(64)), (e) => e.code === "image_changed");
  await backups.keepImage("c".repeat(64), bytes);
  await assert.rejects(backups.image("c".repeat(64)), (e) => e.code === "image_changed");
  await assert.rejects(backups.image("../x"), (e) => e.code === "invalid_arguments");
  await assert.rejects(backups.keepImage("../x", bytes), (e) => e.code === "invalid_arguments");
});
