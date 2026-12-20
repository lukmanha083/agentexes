import { DurableObject } from "cloudflare:workers";
import module from "./built/ravm_cf.wasm";
import { BAD_STATE, Failed, GIVES, Runtime, STOPPED, TAKES } from "./module";

/** What a call of the boundary came to, as it is told outside the object. */
export interface Answer {
  /** What the export returned: for one that gives bytes their length, or
   *  the number of the refusal (contract 07 §3.7). */
  result: number;
  /** The bytes it gave. */
  output: Uint8Array;
  /** The rows the database counted as written and read for this call, and
   *  the transactions it committed. */
  rows_written: number;
  rows_read: number;
  commits: number;
  /** Why the instance was dropped by this call, if it was. */
  ended?: string;
}

/** The rows of a store: how many, and the SHA-256 of them. */
export interface Rows {
  count: number;
  sha256: string;
  database_bytes: number;
}

function includes<const T extends string>(names: readonly T[], name: string): name is T {
  return (names as readonly string[]).includes(name);
}

/** One shard in a Durable Object (specification §12.5): the runtime as a
 *  Wasm module over the object's SQLite.
 *
 *  The instance hangs on the object and on nothing that outlives it, so
 *  that an object that ends gives its memory back (`platform.md` §9.1),
 *  and is made when the object first needs it. The memory of an object
 *  is lost when the platform chooses: the store is what counts, and the
 *  next instance recovers from it (contract 06 §7).
 *
 *  This is the adapter's store and commit. What calls it for now is the
 *  door of `index.ts`, one export for a request; the loop that runs a
 *  shard, its alarm and its modules are the issues after this one. */
export class Shard extends DurableObject<Env> {
  #runtime: Runtime | null = null;

