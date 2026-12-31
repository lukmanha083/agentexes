// Transfers: files handed between a sandbox and something outside it.
//
// A sandbox cannot do everything (contract 01, §8): work that needs sockets,
// threads, a compiler or much memory goes to a Container, which the platform
// starts. The two exchange files here. A transfer is one named object in the
// bucket, under the sandbox's name:
//
//   transfers/<sandbox>/<name>
//
// What is in it is the two sides' business; the convention is a gzip tar
// archive, which a guest makes and unpacks with `tar`. A guest program
// writes and reads transfers with the host command `transfer` (index.js);
// the other side uses the Worker's routes, with the Worker's token:
//
//   tar -cz -C /work project | transfer put project.tgz       in the sandbox
//   GET /<sandbox>/transfer?name=project.tgz                   outside
//   PUT /<sandbox>/transfer?name=result.tgz                    outside
//   transfer get result.tgz | tar -xz -C /work                 in the sandbox
//
// A transfer is not part of a checkpoint and is not deleted with one. It
// stays until it is deleted, and it is paid for while it stays: the number
// and the size are bounded here, and the bucket deletes what is under the
// prefix `transfers/` after 7 days, by a lifecycle rule (worker/wrangler.toml).
//
// This file does no I/O of its own: it is given the bucket, so the tests run
// it under Node (worker/test/transfers.test.mjs).

import { CheckpointError as TransferError } from "./checkpoints.js";
import { gateOf } from "./gate.js";

// Bytes in one transfer: it passes through the object's memory whole.
export const MAX_TRANSFER_BYTES = 16 << 20;
// Transfers one sandbox may hold.
export const MAX_TRANSFERS = 32;

const SANDBOX = /^[\w-]{1,64}$/;
// A file name: letters, digits, `_`, `.`, `-`, not starting with a dot or a
// dash, so that it is neither a path nor an option of a command.
const NAME = /^[A-Za-z0-9_][\w.-]{0,63}$/;

// Asks `key` for a sandbox's folder. A name that is missing is not that: it
// used to be, and a transfer put without a name was stored under the folder.
const FOLDER = Symbol("folder");

function key(sandbox, name) {
  if (typeof sandbox !== "string" || !SANDBOX.test(sandbox)) {
    throw new TransferError("invalid_arguments", "the name of the sandbox is not valid");
  }
  if (name === FOLDER) return `transfers/${sandbox}/`;
  if (typeof name !== "string" || !NAME.test(name)) {
    throw new TransferError(
      "invalid_arguments",
      "the name of a transfer is 1 to 64 letters, digits, '_', '.' or '-', and starts with a letter, a digit or '_'",
    );
  }
  return `transfers/${sandbox}/${name}`;
}

export class Transfers {
  // `bucket` has the methods of an R2 bucket: put, get, head, list, delete.
  // `gate(sandbox, name, bytes)` admits a put or throws, and gives the
  // function to call when the put has ended: the deployment's, which every
  // writer asks (`Puts` in index.js), or else `admit` here.
  constructor({ bucket, gate }) {
    this.bucket = bucket;
    this.gate = gate ?? ((sandbox, name, bytes) => this.admit(sandbox, name, bytes));
  }

  // The transfers of `sandbox`, by name: `{name, bytes, uploaded}`, the time
  // in milliseconds.
  async list(sandbox) {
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

  // Stores `bytes` as the transfer `name`, in the place of one of that name.
  async put(sandbox, name, bytes) {
    const k = key(sandbox, name);
    if (bytes.length > MAX_TRANSFER_BYTES) {
      throw new TransferError(
        "too_large",
        `a transfer holds at most ${MAX_TRANSFER_BYTES >> 20} MiB; this one has ${bytes.length} bytes`,
      );
    }
    const ended = await this.gate(sandbox, name, bytes.length);
    try {
      await this.bucket.put(k, bytes);
    } finally {
      await ended();
    }
    return { name, bytes: bytes.length };
  }

  // Admits a put as `name`, or throws: the number is held against the
  // transfers the bucket has and those on their way there, one put after
  // another (gate.js). Returns the function that ends the put.
  // `under`: the put is under way already and is counted without the look.
  async admit(sandbox, name, bytes, under = false) {
    key(sandbox, name);
    return gateOf(key(sandbox, FOLDER)).admit(name, bytes, async (pending) => {
      if (under) return;
      const names = new Set([...(await this.list(sandbox)).map((t) => t.name), ...pending.map((p) => p.name)]);
      if (!names.has(name) && names.size >= MAX_TRANSFERS) {
        throw new TransferError(
          "too_many_transfers",
          `a sandbox holds at most ${MAX_TRANSFERS} transfers: delete one first`,
        );
      }
    });
  }

  // The bytes of the transfer `name`.
  async get(sandbox, name) {
    const object = await this.bucket.get(key(sandbox, name));
    if (!object) throw new TransferError("no_transfer", `there is no transfer "${name}"`);
    return new Uint8Array(await object.arrayBuffer());
  }

  // Deletes every transfer of `sandbox`. Returns how many there were.
  async removeAll(sandbox) {
    const prefix = key(sandbox, FOLDER);
    const keys = (await this.list(sandbox)).map((t) => prefix + t.name);
    for (let i = 0; i < keys.length; i += 500) await this.bucket.delete(keys.slice(i, i + 500));
    return keys.length;
  }

  // Deletes the transfer `name`.
  async remove(sandbox, name) {
    const k = key(sandbox, name);
    if (!(await this.bucket.head(k))) {
      throw new TransferError("no_transfer", `there is no transfer "${name}"`);
    }
    await this.bucket.delete(k);
    return { name };
  }
}
