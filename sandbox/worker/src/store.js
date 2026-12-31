// The store: files a sandbox keeps outside its own 14 MiB (contract 03).
//
// A sandbox's file system is in the memory of its object and is small. What
// an agent is not working on it puts here: named objects in the bucket,
// under the sandbox's name, that stay until they are deleted:
//
//   store/<sandbox>/<name>
//
//   store-put big.csv < /work/big.csv        in the sandbox
//   store                                    lists them
//   store get big.csv 0 4194304 | wc -l      the first 4 MiB, through a pipe
//   PUT /<sandbox>/store?name=big.csv        outside: passed on to the bucket
//                                            as it arrives, so it may be
//                                            larger than a sandbox
//
// It is room to keep things, not room to work: a file must still fit in the
// sandbox to be opened there. An object is not part of a checkpoint and is
// deleted only by name or with its sandbox. The bucket is billed and nothing
// at Cloudflare caps it, so everything is bounded here: what a sandbox
// keeps, how many objects, what one `store get` reads, and what one command
// reads in all.
//
// This file does no I/O of its own: it is given the bucket, so the tests run
// it under Node (worker/test/store.test.mjs).

import { CheckpointError as StoreError } from "./checkpoints.js";
import { gateOf } from "./gate.js";

/** Objects one sandbox may keep: one page of the bucket's listing. */
export const MAX_STORED = 1000;
/** Bytes a guest's `store-put` takes: standard input of a host command. */
export const MAX_PUT_BYTES = 16 << 20;
/** Bytes one `store get` of a guest prints: they pass through the object's memory. */
export const MAX_GET_BYTES = 8 << 20;
/** Megabytes a sandbox keeps, and a command reads, unless the deployment says otherwise. */
export const DEFAULT_MAX_MB = 1024;
export const DEFAULT_READ_MB = 64;

const SANDBOX = /^[\w-]{1,64}$/;
// A file name, as for transfers: neither a path nor an option of a command.
const NAME = /^[A-Za-z0-9_][\w.-]{0,63}$/;

// Asks `key` for a sandbox's folder. A name that is missing is not that.
const FOLDER = Symbol("folder");

// The key of an object, or of a sandbox's folder. Both names come from
// callers, and neither may carry a path of its own.
function key(sandbox, name) {
  if (typeof sandbox !== "string" || !SANDBOX.test(sandbox)) {
    throw new StoreError("invalid_arguments", "the name of the sandbox is not valid");
  }
  if (name === FOLDER) return `store/${sandbox}/`;
  if (typeof name !== "string" || !NAME.test(name)) {
    throw new StoreError(
      "invalid_arguments",
      "a name in the store is 1 to 64 letters, digits, '_', '.' or '-', and starts with a letter, a digit or '_'",
    );
  }
  return `store/${sandbox}/${name}`;
}

/** A number of megabytes from a deployment's variable, as bytes; `fallback` megabytes if it is not one. */
export function megabytes(text, fallback) {
  const n = text === undefined || text === "" ? fallback : Number(text);
  return Number.isFinite(n) && n >= 0 ? Math.floor(n * (1 << 20)) : fallback * (1 << 20);
}

// A whole number of bytes that is not negative, from text or a number.
function count(value, what) {
  const n = typeof value === "number" ? value : /^\d{1,15}$/.test(value ?? "") ? Number(value) : NaN;
  if (!Number.isSafeInteger(n) || n < 0) throw new StoreError("invalid_arguments", `${what} must be a number of bytes`);
  return n;
}

export class Store {
  // `bucket` has the methods of an R2 bucket: put, get, head, list, delete.
  // `maxBytes` is what one sandbox may keep; 0 turns the store off.
  // `gate(sandbox, name, bytes)` admits a put or throws, and gives the
  // function to call when the put has ended: the deployment's, which every
  // writer asks (`Puts` in index.js), or else `admit` here.
  constructor({ bucket, maxBytes, gate }) {
    this.bucket = bucket;
    this.maxBytes = maxBytes;
    this.gate = gate ?? ((sandbox, name, bytes) => this.admit(sandbox, name, bytes));
  }

  on() {
    if (!(this.maxBytes > 0)) throw new StoreError("not_available", "this deployment has no store (STORE_MAX_MB)");
  }

