import { DurableObject } from "cloudflare:workers";
import module from "./built/ravm_cf.wasm";
import { BAD_INPUT, BAD_MODULE, BAD_STATE, Failed, GIVES, Runtime, STOPPED, TAKES } from "./module";
import { probe } from "./store";

/** The most a module file is (contract 03 §4: 1 MiB). */
export const MODULE_BYTES = 1 << 20;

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
  /** The mark of the memory that answered: another mark is another
   *  life of the object. */
  memory: string;
}

/** What an alarm found and did, for a test to read. */
export interface Rung {
  /** The time when it fired. */
  fired: number;
  /** Whether it had to activate the shard, which was not in memory. */
  activated: boolean;
  /** The first timeout of the shard before it was told the time, −1
   *  for none; null if there was no shard to ask. */
  due: number | null;
  /** How many slices it ran, and how many actors ended in them. */
  slices: number;
  ended: number;
  /** What the alarm was armed for afterwards, or null for none. */
  armed: number | null;
  /** Why it failed, if it did. */
  failed?: string;
  /** Whether it ended the object to give its memory back. */
  restarted?: boolean;
}

/** A step of a tape, and what it came to. */
export interface Step {
  call: string;
  input?: string;
  now?: number;
  writes?: number;
  /** Of a measurement: the step of the setup whose output comes before
   *  the input, and that the step is made at every so many rounds only,
   *  and at the last. */
  from?: number;
  every?: number;
}

/** What a measurement found (`Shard.measure`). */
export interface Measured {
  /** What each step of the setup came to. */
  setup: Stepped[];
  /** The rounds that were made whole, and the step and the result of a
   *  refusal that ended them, or what the module said when it trapped. */
  rounds: number;
  refused?: { step: number; result: number };
  error?: string;
  /** What the rounds asked of the store. */
  rows_written: number;
  rows_read: number;
  commits: number;
  /** The shard afterwards (contract 07 §3.5), or null without one. */
  actors: number | null;
  in_memory: number | null;
  held: number | null;
  /** The memory of the instance and the size of the database, in bytes;
   *  and the rows of the shard with the bytes of their keys and values. */
  memory_bytes: number;
  database_bytes: number;
  stored_rows: number;
  stored_bytes: number;
}
export type Stepped = { result?: number; output?: string; error?: string; reads?: number; commits?: number; given?: string; count?: number; sha256?: string };

interface Waiter<T> {
  resolve(value: T): void;
  reject(error: Error): void;
}

/** The first byte of the record of an actor that began (contract 07 §3.6). */
const BEGAN = 0x01;
/** The tag of the record of a batch that was applied (contract 08
 *  §10.2): the pump carries no channel yet, and passes it over. */
const APPLIED = 0x03;

/** How long an event runs slices before it ends and leaves the rest to
 *  an alarm: by the clock, which is read after a yield, and by a count
 *  for a clock that should stand still. A slice of 150,000 reductions
 *  is some 2.5 ms, and the limit of an event is 30 s of computing
 *  (`platform.md` §6.2). */
const EVENT_MS = 10_000;
const EVENT_SLICES = 4_000;

/** A timeout that is no further off than this is waited for by the pump
 *  of a shard that is in memory: an alarm for a time that near comes
 *  some 10 ms late (`platform.md` §6.3). The alarm is armed all the
 *  same, for a shard that loses its memory meanwhile. */
const NEAR_MS = 15;

/** The table of the host's own (contract 07 §6.3) that holds what the
 *  shard was activated with: row 0 the input of `ravm_open`, and the
 *  module files after it in the order they were loaded. It is what an
 *  object activates itself from in a later life, until its modules come
 *  from elsewhere (issue #131). */
const ACTIVATION = "h_activation";

/** When an object ends itself to give its Wasm memory back, which never
 *  shrinks (specification §7.6): when the memory is more than `floor`
 *  bytes and more than `ratio` times what the shard held when it was
 *  opened and what its actors hold now. A first mark, which M9 may set
 *  otherwise. */
/** The key in R2 of the module whose identity is `identity`, in hex
 *  (contract 03 §3). */
export const moduleKey = (identity: string): string => `modules/${identity}`;

/** What asking a shard for a module gave: the result of `ravm_load`,
 *  whether the instance had it, and why R2 gave none. */
export interface Fetched {
  result: number;
  cached?: boolean;
  error?: "absent" | "hash_mismatch";
}

