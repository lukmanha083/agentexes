import { DurableObject } from "cloudflare:workers";
import module from "./built/ravm_cf.wasm";
import { BAD_STATE, Failed, GIVES, Runtime, STOPPED, TAKES } from "./module";
import { probe } from "./store";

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

/** What an input from outside came to: the result of its export, and
 *  the bytes it gave. */
export interface Given {
  result: number;
  output: Uint8Array;
}

/** How an actor ended (contract 07 §3.6): `how`, and the reason as a
 *  term, empty where there is none. */
export interface Ended {
  how: number;
  reason: Uint8Array;
}

/** The answer to a request. */
export interface Asked extends Ended {
  result: 0;
  /** The serial of the actor that was the request, in decimal. */
  serial: string;
  slices: number;
  ms: number;
  /** What is left of the fuse of a test, if there is one. */
  fuse: number | null;
}

/** A step of a tape, and what it came to. */
export interface Step {
  call: string;
  input?: string;
  now?: number;
  writes?: number;
}
export type Stepped = { result?: number; output?: string; error?: string; reads?: number; commits?: number; given?: string };

interface Waiter<T> {
  resolve(value: T): void;
  reject(error: Error): void;
}

/** The first byte of the record of an actor that began (contract 07 §3.6). */
const BEGAN = 0x01;

/** How long an event runs slices before it ends and leaves the rest to
 *  an alarm: by the clock, which is read after a yield, and by a count
 *  for a clock that should stand still. A slice of 150,000 reductions
 *  is some 2.5 ms, and the limit of an event is 30 s of computing
 *  (`platform.md` §6.2). */
const EVENT_MS = 10_000;
const EVENT_SLICES = 4_000;