  /** The instance, made if there is none. */
  #instance(): Runtime {
    this.#runtime ??= new Runtime(module, this.ctx.storage);
    return this.#runtime;
  }

  /** One export of the module (contract 07 §3). `input` is the bytes of
   *  an export that takes bytes, and `now` the time for `advance`.
   *
   *  An instance that has failed is dropped here, with everything that
   *  was not let out, and the next call makes another: the shard then
   *  recovers when it is activated (contract 07 §6.4). */
  async call(name: string, input: Uint8Array, now: number): Promise<Answer> {
    const runtime = this.#instance();
    const store = runtime.store;
    const before = [store.rows_written, store.rows_read, store.commits] as const;
    let result: number;
    let output: Uint8Array = new Uint8Array();
    let ended: string | undefined;
    try {
      if (includes(TAKES, name)) [result, output] = runtime.takes(name, input);
      else if (includes(GIVES, name)) [result, output] = runtime.gives(name);
      else if (name === "advance") result = runtime.advance(now);
      else if (name === "run") result = runtime.run();
      else if (name === "persist") result = runtime.persist();
      else if (name === "next_timer") result = runtime.next_timer();
      else throw new TypeError(`no export ${name}`);
      // What was committed before the shard stopped may still leave it,
      // and nothing else (contract 07 §3.6).
      // Of `next_timer`, −1 is that there is no timer.
      if (store.failed !== null || (result === STOPPED && name !== "next_timer")) {
        ended = store.failed ?? "the shard has stopped";
        if (name !== "take") [, output] = runtime.gives("take");
      } else if (name === "open" && result < 0 && result !== BAD_STATE) {
        // An activation that failed ends the instance, which had no
        // shard to take anything from (contract 07 §6.4). One that is
        // refused because a shard is open changes nothing.
        ended = "the shard was not opened";
      }
    } catch (error) {
      if (error instanceof TypeError) throw error;
      // The module trapped, or did what the contract does not allow: a
      // defect, which is reported and not hidden.
      result = STOPPED;
      ended = error instanceof Error ? `${error.name}: ${error.message}` : String(error);
    }
    if (ended !== undefined) this.#runtime = null;
    return {
      result,
      output,
      rows_written: store.rows_written - before[0],
      rows_read: store.rows_read - before[1],
      commits: store.commits - before[2],
      ...(ended === undefined ? {} : { ended }),
    };
  }

  /** Shard slices until no actor is runnable, with room for other events
   *  between them (`scheduler.wait(0)`, specification §12.5), `slices` at
   *  most: what all of them cost, and the result of the last. The time
   *  is told first.
   *
   *  An object may be moved to another isolate while this goes on
   *  (`platform.md` §6.4): the event runs on in the old one, whose next
   *  write the database refuses, and ends there. */
  async rest(now: number, slices: number): Promise<Answer & { slices: number }> {
    const all = { ...(await this.call("advance", new Uint8Array(), now)), slices: 0 };
    while (all.result >= 0 && all.ended === undefined && all.slices < slices) {
      const slice = await this.call("run", new Uint8Array(), now);
      all.slices += 1;
      all.result = slice.result;
      all.output = slice.output;
      all.rows_written += slice.rows_written;
      all.rows_read += slice.rows_read;
      all.commits += slice.commits;
      if (slice.ended !== undefined) all.ended = slice.ended;
      if (slice.result !== 1) break;
      await scheduler.wait(0);
    }
    return all;
  }

  /** Runs the checks every store must pass (`ravm_core::conformance`)
   *  against this object's database, in an instance that is dropped
   *  afterwards. The object must be one with nothing in it; the tables
   *  the checks leave are deleted by `clear`. */
  async check(): Promise<{ holds: boolean; said: string; rows_written: number; rows_read: number; commits: number }> {
    const runtime = new Runtime(module, this.ctx.storage);
    const [result, output] = runtime.gives("check_store");
    const { rows_written, rows_read, commits, failed } = runtime.store;
    const said = result < 0 ? `refused: ${result}` : new TextDecoder().decode(output);
    return { holds: result === 0 && failed === null, said: failed ?? said, rows_written, rows_read, commits };
  }

  /** What the store holds: how many rows, and the SHA-256 of them all in
   *  the order of table and key, each as the table, the key and the
   *  value after their lengths in four bytes. The same rows give the
   *  same number in every host (contract 07 §5). */
  async rows(): Promise<Rows> {
    const sql = this.ctx.storage.sql;
    const names = sql
      .exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 't\\_%' ESCAPE '\\'")
      .toArray()
      .map(({ name }) => name)
      .sort();
    const parts: Uint8Array[] = [];
    const encoder = new TextEncoder();
    let count = 0;
    for (const name of names) {
      const table = encoder.encode(name.slice(2));
      for (const row of sql.exec<{ k: ArrayBuffer; v: ArrayBuffer }>(`SELECT k, v FROM "${name}" ORDER BY k`)) {
        count += 1;
        for (const part of [table, new Uint8Array(row.k), new Uint8Array(row.v)]) {
          const length = new Uint8Array(4);
          new DataView(length.buffer).setUint32(0, part.length, true);
          parts.push(length, part);
        }
      }
    }
    const all = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
    let at = 0;
    for (const part of parts) {
      all.set(part, at);
      at += part.length;
    }
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", all));
    const sha256 = [...digest].map((byte) => byte.toString(16).padStart(2, "0")).join("");
    return { count, sha256, database_bytes: sql.databaseSize };
  }

  /** How many bytes the memory of the instance is, or 0 without one. */
  async memory_bytes(): Promise<number> {
    return this.#runtime?.memory_bytes() ?? 0;
  }

  /** Ends the object: its memory is lost, and the next call builds it
   *  again from its store (`platform.md` §9.1). What was written is
   *  waited for first. */
  async end(): Promise<never> {
    await this.ctx.storage.sync();
    this.ctx.abort("ended on request");
    throw new Failed("ended on request");
  }

  /** Deletes everything the object has stored, and drops the instance. */
  async clear(): Promise<void> {
    this.#runtime = null;
    await this.ctx.storage.deleteAlarm();
    await this.ctx.storage.deleteAll();
  }
}