export interface Mark {
  floor: number;
  ratio: number;
}
const MARK: Mark = { floor: 32 << 20, ratio: 2 };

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
  if (name === "batch") {
    // The peer as the input: an index of 32 bits, little-endian.
    const peer = input();
    if (peer.length !== 4) return [BAD_INPUT];
    return runtime.batch(new DataView(peer.buffer, peer.byteOffset, 4).getUint32(0, true));
  }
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
 *  The pump arms the one alarm of the object for the first timeout of
 *  the shard, and an object that lost its memory activates itself from
 *  what a caller last activated it with (`call`, with `load` and
 *  `open`): where its modules come from otherwise is issue #131. */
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
  /** How many slices the pump has run in this memory, and how many
   *  actors it was told had ended. */
  slices = 0;
  ended = 0;
  /** The module files this instance was given by `call`, for the
   *  activation that is kept when it is opened. */
  #given: Uint8Array[] = [];
  /** Whether the instance in memory has opened its shard: one that a
   *  test or a caller made has not until its `open`. */
  #opened = false;
  /** What the alarm is armed for, null for none; not known at first. */
  #armed: number | null | undefined = undefined;
  /** Ends the wait of a pump that waits for a timeout that is near. */
  #wake: (() => void) | null = null;
  /** The last alarms of this memory, for a test. */
  readonly #rung: Rung[] = [];
  /** The size of the memory when the shard was opened in it. */
  #base = 0;
  /** Memory a test had the object take, to be reset with it. */
  readonly #ballast: Uint8Array[] = [];
  /** The identities of the modules the instance has, in hex. */
  #loaded = new Set<string>();
  /** When the object ends itself, and whether it is to. */
  #mark: Mark = MARK;
  #restart = false;
  /** The mark of this memory. */
  readonly memory = crypto.randomUUID();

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
      // What the shard is opened with is kept in the commit of its
      // activation, for the lives after this one.
      if (name === "open") {
        const modules = this.#given;
        store.beside = () => this.#keep(input, modules);
      }
      const called = exported(runtime, name, () => input, now);
      if (called === null) throw new TypeError(`no export ${name}`);
      [result, output = new Uint8Array()] = called;
      if (name === "load" && result >= 0) {
        // A module given to the shard that runs is kept with what it is
        // activated with, in this event: every later life loads it
        // before its opening (contract 07 §3.1). A write that fails
        // drops the instance below, and what it had with it.
        if (this.#opened) {
          this.ctx.storage.sql.exec(`INSERT INTO ${ACTIVATION} (n, bytes) VALUES ((SELECT MAX(n) + 1 FROM ${ACTIVATION}), ?1)`, input);
        } else this.#given.push(input);
        this.#loaded.add(hex(output));
      }
      if (name === "open" && result >= 0) {
        this.#opened = true;
        this.#base = runtime.memory_bytes();
      }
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
    store.beside = null;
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

  /** Writes down what the shard is activated with, in the transaction
   *  it is called in. */
  #keep(open: Uint8Array, modules: Uint8Array[]): void {
    const sql = this.ctx.storage.sql;
    sql.exec(`CREATE TABLE IF NOT EXISTS ${ACTIVATION} (n INTEGER PRIMARY KEY, bytes BLOB NOT NULL)`);
    sql.exec(`DELETE FROM ${ACTIVATION}`);
    for (const [n, bytes] of [open, ...modules].entries()) {
      sql.exec(`INSERT INTO ${ACTIVATION} (n, bytes) VALUES (?1, ?2)`, n, bytes);
    }
  }

  /** Activates the shard if it is not in memory, from what it was last
   *  activated with: whether there is a shard now. An object that was
   *  never activated has none. An activation that fails drops the
   *  instance and throws (contract 07 §6.4). */
  #activate(): boolean {
    if (this.#runtime !== null && this.#opened) return true;
    const sql = this.ctx.storage.sql;
    if (sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", ACTIVATION).toArray().length === 0) {
      return this.#runtime !== null;
    }
    // An instance that was made and never opened gives way to the shard,
    // unless a host is loading modules into it to open it itself: then
    // the event fails, and is not run over another activation.
    if (this.#runtime !== null) {
      if (this.#given.length > 0) throw new Failed("a host is activating the shard");
      this.#drop("an instance that was not opened gives way to the shard");
    }
    const [open, ...modules] = sql
      .exec<{ bytes: ArrayBuffer }>(`SELECT bytes FROM ${ACTIVATION} ORDER BY n`)
      .toArray()
      .map(({ bytes }) => new Uint8Array(bytes));
    if (open === undefined) return false;
    let why: string | null = null;
    try {
      const runtime = new Runtime(module, this.ctx.storage);
      this.#runtime = runtime;
      for (const file of modules) {
        const [result, identity] = runtime.takes("load", file);
        if (result < 0) why ??= `a module was refused: ${result}`;
        else this.#loaded.add(hex(identity));
      }
      if (why === null) {
        const [result] = runtime.takes("open", open);
        if (result < 0) why = runtime.store.failed ?? `the shard was not opened: ${result}`;
        else {
          this.#opened = true;
          this.#base = runtime.memory_bytes();
        }
      }
    } catch (error) {
      why = trapped(error);
    }
    if (why !== null) {
      this.#drop(why);
      throw new Failed(why);
    }
    return true;
  }

  /** Whether `bytes` is a module the runtime takes, as `ravm_load`
   *  says before an opening, which reads and writes nothing: its result,
   *  and its identity in hex. */
  async validate(bytes: Uint8Array): Promise<{ result: number; identity: string | null }> {
    const [result, identity] = new Runtime(module, this.ctx.storage).takes("load", bytes);
    return { result, identity: result >= 0 ? hex(identity) : null };
  }

  /** Gives the shard the module of `identity`, in hex, from R2
   *  (specification §11): to the shard that runs, activated first if it
   *  is not in memory, or to the instance a host opens, or to a new one
   *  that a host is to open. Nothing in the shard waits for it: the host
   *  asks for a module before it gives what needs it. One the instance
   *  has is not read again; one that is loaded into a shard that runs
   *  is kept with what the shard is activated with, in the same event,
   *  so that every later life loads it before its opening. */
  async module(identity: string): Promise<Fetched> {
    if (!this.#activate() && this.#runtime === null) this.#instance();
    if (this.#loaded.has(identity)) return { result: 32, cached: true };
    const object = await this.env.MODULES.get(moduleKey(identity));
    if (object === null) return { result: BAD_MODULE, error: "absent" };
    // No module is larger (contract 03 §4): what is cannot be the module
    // of its identity, and is not read.
    if (object.size > MODULE_BYTES) return { result: BAD_MODULE, error: "hash_mismatch" };
    const bytes = new Uint8Array(await object.arrayBuffer());
    // The bytes are the module of that identity, or none (contract 03 §3).
    if (hex(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))) !== identity) {
      return { result: BAD_MODULE, error: "hash_mismatch" };
    }
    // The instance may have changed while R2 was read.
    if (!this.#activate() && this.#runtime === null) this.#instance();
    if (this.#loaded.has(identity)) return { result: 32, cached: true };
    const { result } = await this.call("load", bytes, 0);
    return { result, cached: false };
  }

  /** Arms the one alarm of the object for `at`, or disarms it with
   *  null; nothing is written for an alarm that is armed for that
   *  already. A new arming replaces the old (`platform.md` §6.3). */
  async #arm(at: number | null): Promise<void> {
    if (at === this.#armed) return;
    this.#armed = at;
    try {
      if (at === null) await this.ctx.storage.deleteAlarm();
      else await this.ctx.storage.setAlarm(at);
    } catch (error) {
      this.#armed = undefined;
      this.#drop(error instanceof Error ? error.message : String(error));
    }
  }

  /** Whether the memory of the instance is past the mark. */
  #grown(runtime: Runtime): boolean {
    const memory = runtime.memory_bytes();
    const held = runtime.held();
    return held !== null && memory > this.#mark.floor && memory > this.#mark.ratio * (this.#base + held);
  }

  /** Whether nothing waits for the shard or for the object: no event,
   *  no commit, no actor's end and no pump. */
  #quiet(): boolean {
    return (
      this.#waiting === 0 &&
      this.#pumping === null &&
      this.#committed.length === 0 &&
      this.#idle.length === 0 &&
      this.#asked.size === 0
    );
  }

  /** Starts the pump if it does not run, and gives it. A pump that
   *  waits for a timeout goes on at once. */
  #pump(): Promise<void> {
    this.#wake?.();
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
    /** The timeout that was last waited for here. */
    let waited = -1;
    for (let slices = 1; ; slices += 1) {
      const runtime = this.#runtime;
      if (runtime === null) return;
      const store = runtime.store;
      const commits = store.commits;
      let result: number;
      let timer = -1;
      try {
        runtime.advance(Date.now());
        result = runtime.run();
        this.slices += 1;
        // Nothing is runnable, and an input may still be open.
        if (result === 0 && store.commits === commits && this.#committed.length > 0) {
          result = Math.min(runtime.persist(), 0);
        }
        if (result === 0) timer = runtime.next_timer();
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
      const committed = store.commits > commits;
      // The alarm is armed before anybody is told of a commit, so that
      // it outlives an object that ends right after the answer
      // (contract 07 §6.2): for the first timeout, in memory or in
      // `due`, and none without one, when nothing is runnable; for now
      // when something is, so that a later life goes on with it
      // (specification §9.5). An alarm due by now is enough for that.
      let arming: Promise<void> | null = null;
      if (result === 0) arming = this.#arm(timer < 0 ? null : timer);
      else if (committed && !(this.#armed != null && this.#armed <= Date.now())) arming = this.#arm(Date.now());
      if (committed || result === 0) for (const waiter of this.#committed.splice(0)) waiter.resolve();
      if (result === 0) {
        for (const waiter of this.#idle.splice(0)) waiter.resolve();
        await arming;
        if (this.#runtime !== runtime) return;
        // A memory that has grown far past what is alive is given back:
        // the alarm ends the object when nothing waits for it, and one
        // that found something waiting is armed again here. Not while a
        // request waits for its actor, which may be for long: the alarm
        // stays armed for the shard's timers, and the idle pump after
        // the request has ended arms it for now.
        if (this.#grown(runtime) && this.#asked.size === 0) {
          this.#restart = true;
          await this.#arm(Date.now());
          return;
        }
        // A timeout that is near is waited for here, once: one that is
        // still the first after the shard was told its time is left to
        // the alarm. A wait that something else ended first is not
        // counted, and none is begun past the bounds of the event: the
        // alarm is armed for it.
        const wait = timer - Date.now();
        if (timer < 0 || timer === waited || wait > NEAR_MS) return;
        if (slices >= EVENT_SLICES || Date.now() - began >= EVENT_MS) return;
        const woken = await Promise.race([
          scheduler.wait(Math.max(wait, 0)).then(() => false),
          new Promise<boolean>((wake) => (this.#wake = () => wake(true))),
        ]);
        this.#wake = null;
        if (!woken) waited = timer;
        continue;
      }
      if (this.#waiting === 0 || slices >= EVENT_SLICES || Date.now() - began >= EVENT_MS) {
        await this.#arm(Date.now());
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
      if (records[at] === APPLIED) {
        // The tag, the peer, and two numbers that end at a byte below 0x80.
        at += 5;
        for (let numbers = 0; numbers < 2 && at < records.length; at += 1) if (records[at]! < 0x80) numbers += 1;
        continue;
      }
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
      this.ended += 1;
      this.#asked.get(serial)?.resolve({ how, reason });
      this.#asked.delete(serial);
    }
  }

  /** Drops the instance with everything that was not let out, and fails
   *  whoever waits for something of it (contract 07 §6.4). */
  #drop(why: string): void {
    this.#runtime = null;
    this.#opened = false;
    this.#given = [];
    this.#loaded.clear();
    this.#wake?.();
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
    const runtime = this.#activate() ? this.#runtime : null;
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
  async give(name: "spawn" | "send" | "whereis", input: Uint8Array, end = false): Promise<Given> {
    let answer: Given | undefined;
    const output = this.#input(name, input, (refused) => (answer = refused));
    if (output === null) return answer!;
    await this.#wait<void>((waiter) => this.#committed.push(waiter));
    // For a test: the object is ended as soon as the input is
    // committed, with what was written waited for.
    if (end) {
      this.#drop("ended by a test");
      await this.ctx.storage.sync();
      this.ctx.abort("ended by a test");
    }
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
      memory: this.memory,
    };
  }

  /** Waits until no actor of the shard is runnable: whether it came to
   *  that, or why the instance was dropped first. */
  async settle(): Promise<{ idle: boolean; ended?: string; slices: number; ms: number }> {
    const began = Date.now();
    const slices = this.slices;
    let ended: string | undefined;
    try {
      if (this.#activate()) await this.#wait<void>((waiter) => this.#idle.push(waiter));
    } catch (error) {
      if (!(error instanceof Failed)) throw error;
      ended = error.message;
    }
    return {
      idle: ended === undefined && this.#runtime !== null,
      ...(ended === undefined ? {} : { ended }),
      slices: this.slices - slices,
      ms: Date.now() - began,
    };
  }

  /** The alarm (specification §9.5, §9.6): it activates a shard that
   *  is not in memory, and the pump tells it the time, which fires the
   *  timeouts that are due, and goes on with what an event left
   *  runnable. An alarm carries no time. One that finds nothing due
   *  and nothing runnable does nothing else, and arms none.
   *
   *  It fails if the shard cannot be activated, or is dropped before the
   *  alarm is through, and the platform then rings it again. */
  override async alarm(): Promise<void> {
    this.#armed = null;
    const rung: Rung = { fired: Date.now(), activated: this.#runtime === null, due: null, slices: 0, ended: 0, armed: null };
    this.#rung.push(rung);
    if (this.#rung.length > 64) this.#rung.shift();
    // The object ends itself to give its memory back, at its last
    // commit, which every answer it gave waited for (specification
    // §7.6). The alarm is armed again first: the next life activates
    // the shard from its store, and arms it for the shard's timers.
    // What was found when the alarm was armed may not hold any more: the
    // memory is held against the mark again here.
    const restart = this.#restart && this.#runtime !== null && this.#opened && this.#grown(this.#runtime);
    this.#restart = false;
    if (restart && this.#quiet()) {
      rung.restarted = true;
      this.#drop("the object ends itself to give its memory back");
      await this.ctx.storage.setAlarm(Date.now());
      await this.ctx.storage.sync();
      this.ctx.abort("the object ends itself to give its memory back");
      return;
    }
    const { slices, ended } = this;
    try {
      if (!this.#activate()) return;
      const runtime = this.#runtime!;
      rung.due = runtime.next_timer();
      this.#waiting += 1;
      try {
        await this.#pump();
      } finally {
        this.#waiting -= 1;
      }
      // A shard that was dropped meanwhile left what was due undone:
      // the alarm fails, and the platform rings it again.
      if (this.#runtime !== runtime) throw new Failed("the shard was dropped while the alarm ran");
    } catch (error) {
      rung.failed = trapped(error);
      throw error;
    } finally {
      rung.slices = this.slices - slices;
      rung.ended = this.ended - ended;
      rung.armed = this.#armed ?? null;
    }
  }

  /** For a test: the alarms of this memory, what the object says is
   *  armed, and whether a shard is in memory. It asks nothing of the
   *  shard. */
  async watch(): Promise<{
    memory: string;
    version: string;
    now: number;
    open: boolean;
    armed: number | null;
    rung: Rung[];
    memory_bytes: number;
    base: number;
    held: number | null;
    restart: boolean;
  }> {
    const runtime = this.#opened ? this.#runtime : null;
    return {
      memory: this.memory,
      version: this.env.VERSION.id,
      now: Date.now(),
      open: this.#runtime !== null,
      armed: await this.ctx.storage.getAlarm(),
      rung: this.#rung,
      memory_bytes: this.#runtime?.memory_bytes() ?? 0,
      base: this.#base,
      held: runtime?.held() ?? null,
      restart: this.#restart,
    };
  }

  /** For a test: takes `mib` MiB of memory, eight at a time with a wait
   *  after each, and holds them: past its limit the platform resets the
   *  isolate with all that is in it, which it looks at when an event
   *  waits (`platform.md` §8.2). Answers only if it was let have them. */
  async bloat(mib: number): Promise<{ held_mib: number }> {
    for (let held = 0; held < mib; held += 8) {
      this.#ballast.push(new Uint8Array(Math.min(8, mib - held) << 20).fill(1));
      await scheduler.wait(20);
    }
    return { held_mib: this.#ballast.reduce((all, part) => all + part.length, 0) >> 20 };
  }

  /** For a test: when the object ends itself to give its memory back. */
  async mark(mark: Mark): Promise<void> {
    this.#mark = mark;
  }

  /** For a test: arms the alarm for `ms` from now, whatever the shard
   *  has due. */
  async ring(ms: number): Promise<void> {
    await this.#arm(Date.now() + ms);
  }

  /** For a test: the store of the instance fails once it has taken
   *  `writes` more writes and commits, and with `cut` the object is
   *  ended there instead, or just after the commit that the count ends
   *  at. */
  async fuse(writes: number, cut: boolean): Promise<void> {
    this.#activate();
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
        if (call === "rows") {
          const { count, sha256 } = await this.rows();
          all.push({ count, sha256 });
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

  /** For a measurement: the steps of `setup` made once, of an instance
   *  of their own as a script's are, and then those of `round` as often
   *  as `rounds` says, or until one is refused. A step `settle` runs the
   *  shard until nothing is runnable, and takes what left it. What the rounds wrote is waited
   *  for before the answer. The object's clock stands still while it
   *  computes (`platform.md` §3), so the time is the caller's to take:
   *  the same call with no rounds is what the rest took. The rows are
   *  counted only if `stored` says so: that reads them all. */
  async measure(setup: Step[], round: Step[], rounds: number, stored: boolean): Promise<Measured> {
    this.#drop("a measurement takes the place of the instance");
    const runtime = new Runtime(module, this.ctx.storage);
    const store = runtime.store;
    const outputs: Uint8Array[] = [];
    const step = ({ call, now = 0 }: Step, bytes: Uint8Array): [number, Uint8Array?] => {
      if (call === "settle") {
        // What left the shard is taken after every slice, as the pump
        // takes it: it would stay in the memory that is measured.
        let result: number;
        do {
          result = runtime.run();
          runtime.gives("take");
        } while (result === 1);
        return [result];
      }
      const called = exported(runtime, call, () => bytes, now);
      if (called === null) throw new TypeError(`no step ${call}`);
      return called;
    };
    const input = ({ input = "", from }: Step): Uint8Array => {
      const bytes = unhex(input);
      if (from === undefined) return bytes;
      const before = outputs[from];
      if (before === undefined) throw new TypeError(`no step ${from} before this one`);
      const all = new Uint8Array(before.length + bytes.length);
      all.set(before);
      all.set(bytes, before.length);
      return all;
    };
    const measured: Measured = {
      setup: [],
      rounds: 0,
      rows_written: 0,
      rows_read: 0,
      commits: 0,
      actors: null,
      in_memory: null,
      held: null,
      memory_bytes: 0,
      database_bytes: 0,
      stored_rows: 0,
      stored_bytes: 0,
    };
    try {
      for (const one of setup) {
        const [result, output] = step(one, input(one));
        outputs.push(output ?? new Uint8Array());
        measured.setup.push(output === undefined || result < 0 ? { result } : { result, output: hex(output) });
      }
      const inputs = round.map(input);
      const [written, read, commits] = [store.rows_written, store.rows_read, store.commits];
      rounds: for (let at = 0; at < rounds; at += 1) {
        for (const [nth, one] of round.entries()) {
          if (one.every !== undefined && (at + 1) % one.every !== 0 && at + 1 !== rounds) continue;
          const [result] = step(one, inputs[nth]!);
          if (result < 0) {
            measured.refused = { step: nth, result };
            break rounds;
          }
        }
        measured.rounds += 1;
      }
      measured.rows_written = store.rows_written - written;
      measured.rows_read = store.rows_read - read;
      measured.commits = store.commits - commits;
      Object.assign(measured, runtime.counted() ?? {});
    } catch (error) {
      if (error instanceof TypeError) throw error;
      measured.error = trapped(error);
    }
    if (store.failed !== null) measured.error ??= store.failed;
    await this.ctx.storage.sync();
    measured.memory_bytes = runtime.memory_bytes();
    const sql = this.ctx.storage.sql;
    measured.database_bytes = sql.databaseSize;
    if (!stored) return measured;
    for (const { name } of sql.exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 't\\_%' ESCAPE '\\'").toArray()) {
      const { rows, bytes } = sql.exec<{ rows: number; bytes: number | null }>(`SELECT COUNT(*) AS rows, SUM(LENGTH(k) + LENGTH(v)) AS bytes FROM "${name}"`).one();
      measured.stored_rows += rows;
      measured.stored_bytes += bytes ?? 0;
    }
    return measured;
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
    this.#ballast.length = 0;
    this.#armed = null;
    await this.ctx.storage.deleteAlarm();
    await this.ctx.storage.deleteAll();
  }
}