  // The objects of `sandbox`, by name: `{name, bytes, uploaded}`, the time in
  // milliseconds.
  async list(sandbox) {
    this.on();
    const prefix = key(sandbox, FOLDER);
    const found = [];
    let cursor;
    do {
      const page = await this.bucket.list({ prefix, cursor });
      for (const object of page.objects) {
        found.push({
          name: object.key.slice(prefix.length),
          bytes: object.size,
          uploaded: new Date(object.uploaded).getTime(),
        });
      }
      cursor = page.truncated ? page.cursor : undefined;
    } while (cursor);
    return found.sort((a, b) => (a.name < b.name ? -1 : 1));
  }

  // The list, with what it adds up to and the bound.
  async usage(sandbox) {
    const objects = await this.list(sandbox);
    return { objects, used: objects.reduce((n, o) => n + o.bytes, 0), limit: this.maxBytes };
  }

  // Admits a put of `bytes` bytes as `name`, or throws: the bounds are held
  // against what the bucket has and what is on its way there, one put after
  // another (gate.js). A put on its way counts whole, also one that takes
  // the place of an object; one of the same name counts once with this
  // one, as the larger of the two, so that a put whose writer was lost
  // does not stand in the way of the same put again. Returns the function
  // that ends the put.
  // `under`: the put is under way already and is counted without the look.
  async admit(sandbox, name, bytes, under = false) {
    key(sandbox, name);
    return gateOf(key(sandbox, FOLDER)).admit(name, bytes, async (pending) => {
      if (under) return;
      const { objects, used } = await this.usage(sandbox);
      const old = objects.find((o) => o.name === name);
      const names = new Set([...objects.map((o) => o.name), ...pending.map((p) => p.name)]);
      if (!names.has(name) && names.size >= MAX_STORED) {
        throw new StoreError("too_many_stored", `a sandbox keeps at most ${MAX_STORED} objects in its store: delete one first`);
      }
      const others = pending.filter((p) => p.name !== name).reduce((n, p) => n + p.bytes, 0);
      const same = pending.filter((p) => p.name === name).reduce((n, p) => Math.max(n, p.bytes), bytes);
      const after = used + others - (old?.bytes ?? 0) + same;
      if (after > this.maxBytes) {
        throw new StoreError(
          "store_full",
          `the store of a sandbox holds at most ${Math.floor(this.maxBytes / (1 << 20))} MiB; with ${name} it would hold ${after} bytes`,
        );
      }
    });
  }

  // Stores `body`, which is `length` bytes (bytes, or a stream of that
  // length), as `name`, in the place of an object of that name. Refused
  // before anything is written if the sandbox would then keep too much.
  async put(sandbox, name, body, length) {
    const k = key(sandbox, name);
    const bytes = count(length, "the length");
    this.on();
    const ended = await this.gate(sandbox, name, bytes);
    try {
      await this.bucket.put(k, body);
    } finally {
      await ended();
    }
    return { name, bytes };
  }

  // The size of `name`.
  async size(sandbox, name) {
    this.on();
    const head = await this.bucket.head(key(sandbox, name));
    if (!head) throw new StoreError("no_stored", `there is no "${name}" in the store`);
    return head.size;
  }

  // Opens `name` for reading: `{size, offset, length, body}`, where `body` is
  // a stream of the `length` bytes from `offset`, or null if there are none.
  // The range is cut at the end of the object. The numbers are those of the
  // object the body is of: one put in its place between the two requests
  // made here may be shorter.
  async open(sandbox, name, offset = 0, length = undefined) {
    const size = await this.size(sandbox, name);
    const from = Math.min(count(offset, "the offset"), size);
    const wanted = length === undefined ? size - from : Math.min(count(length, "the length"), size - from);
    if (wanted === 0) return { size, offset: from, length: 0, body: null };
    let object;
    try {
      object = await this.bucket.get(key(sandbox, name), { range: { offset: from, length: wanted } });
    } catch (e) {
      // A range that the object put in its place no longer has.
      const now = await this.size(sandbox, name);
      if (from < now) throw e;
      return { size: now, offset: now, length: 0, body: null };
    }
    if (!object) throw new StoreError("no_stored", `there is no "${name}" in the store`);
    const total = object.size ?? size;
    const given = Math.max(0, object.range?.length ?? Math.min(wanted, total - from));
    if (given === 0) {
      await object.body?.cancel();
      return { size: total, offset: Math.min(from, total), length: 0, body: null };
    }
    return { size: total, offset: object.range?.offset ?? from, length: given, body: object.body };
  }

