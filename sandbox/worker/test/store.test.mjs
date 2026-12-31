// Tests of store.js on a bucket in memory.
// Run: node --test worker/test/*.test.mjs

import assert from "node:assert/strict";
import { test } from "node:test";
import { CheckpointError } from "../src/checkpoints.js";
import { Gate, HELD_MS } from "../src/gate.js";
import { MAX_GET_BYTES, MAX_PUT_BYTES, megabytes, Store, storeCommand } from "../src/store.js";

// A bucket in memory with the methods of R2 that store.js uses.
function bucket() {
  const objects = new Map();
  let clock = 1_800_000_000_000;
  const all = async (value) => new Uint8Array(value instanceof Uint8Array ? value : await new Response(value).arrayBuffer());
  return {
    objects,
    async put(key, value) {
      objects.set(key, { bytes: (await all(value)).slice(), uploaded: new Date((clock += 1000)) });
    },
    async head(key) {
      return objects.has(key) ? { key, size: objects.get(key).bytes.length } : null;
    },
    async get(key, { range } = {}) {
      const object = objects.get(key);
      if (!object) return null;
      const part = range ? object.bytes.slice(range.offset, range.offset + range.length) : object.bytes.slice();
      return { size: object.bytes.length, body: new Response(part).body, arrayBuffer: async () => part.buffer };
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
const text = (v) => (typeof v === "string" ? v : new TextDecoder().decode(v));
const rejects = (promise, code) => assert.rejects(promise, (e) => e instanceof CheckpointError && e.code === code);
const guest = (store, limit = 1 << 20) => ({ store, sandbox: "box", read: { used: 0, limit } });

test("megabytes of a deployment's variable", () => {
  assert.equal(megabytes(undefined, 64), 64 << 20);
  assert.equal(megabytes("", 64), 64 << 20);
  assert.equal(megabytes("0", 64), 0);
  assert.equal(megabytes("0.5", 64), 1 << 19);
  assert.equal(megabytes("many", 64), 64 << 20);
  assert.equal(megabytes("-1", 64), 64 << 20);
});

test("objects are put, listed, read whole and in ranges, and removed", async () => {
  const store = new Store({ bucket: bucket(), maxBytes: 1000 });
  assert.deepEqual(await store.put("box", "a.txt", bytes("0123456789"), 10), { name: "a.txt", bytes: 10 });
  await store.put("box", "b.txt", new Response("stream").body, "6");
  await store.put("other", "a.txt", bytes("theirs"), 6);
  const usage = await store.usage("box");
  assert.deepEqual(usage.objects.map((o) => [o.name, o.bytes]), [["a.txt", 10], ["b.txt", 6]]);
  assert.deepEqual([usage.used, usage.limit], [16, 1000]);
  assert.equal(await store.size("box", "b.txt"), 6);
  const most = { bytes: 100, message: () => "too much" };
  assert.equal(text(await store.read("box", "a.txt", undefined, undefined, most)), "0123456789");
  assert.equal(text(await store.read("box", "a.txt", "3", "4", most)), "3456");
  assert.equal(text(await store.read("box", "a.txt", 8, 100, most)), "89");
  assert.equal(text(await store.read("box", "a.txt", 10, 5, most)), "");
  assert.equal(text(await store.read("box", "a.txt", 99, undefined, most)), "");
  const opened = await store.open("box", "a.txt", "2", "3");
  assert.deepEqual([opened.size, opened.offset, opened.length, await new Response(opened.body).text()], [10, 2, 3, "234"]);
  assert.equal((await store.open("box", "a.txt", 10)).body, null);
  await store.remove("box", "a.txt");
  await rejects(store.size("box", "a.txt"), "no_stored");
  await rejects(store.remove("box", "a.txt"), "no_stored");
  await rejects(store.open("box", "a.txt"), "no_stored");
  assert.equal(text(await store.read("other", "a.txt", 0, undefined, most)), "theirs");
});

test("names that are paths, and numbers that are not, are refused", async () => {
  const store = new Store({ bucket: bucket(), maxBytes: 1000 });
  for (const name of ["../x", "a/b", ".hidden", "-rf", "", undefined, "x".repeat(65)]) {
    await rejects(store.put("box", name, bytes("x"), 1), "invalid_arguments");
  }
  await rejects(store.put("../box", "a", bytes("x"), 1), "invalid_arguments");
  await rejects(store.list("a/b"), "invalid_arguments");
  await store.put("box", "a", bytes("0123"), 4);
  const most = { bytes: 100, message: () => "" };
  for (const bad of ["-1", "1.5", "x", "1e3", " 1"]) {
    await rejects(store.read("box", "a", bad, undefined, most), "invalid_arguments");
    await rejects(store.open("box", "a", 0, bad), "invalid_arguments");
  }
  await rejects(store.put("box", "b", bytes("x"), "x"), "invalid_arguments");
});

test("a sandbox keeps at most its bound, counted before anything is written", async () => {
  const b = bucket();
  const store = new Store({ bucket: b, maxBytes: 20 });
  await store.put("box", "a", bytes("0123456789"), 10);
  await store.put("box", "b", bytes("0123456789"), 10);
  await rejects(store.put("box", "c", bytes("x"), 1), "store_full");
  assert.equal(b.objects.has("store/box/c"), false);
  // Replacing counts the room the old object gives back.
  await store.put("box", "a", bytes("01234"), 5);
  await store.put("box", "c", bytes("01234"), 5);
  await rejects(store.put("box", "a", bytes("0123456"), 7), "store_full");
  // Another sandbox has a bound of its own.
  await store.put("box2", "a", bytes("0123456789012345"), 16);
  // A store that is turned off holds nothing, but can still be emptied.
  const off = new Store({ bucket: b, maxBytes: 0 });
  await rejects(off.put("box", "d", bytes("x"), 1), "not_available");
  await rejects(off.list("box"), "not_available");
  assert.equal(await off.removeAll("box"), 3);
  assert.deepEqual([...b.objects.keys()], ["store/box2/a"]);
});

test("the guest's commands", async () => {
  const state = guest(new Store({ bucket: bucket(), maxBytes: 1000 }));
  assert.deepEqual(await storeCommand(["store"], "", state), [0, "", ""]);
  assert.deepEqual(await storeCommand(["store-put", "notes.txt"], bytes("line 1\nline 2\n"), state), [0, "", "store-put: notes.txt: 14 bytes\n"]);
  const [, listed] = await storeCommand(["store"], "", state);
  assert.match(listed, /^notes\.txt\t14\t\d{4}-\d\d-\d\dT[\d:.]+Z\n$/);
  assert.deepEqual(await storeCommand(["store", "size", "notes.txt"], "", state), [0, "14\n", ""]);
  let [code, out] = await storeCommand(["store", "get", "notes.txt"], "", state);
  assert.deepEqual([code, text(out)], [0, "line 1\nline 2\n"]);
  [code, out] = await storeCommand(["store", "get", "notes.txt", "7", "4"], "", state);
  assert.deepEqual([code, text(out)], [0, "line"]);
  assert.equal(state.read.used, 18);
  assert.deepEqual(await storeCommand(["store", "rm", "notes.txt"], "", state), [0, "", ""]);
  assert.deepEqual(await storeCommand(["store", "rm", "notes.txt"], "", state), [1, "", 'store: there is no "notes.txt" in the store\n']);
  for (const argv of [["store", "get"], ["store", "put", "x"], ["store", "size"], ["store", "get", "a", "1", "2", "3"], ["store-put"], ["store-put", "a", "b"]]) {
    assert.equal((await storeCommand(argv, "", state))[0], 2, argv.join(" "));
  }
  assert.equal((await storeCommand(["store", "get", "../x"], "", state))[0], 1);
  assert.deepEqual(await storeCommand(["store"], "", { ...state, store: null }), [1, "", "store: this deployment has no bucket for a store\n"]);
});

test("one get, and one command, read only so much", async () => {
  const b = bucket();
  const store = new Store({ bucket: b, maxBytes: 64 << 20 });
  const state = guest(store, MAX_GET_BYTES + 100);
  await store.put("box", "big", new Uint8Array(MAX_GET_BYTES + 1000), MAX_GET_BYTES + 1000);
  // More than one get prints: refused, with the way to read it.
  let [code, out, err] = await storeCommand(["store", "get", "big"], "", state);
  assert.deepEqual([code, out], [1, ""]);
  assert.match(err, /read it in ranges, as store get big 0 8388608/);
  assert.equal(state.read.used, 0);
  [code, out] = await storeCommand(["store", "get", "big", "0", String(MAX_GET_BYTES)], "", state);
  assert.deepEqual([code, out.length, state.read.used], [0, MAX_GET_BYTES, MAX_GET_BYTES]);
  // The command's bound: 100 bytes are left of it.
  [code, out] = await storeCommand(["store", "get", "big", String(MAX_GET_BYTES), "100"], "", state);
  assert.deepEqual([code, out.length], [0, 100]);
  [code, out, err] = await storeCommand(["store", "get", "big", "0", "1"], "", state);
  assert.deepEqual([code, out], [1, ""]);
  assert.match(err, /may read 8388708 \(STORE_READ_MB\): go on in another command/);
  // Reading nothing is still allowed, and so is the rest.
  assert.equal((await storeCommand(["store", "size", "big"], "", state))[0], 0);
  // A put that is more than standard input may carry.
  [code, , err] = await storeCommand(["store-put", "huge"], { length: MAX_PUT_BYTES + 1 }, state);
  assert.equal(code, 1);
  assert.match(err, /at most 16 MiB at a time/);
});

test("puts at the same time are admitted one after another", async () => {
  const b = bucket();
  // A bucket that takes its time, so that the puts overlap.
  const put = b.put;
  b.put = async (...args) => {
    await new Promise((resolve) => setTimeout(resolve, 5));
    return put(...args);
  };
  const store = new Store({ bucket: b, maxBytes: 20 });
  const twelve = bytes("012345678901");
  const done = await Promise.allSettled([store.put("box", "a", twelve, 12), store.put("box", "b", twelve, 12), store.put("box", "c", twelve, 12)]);
  assert.deepEqual(done.map((r) => r.status), ["fulfilled", "rejected", "rejected"]);
  assert.equal(done[1].reason.code, "store_full");
  assert.equal((await store.usage("box")).used, 12);
  // A put that has ended counts no longer, and one that failed neither.
  await store.put("box", "b", bytes("01234567"), 8);
  await store.remove("box", "b");
  b.put = async () => {
    throw new Error("the bucket is away");
  };
  await assert.rejects(store.put("box", "b", bytes("01234567"), 8), /away/);
  b.put = put;
  await store.put("box", "b", bytes("01234567"), 8);
  // A put whose writer was lost still counts, but not against the same
  // put again: 12 on their way and 12 more of that name are 12.
  await store.remove("box", "b");
  await store.admit("box", "c", 8);
  await store.put("box", "c", bytes("01234567"), 8);
  await rejects(store.put("box", "d", bytes("x"), 1), "store_full");
  // A put that is under way already, of an object that lost count of it,
  // is counted without being asked, and stands in the way of the next.
  const box3 = await store.admit("box3", "big", 20, true);
  await rejects(store.put("box3", "a", bytes("x"), 1), "store_full");
  box3();
  await store.put("box3", "a", bytes("x"), 1);
  // Another sandbox does not wait for this one's bound.
  await store.put("box2", "a", twelve, 12);
});

test("what is opened is described by the object the body is of", async () => {
  const b = bucket();
  const store = new Store({ bucket: b, maxBytes: 1000 });
  await store.put("box", "f", bytes("0123456789"), 10);
  // Put again, shorter, between the look at its size and the reading.
  const head = b.head;
  b.head = async (key) => {
    const found = await head(key);
    b.objects.get(key).bytes = bytes("01234");
    return found;
  };
  const whole = await store.open("box", "f");
  assert.deepEqual([whole.size, whole.offset, whole.length], [5, 0, 5]);
  assert.equal(await new Response(whole.body).text(), "01234");
  b.objects.get("store/box/f").bytes = bytes("0123456789");
  const tail = await store.open("box", "f", 8);
  assert.deepEqual([tail.size, tail.offset, tail.length, tail.body], [5, 5, 0, null]);
});

test("a put counts while it says it is under way, and no longer than its time when it says nothing", async () => {
  let time = 0;
  const gate = new Gate(() => time);
  const seen = async () => {
    let pending;
    (await gate.admit("look", 0, (now) => void (pending = now.map((p) => p.name))))();
    return pending;
  };
  const long = await gate.admit("long", 5, () => {});
  await gate.admit("lost", 5, () => {});
  time = HELD_MS - 1;
  long.again();
  time = HELD_MS;
  assert.deepEqual(await seen(), ["long"]);
  time = 2 * HELD_MS - 2;
  long.again();
  time = 3 * HELD_MS - 3;
  assert.deepEqual(await seen(), ["long"]);
  long();
  assert.deepEqual(await seen(), []);
  assert.equal(gate.idle, true);
});