export function hex(bytes: Uint8Array): string {
  return [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

function unhex(text: string): Uint8Array {
  return Uint8Array.from(text.match(/../g) ?? [], (pair) => Number.parseInt(pair, 16));
}

function includes<const T extends string>(names: readonly T[], name: string): name is T {
  return (names as readonly string[]).includes(name);
}

/** What a trap of the module, or anything else thrown, is told as. */
function trapped(error: unknown): string {
  return error instanceof Error ? `${error.name}: ${error.message}` : String(error);
}

/** Calls the export `name` of `runtime`: its result, and the bytes of
 *  one that gives bytes. Null if there is no such export. */
function exported(runtime: Runtime, name: string, input: () => Uint8Array, now: number): [number, Uint8Array?] | null {
  if (includes(TAKES, name)) return runtime.takes(name, input());
  if (includes(GIVES, name)) return runtime.gives(name);
  if (name === "advance") return [runtime.advance(now)];
  if (name === "run") return [runtime.run()];
  if (name === "persist") return [runtime.persist()];
  if (name === "next_timer") return [runtime.next_timer()];
  return null;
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
 *  A shard that is activated is run by the pump (`give`, `request`,
 *  `settle`, `alarm`). `call` is one export and nothing else, for a host
 *  that makes every call itself: the two are not for the same shard at
 *  once, since a `take` by hand takes what the pump would have told.
 *  The object does not activate itself yet, and arms no alarm for its
 *  timers: those are the issues after this one. */
export class Shard extends DurableObject<Env> {
  #runtime: Runtime | null = null;
  /** The pump, while it runs. */
  #pumping: Promise<void> | null = null;
  /** How many events wait for something of the shard. */
  #waiting = 0;
  /** Who waits for the next commit, for an actor to end, and for the
   *  shard to have nothing runnable. */
  #committed: Waiter<void>[] = [];
  readonly #asked = new Map<bigint, Waiter<Ended>>();
  #idle: Waiter<void>[] = [];
  /** How many slices the pump has run in this memory. */
  slices = 0;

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
      const called = exported(runtime, name, () => input, now);
      if (called === null) throw new TypeError(`no export ${name}`);
      [result, output = new Uint8Array()] = called;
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
      ended = trapped(error);
    }
    if (ended !== undefined) this.#drop(ended);
    return {
      result,
      output,
      rows_written: store.rows_written - before[0],
      rows_read: store.rows_read - before[1],
      commits: store.commits - before[2],
      ...(ended === undefined ? {} : { ended }),
    };
  }

  /** Starts the pump if it does not run, and gives it. */
  #pump(): Promise<void> {
    this.#pumping ??= this.#slices().finally(() => {
      this.#pumping = null;
    });
    return this.#pumping;
  }

  /** The pump (specification §9.5): shard slices, each with the time
   *  before it, and after each what was committed is told to whoever
   *  waits for it, and other events are let in (`scheduler.wait(0)`).
   *  There is one at a time, and an event that arrives while it runs
   *  gives its input between two slices and waits.
   *
   *  It ends when no actor is runnable. It also ends, and leaves the work
   *  to an alarm armed for now, when no event waits for anything of the
   *  shard, and when it has run for long: the limit on computing counts
   *  one event, and a yield begins no new count (`platform.md` §6.2). */
  async #slices(): Promise<void> {
    const began = Date.now();
    for (let slices = 1; ; slices += 1) {
      const runtime = this.#runtime;
      if (runtime === null) return;
      const store = runtime.store;
      const commits = store.commits;
      let result: number;
      try {
        runtime.advance(Date.now());
        result = runtime.run();
        this.slices += 1;
        // Nothing is runnable, and an input may still be open.
        if (result === 0 && store.commits === commits && this.#committed.length > 0) {
          result = Math.min(runtime.persist(), 0);
        }
        // After the commit, and after `stopped` too: what was committed
        // before may leave (contract 07 §3.6).
        this.#news(runtime);
      } catch (error) {
        // The module trapped: a defect, which is reported.
        this.#drop(trapped(error));
        return;
      }
      if (result < 0 || store.failed !== null) {
        this.#drop(store.failed ?? (result === STOPPED ? "the shard has stopped" : `the shard refused to run: ${result}`));
        return;
      }
      if (store.commits > commits || result === 0) for (const waiter of this.#committed.splice(0)) waiter.resolve();
      if (result === 0) {
        for (const waiter of this.#idle.splice(0)) waiter.resolve();
        return;
      }
      if (this.#waiting === 0 || slices >= EVENT_SLICES || Date.now() - began >= EVENT_MS) {
        try {
          await this.ctx.storage.setAlarm(Date.now());
        } catch (error) {
          this.#drop(error instanceof Error ? error.message : String(error));
        }
        return;
      }
      await scheduler.wait(0);
    }
  }

  /** Takes what left the shard in committed transactions, and tells
   *  whoever waits for an actor that it has ended. */
  #news(runtime: Runtime): void {
    const [, records] = runtime.gives("take");
    const view = new DataView(records.buffer, records.byteOffset, records.byteLength);
    for (let at = 0; at < records.length; ) {
      const serial = view.getBigUint64(at + 1, true);
      if (records[at] === BEGAN) {
        at += 19;
        continue;
      }
      const how = records[at + 9]!;
      at += 10;
      let reason = new Uint8Array();
      if ((how >= 1 && how <= 3) || how === 8) {
        let length = 0;
        for (let shift = 0; ; shift += 7) {
          const byte = records[at]!;
          at += 1;
          length += (byte & 0x7f) * 2 ** shift;
          if (byte < 0x80) break;
        }
        reason = records.slice(at, at + length);
        at += length;
      }
      this.#asked.get(serial)?.resolve({ how, reason });
      this.#asked.delete(serial);
    }
  }

  /** Drops the instance with everything that was not let out, and fails
   *  whoever waits for something of it (contract 07 §6.4). */
  #drop(why: string): void {
    this.#runtime = null;
    const lost = new Failed(why);
    for (const waiter of [...this.#committed.splice(0), ...this.#idle.splice(0), ...this.#asked.values()]) {
      waiter.reject(lost);
    }
    this.#asked.clear();
  }

  /** Waits for `wanted` as an event that the pump runs for. */
  async #wait<T>(wanted: (waiter: Waiter<T>) => void): Promise<T> {
    this.#waiting += 1;
    try {
      const waited = new Promise<T>((resolve, reject) => wanted({ resolve, reject }));
      void this.#pump();
      return await waited;
    } finally {
      this.#waiting -= 1;
    }
  }

  /** An input from outside (contract 07 §3.4), with the time before it.
   *  Null if it was refused, with the answer that says so in `refused`. */
  #input(name: (typeof TAKES)[number], input: Uint8Array, refused: (answer: Given) => void): Uint8Array | null {
    const runtime = this.#runtime;
    if (runtime === null) {
      refused({ result: BAD_STATE, output: new Uint8Array() });
      return null;
    }
    let result: number;
    let output: Uint8Array;
    try {
      runtime.advance(Date.now());
      [result, output] = runtime.takes(name, input);
    } catch (error) {
      this.#drop(trapped(error));
      result = STOPPED;
      output = new Uint8Array();
    }
    if (result === STOPPED || runtime.store.failed !== null) this.#drop(runtime.store.failed ?? "the shard has stopped");
    if (result >= 0) return output;
    refused({ result, output: new Uint8Array() });
    return null;
  }

  /** `spawn`, `send` or `whereis` of a shard that the pump runs. It is
   *  answered when the transaction that holds the input is committed,
   *  and not before: nobody is told of an input that may be lost
   *  (contract 07 §6.2). The gate of the object holds the answer until
   *  that commit is durable (`platform.md` §7.1). */
  async give(name: "spawn" | "send" | "whereis", input: Uint8Array): Promise<Given> {
    let answer: Given | undefined;
    const output = this.#input(name, input, (refused) => (answer = refused));
    if (output === null) return answer!;
    await this.#wait<void>((waiter) => this.#committed.push(waiter));
    return { result: output.length, output };
  }

  /** A request: an actor is spawned from outside (the input of
   *  `ravm_spawn`), and the answer is how it ended, which is told when
   *  the transaction it ended in is committed. With it, how many slices
   *  the shard ran meanwhile and how long that took by the clock. */
  async request(input: Uint8Array): Promise<Given | Asked> {
    let answer: Given | undefined;
    const began = Date.now();
    const slices = this.slices;
    const output = this.#input("spawn", input, (refused) => (answer = refused));
    if (output === null) return answer!;
    // The store of the instance that took the request: the instance may
    // be dropped before the answer is put together.
    const store = this.#runtime?.store;
    const serial = new DataView(output.buffer, output.byteOffset).getBigUint64(0, true);
    const ended = await this.#wait<Ended>((waiter) => this.#asked.set(serial, waiter));
    return {
      result: 0,
      serial: serial.toString(),
      ...ended,
      slices: this.slices - slices,
      ms: Date.now() - began,
      fuse: store?.probe?.fuse ?? null,
    };
  }

  /** Waits until no actor of the shard is runnable: whether it came to
   *  that, or why the instance was dropped first. */
  async settle(): Promise<{ idle: boolean; ended?: string; slices: number; ms: number }> {
    const began = Date.now();
    const slices = this.slices;
    let ended: string | undefined;
    if (this.#runtime !== null) {
      try {
        await this.#wait<void>((waiter) => this.#idle.push(waiter));
      } catch (error) {
        if (!(error instanceof Failed)) throw error;
        ended = error.message;
      }
    }
    return {
      idle: ended === undefined && this.#runtime !== null,
      ...(ended === undefined ? {} : { ended }),
      slices: this.slices - slices,
      ms: Date.now() - began,
    };
  }

  /** The alarm goes on with what an event left runnable. A shard that
   *  lost its memory meanwhile has nobody to activate it here yet. */
  override async alarm(): Promise<void> {
    if (this.#runtime === null) return;
    this.#waiting += 1;
    try {
      await this.#pump();
    } finally {
      this.#waiting -= 1;
    }
  }

  /** For a test: the store of the instance fails once it has taken
   *  `writes` more writes and commits, and with `cut` the object is
   *  ended there instead, or just after the commit that the count ends
   *  at. */
  async fuse(writes: number, cut: boolean): Promise<void> {
    const store = this.#instance().store;
    store.probe ??= probe();
    store.probe.fuse = writes;
    store.probe.cut = cut ? () => this.ctx.abort("cut by a test") : null;
  }

  /** For a test: the steps of a tape (`ravm-wasmtime`'s
   *  `tests/common/mod.rs`) made of an instance of their own, which is
   *  dropped afterwards, and what each came to. The pump does not run
   *  it: the calls are those of the tape and no others. */
  async script(steps: Step[]): Promise<Stepped[]> {
    this.#drop("a script takes the place of the instance");
    const runtime = new Runtime(module, this.ctx.storage);
    const store = runtime.store;
    const tested = (store.probe = probe());
    const all: Stepped[] = [];
    for (const step of steps) {
      const call = step.call;
      let result: number;
      let output: Uint8Array | undefined;
      try {
        if (call === "fuse") {
          tested.fuse = step.writes ?? null;
          all.push({});
          continue;
        }
        if (call === "asked") {
          all.push({ reads: store.reads, commits: store.commits, given: tested.given.toString(16).padStart(16, "0") });
          continue;
        }
        const called = exported(runtime, call, () => unhex(step.input ?? ""), step.now ?? 0);
        if (called === null) throw new TypeError(`no step ${call}`);
        [result, output] = called;
      } catch (error) {
        if (error instanceof TypeError) throw error;
        all.push({ error: trapped(error) });
        break;
      }
      all.push(output === undefined || result < 0 ? { result } : { result, output: hex(output) });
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
    const sha256 = hex(new Uint8Array(await crypto.subtle.digest("SHA-256", all)));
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
    this.#drop("the storage of the shard is deleted");
    await this.ctx.storage.deleteAlarm();
    await this.ctx.storage.deleteAll();
  }
}