  // The bytes of a range of `name`, for a guest: at most `most` of them.
  async read(sandbox, name, offset, length, most) {
    const size = await this.size(sandbox, name);
    const from = Math.min(count(offset ?? 0, "OFFSET"), size);
    const wanted = length === undefined ? size - from : Math.min(count(length, "LENGTH"), size - from);
    if (wanted > most.bytes) throw new StoreError("too_large", most.message(wanted, size));
    if (wanted === 0) return new Uint8Array(0);
    const object = await this.bucket.get(key(sandbox, name), { range: { offset: from, length: wanted } });
    if (!object) throw new StoreError("no_stored", `there is no "${name}" in the store`);
    return new Uint8Array(await object.arrayBuffer());
  }

  // Deletes `name`.
  async remove(sandbox, name) {
    await this.size(sandbox, name);
    await this.bucket.delete(key(sandbox, name));
    return { name };
  }

  // Deletes everything `sandbox` keeps. Returns how many objects there were.
  // Also for a deployment whose store was turned off after it was used.
  async removeAll(sandbox) {
    const prefix = key(sandbox, FOLDER);
    const keys = [];
    let cursor;
    do {
      const page = await this.bucket.list({ prefix, cursor });
      for (const object of page.objects) keys.push(object.key);
      cursor = page.truncated ? page.cursor : undefined;
    } while (cursor);
    for (let i = 0; i < keys.length; i += 500) await this.bucket.delete(keys.slice(i, i + 500));
    return keys.length;
  }
}

const USAGE =
  "usage: store | store get NAME [OFFSET [LENGTH]] | store size NAME | store rm NAME | store-put NAME < file\n";

/**
 * Carries out `store` and `store-put` for a guest. `state` is the command's:
 * `store` (or null without a bucket), `sandbox` (its name), and `read`, which
 * counts what the command of `exec` has read: `{used, limit}` in bytes.
 * Answers with [exit code, standard output, standard error].
 */
export async function storeCommand(argv, stdin, state) {
  const [command, action, name, ...rest] = argv;
  const { store, sandbox, read } = state;
  if (!store) return [1, "", `${command}: this deployment has no bucket for a store\n`];
  try {
    if (command === "store-put") {
      if (argv.length !== 2) return [2, "", USAGE];
      if (stdin.length > MAX_PUT_BYTES) {
        throw new StoreError("too_large", `store-put takes at most ${MAX_PUT_BYTES >> 20} MiB at a time; this is ${stdin.length} bytes`);
      }
      const done = await store.put(sandbox, action, stdin, stdin.length);
      return [0, "", `store-put: ${done.name}: ${done.bytes} bytes\n`];
    }
    if (argv.length === 1 || (argv.length === 2 && action === "list")) {
      const lines = (await store.list(sandbox)).map((o) => `${o.name}\t${o.bytes}\t${new Date(o.uploaded).toISOString()}\n`);
      return [0, lines.join(""), ""];
    }
    if (action === "size" && argv.length === 3) return [0, `${await store.size(sandbox, name)}\n`, ""];
    if (action === "rm" && argv.length === 3) {
      await store.remove(sandbox, name);
      return [0, "", ""];
    }
    if (action === "get" && argv.length >= 3 && argv.length <= 5) {
      const left = read.limit - read.used;
      const most = {
        bytes: Math.min(MAX_GET_BYTES, left),
        message: (wanted, size) =>
          left < MAX_GET_BYTES && wanted <= MAX_GET_BYTES
            ? `this command has read ${read.used} bytes from the store and may read ${read.limit} (STORE_READ_MB): go on in another command`
            : `${name} is ${size} bytes and one get prints at most ${MAX_GET_BYTES >> 20} MiB: read it in ranges, as store get ${name} 0 ${MAX_GET_BYTES}`,
      };
      const bytes = await store.read(sandbox, name, rest[0], rest[1], most);
      read.used += bytes.length;
      return [0, bytes, ""];
    }
    return [2, "", USAGE];
  } catch (e) {
    // A refusal, or a bucket that cannot be reached: the command fails, the
    // sandbox goes on.
    return [1, "", `${command}: ${e.message}\n`];
  }
}
