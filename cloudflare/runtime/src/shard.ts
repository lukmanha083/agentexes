import { DurableObject } from "cloudflare:workers";
import module from "./built/ravm_cf.wasm";
import { BUILD } from "./built/build";
import { BAD_BATCH, BAD_INPUT, BAD_MODULE, BAD_RELEASE, BAD_STATE, BUSY, Failed, GIVES, Runtime, STOPPED, TAKES } from "./module";
import { traced, tracingOf, type Traced } from "./trace";
import { type Bound, type Call, ONCE, type Resource, countedAs, failed, keyOf, make, refused, requested, resources as resourcesOf } from "./calls";
import { Holder } from "./share";
import { deployed, heard, NAMESPACE, releaseOf, told } from "./registry";
import { encode } from "./terms";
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
  /** The shard is overloaded (contract 10 §3.4): said to the gateway
   *  with what it asked. */
  busy?: true;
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
  /** The shard is overloaded (contract 10 §3.4). */
  busy?: true;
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
 *  §10.2): the answer to its sender. */
const APPLIED = 0x03;
/** The tags of the records of a request to make, and of one that is no
 *  longer wanted (contract 09 §9.3). */
const REQUESTED = 0x04;
const UNWANTED = 0x05;
/** The record of a module an actor waits for (contract 07 §3.10): its
 *  identity. */
const WANTED = 0x06;

/** How long a call that carries a batch may take before it is given up
 *  and made again (contract 08 §11.1). */
const CALL_MS = 30_000;
/** How many requests of actors the object makes at once: what the
 *  platform lets an event hold open of connections (six), so that none
 *  waits behind another without being seen to. The others wait here,
 *  and their time runs (contract 09 §6). */
const REQUESTS_AT_ONCE = 6;
/** How long after a request was begun the alarm brings back an object
 *  that ended with it under way. */
const REQUEST_ALARM_MS = 2_000;
/** How long `slow` holds a request back, for a test. */
const SLOW_MS = 400;
/** How long a batch is held for one that is not yet applied, before
 *  its caller is told to come again (contract 08 §11.2). */
const HOLD_MS = 5_000;
/** How long a channel waits after a call that failed or was refused:
 *  this long after the first, twice as long after each more, and at
 *  most the second. A wait shorter than the third is not worth an
 *  alarm of its own: the one that was armed for the call is near. */
const AGAIN_MS = 50;
const AGAIN_MOST_MS = 30_000;
const AGAIN_ALARM_MS = 1_000;

/** The table of the host's own that says which object is which shard
 *  of the namespace: the index of a shard, and the name of its object.
 *  A channel finds its stub by it (specification §10.2). */
const PEERS = "h_peers";

/** What a call that carries a batch is answered with: the result of
 *  `ravm_deliver`, and for a batch that was taken the mark of the
 *  channel, as two numbers in decimal (contract 08 §6.5). */
export interface Delivered {
  result: number;
  incarnation?: string;
  number?: string;
}

/** What a test has a channel do with its next calls (`Shard.network`):
 *  `lose` the call is not made, `forget` its answer is dropped, `twice`
 *  it is made twice, `late` its batch is given once more after the next
 *  that is taken, and `hold` no call is made until the object ends. */
export type Fault = "lose" | "forget" | "twice" | "late" | "hold" | "cut";
export const FAULTS: readonly Fault[] = ["lose", "forget", "twice", "late", "hold", "cut"];

/** A channel to another shard, as its host has it (contract 08 §11.1). */
interface Channel {
  /** Whether a call of it is under way, or waited for. */
  busy: boolean;
  /** The one stub everything of it goes through, until it breaks. */
  stub: DurableObjectStub<Shard> | null;
  /** How many calls failed or were refused since the last that was
   *  answered. */
  failures: number;
  /** When the first of those calls was made: since when the other shard
   *  has not taken a batch, as this memory knows it. A life after an
   *  eviction counts from its own first call, and a shard that refuses
   *  (`busy`, not open) counts as one that is not reached. */
  since?: number;
  /** For a test: a batch that is given once more, late. */
  late?: Uint8Array;
}

/** What a test has the object do to the requests of its actors, each
 *  to the next request that comes to its step: `fail` answers without
 *  the service, `slow` waits before it, `twice` gives the result a
 *  second time, and the others end the object: when the request was
 *  taken, when it was marked begun, when the service has answered, when
 *  the result was given and not committed, and when it was. */
export type Mishap = "fail" | "slow" | "twice" | "end-taken" | "end-begun" | "end-made" | "end-given" | "end-answered";
export const MISHAPS: readonly Mishap[] = ["fail", "slow", "twice", "end-taken", "end-begun", "end-made", "end-given", "end-answered"];

/** What this memory did with the requests of its actors, for a test. */
export interface Made {
  /** Requests that were taken, those marked begun, those a service was
   *  asked, and results that were given and delivered. */
  taken: number;
  begun: number;
  asked: number;
  answered: number;
  /** Results nobody wanted any more, and requests that were dropped
   *  before they were made. */
  late: number;
  /** Answered for a quota, or since its counter was not reached, and not made (contract 10 §2.4). */
  over: number;
  unwanted: number;
  /** The most that were under way at once, and that waited for it. */
  most: number;
  waited: number;
}

/** What the channels of this memory did, for a test to read. */
export interface Carried {
  /** Calls that were made, those that failed, those that were refused,
   *  and answers that were given to the shard. */
  calls: number;
  failed: number;
  refused: number;
  answered: number;
  /** The bytes of the batches that were answered. */
  bytes: number;
  /** Batches of other shards that were taken, and those refused. */
  taken: number;
  turned_away: number;
}

/** A number of a mark as an answer has it. */
const DIGITS = /^[0-9]{1,20}$/;

/** A `uleb` at `at` of `bytes`: its value, and where the next thing is.
 *  Ten bytes of it at most are read, which a `u64` takes: the bytes may
 *  be anyone's. */
function uleb(bytes: Uint8Array, at: number): [bigint, number] {
  let value = 0n;
  for (let shift = 0n; at < bytes.length && shift < 70n; shift += 7n) {
    const byte = bytes[at]!;
    at += 1;
    value |= BigInt(byte & 0x7f) << shift;
    if (byte < 0x80) break;
  }
  return [value, at];
}

/** The input of an opening (contract 07 §3.2) with the parameter
 *  `level` as given, and without it for the first level: what a build
 *  before the levels takes. */
function leveled(open: Uint8Array, level: number): Uint8Array {
  const LEVEL_ID = 18;
  const [count, first] = uleb(open, 12);
  let at = first;
  const pairs: number[][] = [];
  let read = 0n;
  for (; read < count && at < open.length; read += 1n) {
    const next = uleb(open, at + 1)[1];
    if (open[at] !== LEVEL_ID) pairs.push([...open.subarray(at, next)]);
    at = next;
  }
  // What is no opening is the module's to refuse, as it is: one that is
  // cut short, or that has bytes after its last parameter.
  if (open.length < 13 || read < count || at !== open.length) return open;
  // In its place: before the first parameter after it.
  if (level > 1) {
    const after = pairs.findIndex(([id]) => id! > LEVEL_ID);
    pairs.splice(after < 0 ? pairs.length : after, 0, [LEVEL_ID, ...ulebOf(BigInt(level))]);
  }
  return Uint8Array.from([...open.subarray(0, 12), ...ulebOf(BigInt(pairs.length)), ...pairs.flat()]);
}

/** `n` as a `uleb`. */
function ulebOf(n: bigint): number[] {
  const out: number[] = [];
  do {
    let group = Number(n & 0x7fn);
    n >>= 7n;
    if (n > 0n) group |= 0x80;
    out.push(group);
  } while (n > 0n);
  return out;
}

/** `promise`, or a failure if it does not come within `ms`. */
async function within<T>(promise: Promise<T>, ms: number): Promise<T> {
  const late = Symbol("late");
  const first = await before(promise, ms, late);
  if (first === late) throw new Failed(`no answer within ${ms} ms`);
  return first as T;
}

/** `promise`, or `late` if it does not come within `ms`; the wait is
 *  ended with whichever came, so that no timer is left behind. */
async function before<T, L>(promise: Promise<T>, ms: number, late: L): Promise<T | L> {
  const ended = new AbortController();
  try {
    return await Promise.race([
      promise,
      scheduler.wait(ms, { signal: ended.signal }).then(
        () => late,
        () => late,
      ),
    ]);
  } finally {
    ended.abort();
  }
}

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
/** What the object traces its shard by (contract 10 §5.1): the input
 *  of `ravm_tracing`, which it gives every instance. The runtime stores
 *  no flag, so the object does. */
const TRACING = "h_tracing";
/** The most bytes of records the object holds of a trace until it is
 *  read: the oldest go for new ones, and are counted. */
const TRACE_BYTES = 4 << 20;
/** The most bytes of records one answer gives as JSON. */
const TRACE_ANSWER = 256 << 10;
/** The table beside it that holds the input of `ravm_resources`, in one
 *  row, if the shard was given resources. It is a table of its own so
 *  that a release before it, which a rollback brings back, still reads
 *  the activation: it opens the shard without resources, as it did. */
const RESOURCES = "h_resources";
/** The table beside them that holds the releases the shard was given
 *  (specification §11), in the order they came: a row of the kind 0 is
 *  a module file that is held (`ravm_hold`), and one of the kind 1 the
 *  input of `ravm_release`. Every life is given them before its
 *  opening, since the shard keeps no release in its store. A table of
 *  its own, as the resources are: a release before it opens the shard
 *  without them. */
const RELEASES = "h_releases";
const HELD = 0;
const DECLARED = 1;
/** A row of `RELEASES`. */
type Staged = { kind: number; bytes: Uint8Array; identity?: string };
/** The most rows of actors a shard reads to find the releases none is
 *  of (`ravm_retire`): with more, its releases stay. */
const RETIRE_ROWS = 10_000;
/** After how long a module an actor waits for is asked of the bucket
 *  again, when the bucket fails: each time after twice as long, and
 *  never after longer than the second. */
const FETCH_AGAIN_MS = 1_000;
const FETCH_SLOWEST_MS = 30_000;
/** What `Shard.retire` says. */
export interface Retired {
  /** Whether the shard looked: one that is not open, is not settled or
   *  has too many actors does not. */
  done: boolean;
  /** The releases that were taken away. */
  releases: number[];
  /** The modules that were forgotten, by their identities in hex. */
  modules: string[];
}
/** The most modules a release names beside the standard library: all
 *  of them are in the memory of the instance that checks one. */
export const RELEASE_MODULES = 64;

/** The input of `ravm_release` (contract 07 §3.1): the number of a
 *  release, and the identities of its modules, in hex. */
function releasing(number: number, identities: string[]): Uint8Array {
  const input = new Uint8Array(10 + 32 * identities.length);
  let at = 0;
  for (let rest of [number, identities.length]) {
    for (; rest >= 128; rest = Math.floor(rest / 128)) input[at++] = (rest % 128) | 128;
    input[at++] = rest;
  }
  for (const identity of identities) {
    input.set(unhex(identity), at);
    at += 32;
  }
  return input.subarray(0, at);
}
/** After how long a shard that could not come to a release tries
 *  again: the requests meanwhile are answered on the release it has. */
const FOLLOW_AGAIN_MS = 5_000;
/** How long a request waits for its shard to come to a release: a
 *  registry or a bucket that does not answer holds it up no longer, and
 *  the request is done on the release the shard has. */
const FOLLOW_MS = 10_000;
/** What a shard says of a release it was asked to come to. */
export interface Followed {
  /** The release of the greatest number it was declared. */
  release: number;
  followed: boolean;
  error?: string;
}
/** The table of what stands behind the names (`Bound`), as JSON in one
 *  row: apart from the resources, of which a release that reads them
 *  takes every row for the input. */
const BOUND = "h_bound";

/** From which fill a shard takes no new root actor without a name, in
 *  thousandths of its nearest cap (specification §10.6): the quarter
 *  above it is for the groups the shard has, which spawn where they are
 *  and cannot go elsewhere. A first mark. */
export const ROOM = 750;
/** By how much the fill has changed when the shard says it again. */
const FILL_STEP = 50;
/** What an object may store (`platform.md` §1): the cap of what the
 *  shard stores. */
const STORE_BYTES = 10 * 2 ** 30;
/** The table of the object's database that holds the fill the shard
 *  last said, so that a later life does not say the same again. */
const FILL = "h_fill";
/** The answer of [`Shard.place`] of a shard at its mark: not a result of
 *  the module (contract 07 §3.7), which has no such number. */
export const FULL = -100;
/** The answer of a shard that is overloaded to what the gateway asks
 *  (contract 10 §3.3): not a result of the module either. */
export const LOADED = -101;

/** When a shard is overloaded (contract 10 §3.2). By how long the actor
 *  that has been runnable longest has had no slice: from `wait` on it
 *  is, and below `clear` it is no more. And by how many are runnable:
 *  it is when they were `runnable` or more for all of `clear`, and no
 *  more when they are fewer. */
export interface Strain {
  wait: number;
  clear: number;
  runnable: number;
}
const STRAIN: Strain = { wait: 2_000, clear: 500, runnable: 16 };

/** What a shard says of its load (contract 10 §3.1). */
export interface Load {
  runnable: number;
  /** The time since which an actor has been runnable without a slice,
   *  -1 when none is. */
  since: number;
  requests: number;
  refused: number;
  dropped_full: number;
  dropped_bad: number;
}

/** What a shard says of its fill: the thousandths, and what they are of. */
export interface Fill {
  shard: number;
  fill: number;
  actors: number;
  bytes: number;
  stored: number;
}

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

/** When an object ends itself to give its Wasm memory back, which never
 *  shrinks (specification §7.6, `platform.md` §41).
 *
 *  When it costs nothing: the memory is more than `floor` bytes and
 *  more than `ratio` times what the shard held when it was opened and
 *  what its actors hold now, no volatile actor is alive, which would
 *  end with the memory, and no channel holds a record, which may be
 *  one that is in memory only (contract 08 §2.3).
 *
 *  And when the platform is about to do it: the memory is more than
 *  `ceiling` bytes, whatever is alive. An isolate over its limit is
 *  reset with the events that are under way in it, and this ends the
 *  object between two of them. Once in [`CEILING_AGAIN_MS`] at the
 *  most: a shard whose load is past the ceiling by itself would be
 *  there again when it has loaded what it needs, and end itself at
 *  every idle moment.
 *
 *  Never while something waits for the shard or the object
 *  ([`Shard.#quiet`]): an event, a commit, a request of an actor, a
 *  module, a release it comes to. */
export interface Mark {
  floor: number;
  ratio: number;
  ceiling: number;
}
export const MARK: Mark = { floor: 32 << 20, ratio: 2.5, ceiling: 120 << 20 };
/** How long after an object ended itself at the ceiling it does not do
 *  so again. */
const CEILING_AGAIN_MS = 600_000;
/** The level the object was told last (contract 10 §6.3), its row 0,
 *  and what it last said of its build to the registry, its row 1. */
const LEVEL = "h_level";
/** When the object last ended itself at the ceiling: one row, which the
 *  next life reads. */
const RECYCLED = "h_recycled";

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
  /** Whether the pump was asked for since its last slice began: one
   *  that ends looks whether something came while it armed the alarm. */
  #poked = false;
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
   *  activation that is kept when it is opened, and the resources. */
  #given: Uint8Array[] = [];
  /** The modules it holds and the releases it was told, in their
   *  order, before it is opened. */
  #staged: Staged[] = [];
  #resources: Uint8Array | null = null;
  /** What stands behind the names of the resources, as it was given
   *  for the next opening. */
  #binding: string | null = null;
  /** The resources as the host has them, in this life, and the number
   *  of the shard: what a request is held against and made by. */
  #table = new Map<string, Resource>();
  #bound: Record<string, Bound> = {};
  #number = 0;
  /** The requests of actors that are not answered: those under way,
   *  each with what ends it, and those that wait for their turn. */
  #requests = new Map<bigint, { call: Call; abort: AbortController; under_way: boolean }>();
  /** The shares of the quotas of host calls that this life holds. */
  #shares = new Holder();
  #under_way = 0;
  /** By when the object must be awake for the requests under way. */
  #calling: number | null = null;
  #mishaps: Mishap[] = [];
  readonly made: Made = { taken: 0, begun: 0, asked: 0, answered: 0, late: 0, unwanted: 0, most: 0, waited: 0, over: 0 };
  /** Whether the instance in memory has opened its shard: one that a
   *  test or a caller made has not until its `open`. */
  #opened = false;
  /** The input of `ravm_tracing` the shard is traced by, null for no
   *  trace, and undefined before it was read from the table. */
  #tracing: Uint8Array | null | undefined = undefined;
  /** The instance that was told so. */
  #tracedIn: Runtime | null = null;
  /** The records of the trace that were not read yet, as the shard gave
   *  them, oldest first, and their bytes together. */
  #traces: Uint8Array[] = [];
  #traceBytes = 0;
  /** What was dropped of the trace since it was last read: records, by
   *  the shard, and bytes of records, by the object. */
  #traceLost = { records: 0n, bytes: 0 };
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
  /** Those of the modules it holds for a release, and the releases it
   *  was told, each the input of its call in hex. */
  #held = new Set<string>();
  /** How many releases are being given the shard (`release`). */
  #releasing = 0;
  /** Where the rows of the modules that are held are in `RELEASES`, by
   *  their identities. */
  #rows = new Map<string, number>();
  /** Whether the instance was told that its host gives modules. */
  #fetches = false;
  /** The modules actors wait for that are being fetched, by their
   *  identities. */
  #wanted = new Map<string, Promise<void>>();
  /** For a test: the modules actors waited for, those the shard was
   *  given and those there were none of, and what was taken away. */
  readonly fetched = { wanted: 0, held: 0, absent: 0, releases: 0, modules: 0 };
  #told = new Set<string>();
  /** The release of the greatest number the instance was declared, the
   *  coming to one that is under way, and when one that failed is
   *  tried again. */
  #release = 0;
  #following: Promise<void> | null = null;
  #again = 0;
  /** How often the shard came to a release, how often it could not,
   *  and why not the last time. */
  readonly follows: { came: number; failed: number; why: string | null } = { came: 0, failed: 0, why: null };
  /** The channels to other shards, by the index of the shard. */
  readonly #channels = new Map<number, Channel>();
  /** By when each channel that has something to send needs the object
   *  awake again: the alarm is armed for the first of them, so that an
   *  object that ends with a call under way sends in its next life. */
  readonly #guards = new Map<number, number>();
  /** The object of each shard of the namespace, once it was read. */
  #peers: Map<number, string> | null = null;
  /** Who waits for the answer to a batch, by its sender, and who waits
   *  for a batch to be applied before another is given. */
  readonly #answers = new Map<number, Waiter<[bigint, bigint]>[]>();
  #applied: Waiter<void>[] = [];
  /** What the channels did, and the messages of other shards the shard
   *  said it dropped (contract 08 §6.3). */
  readonly carried: Carried = { calls: 0, failed: 0, refused: 0, answered: 0, bytes: 0, taken: 0, turned_away: 0 };
  #dropped: [bigint, bigint] = [0n, 0n];
  /** The shards that have no object, which were said once. */
  readonly #unknown = new Set<number>();
  /** For a test: what the next calls of a channel do. */
  #faults: Fault[] = [];
  /** For a test: the instance of a script that goes on in the next. */
  #scripted: Runtime | null = null;
  /** When the object ends itself, and whether it is to. */
  #mark: Mark = MARK;
  /** The level the object was told ([`LEVEL`]), when it was read. */
  #levelTold: number | undefined = undefined;
  /** The level the instance is opened at, and the levels of its build;
   *  null for an instance that is not opened. */
  #levels: { at: number; oldest: number; newest: number } | null = null;
  /** What the object last said of its build, when it was read; null
   *  for nothing. */
  #built: string | null | undefined = undefined;
  /** [`Shard.#ceiled`], when it was read. */
  #ceiledAt: number | undefined = undefined;
  #strain: Strain = STRAIN;
  /** Whether the shard was overloaded when that was last looked at:
   *  between the two marks it stays what it was. Of this memory only. */
  #overloaded = false;
  /** Since when the runnable actors have been as many as the mark,
   *  whenever that was looked at; null when they were fewer last. */
  #crowded: number | null = null;
  /** What of the gateway's was refused for overload, in this memory. */
  turned = 0;
  #restart = false;
  /** The fill this shard last said to the registry: null for none, and
   *  undefined before it is read from the object's database. */
  #reported: number | null | undefined = undefined;
  /** The time of the last report, which a later one is after, and the
   *  time before which none is made: after one that failed. */
  #said = 0;
  #silent = 0;
  /** The time of the report that the object's database has the fill of. */
  #kept = 0;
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
        // A shard that is opened without resources of its caller has
        // those the deployment gave its object (`declare`).
        if (this.#resources === null && this.#binding === null && !this.#opened) {
          const kept = this.#declared();
          if (kept.resources !== null) {
            // As at an activation: a shard is not opened without the
            // resources its object keeps for it.
            if (runtime.takes("resources", kept.resources)[0] < 0) throw new Failed("the resources the object keeps were refused");
            [this.#resources, this.#binding] = [kept.resources, kept.binding];
          }
        }
        const [modules, resources, binding, staged] = [this.#given, this.#resources, this.#binding, this.#staged];
        store.beside = () => this.#keep(input, modules, resources, binding, staged);
      }
      // A shard is opened at the level of its deployment, whoever opens it.
      const opening = name === "open" ? this.#opening(runtime) : null;
      const called = exported(runtime, name, () => (opening === null ? input : leveled(input, opening.at)), now);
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
      // A module that is held and a release that is declared are kept
      // in the same way, once each (specification §11).
      if ((name === "hold" || name === "release") && result >= 0) {
        const [seen, mark, kind] = name === "hold" ? [this.#held, hex(output), HELD] : [this.#told, hex(input), DECLARED];
        if (!seen.has(mark) && !(name === "hold" && this.#loaded.has(mark))) {
          // A module that was forgotten with its row left has its row.
          const kept = kind === HELD && this.#rows.has(mark);
          if (!kept && this.#opened) {
            const sql = this.ctx.storage.sql;
            sql.exec(`CREATE TABLE IF NOT EXISTS ${RELEASES} (n INTEGER PRIMARY KEY, kind INTEGER NOT NULL, bytes BLOB NOT NULL)`);
            sql.exec(`INSERT INTO ${RELEASES} (n, kind, bytes) VALUES ((SELECT COALESCE(MAX(n), -1) + 1 FROM ${RELEASES}), ?1, ?2)`, kind, input);
            if (kind === HELD) this.#rows.set(mark, sql.exec<{ n: number }>(`SELECT MAX(n) AS n FROM ${RELEASES}`).one().n);
          } else if (!kept) this.#staged.push(kind === HELD ? { kind, bytes: input, identity: mark } : { kind, bytes: input });
          seen.add(mark);
        }
        if (name === "release") this.#release = Math.max(this.#release, Number(uleb(input, 0)[0]));
      }
      // The resources a host gives before the opening are kept with
      // what the shard is activated with: every life is given them
      // (contract 09 §9.4).
      if (name === "resources" && result >= 0) this.#resources = input;
      if (name === "open" && result >= 0) {
        this.#opened = true;
        this.#levels = opening;
        this.#traced(runtime);
        // The rows `#keep` wrote, in their order.
        for (const [n, { identity }] of this.#staged.entries()) if (identity !== undefined) this.#rows.set(identity, n);
        this.#base = runtime.memory_bytes();
        this.#equip(input, this.#resources, this.#binding);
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
  #keep(open: Uint8Array, modules: Uint8Array[], resources: Uint8Array | null, binding: string | null, staged: Staged[]): void {
    const sql = this.ctx.storage.sql;
    sql.exec(`CREATE TABLE IF NOT EXISTS ${ACTIVATION} (n INTEGER PRIMARY KEY, bytes BLOB NOT NULL)`);
    sql.exec(`DELETE FROM ${ACTIVATION}`);
    sql.exec(`CREATE TABLE IF NOT EXISTS ${RESOURCES} (n INTEGER PRIMARY KEY, bytes BLOB NOT NULL)`);
    sql.exec(`DELETE FROM ${RESOURCES}`);
    if (resources !== null) sql.exec(`INSERT INTO ${RESOURCES} (n, bytes) VALUES (0, ?1)`, resources);
    sql.exec(`CREATE TABLE IF NOT EXISTS ${BOUND} (n INTEGER PRIMARY KEY, json TEXT NOT NULL)`);
    sql.exec(`DELETE FROM ${BOUND}`);
    if (binding !== null) sql.exec(`INSERT INTO ${BOUND} (n, json) VALUES (0, ?1)`, binding);
    for (const [n, bytes] of [open, ...modules].entries()) {
      sql.exec(`INSERT INTO ${ACTIVATION} (n, bytes) VALUES (?1, ?2)`, n, bytes);
    }
    sql.exec(`CREATE TABLE IF NOT EXISTS ${RELEASES} (n INTEGER PRIMARY KEY, kind INTEGER NOT NULL, bytes BLOB NOT NULL)`);
    sql.exec(`DELETE FROM ${RELEASES}`);
    for (const [n, { kind, bytes }] of staged.entries()) {
      sql.exec(`INSERT INTO ${RELEASES} (n, kind, bytes) VALUES (?1, ?2, ?3)`, n, kind, bytes);
    }
  }

  /** What the host has of the shard it opened: its number, the
   *  resources it was given, and what stands behind their names. */
  #equip(open: Uint8Array, resources: Uint8Array | null, binding: string | null): void {
    this.#number = new DataView(open.buffer, open.byteOffset, open.byteLength).getUint32(0, true);
    this.#table = resources === null ? new Map() : resourcesOf(resources);
    this.#bound = binding === null ? {} : (JSON.parse(binding) as Record<string, Bound>);
  }

  /** The resources the object keeps for the next life of its shard,
   *  and what stands behind their names. An object of a release before
   *  them has neither table. */
  #declared(): { resources: Uint8Array | null; binding: string | null } {
    const sql = this.ctx.storage.sql;
    const has = (table: string): boolean => sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", table).toArray().length > 0;
    const [given] = has(RESOURCES) ? sql.exec<{ bytes: ArrayBuffer }>(`SELECT bytes FROM ${RESOURCES}`).toArray() : [];
    return {
      resources: given === undefined ? null : new Uint8Array(given.bytes),
      binding: has(BOUND) ? (sql.exec<{ json: string }>(`SELECT json FROM ${BOUND}`).toArray()[0]?.json ?? null) : null,
    };
  }

  /** The resources of the deployment (the input of `ravm_resources`)
   *  and what stands behind their names, as they are now: kept for
   *  every life of the shard from the next on (contract 09 §2.1), which
   *  an opening is too. A shard that runs has the list it was opened
   *  with until then, but the host holds a request against this one
   *  from now (contract 09 §2.4). A list the runtime does not take is
   *  refused with its result, and the one before stays. */
  async declare(input: Uint8Array, bound: Record<string, Bound>): Promise<{ result: number; changed: boolean; running: boolean }> {
    // Asked of an instance that opens nothing, which reads and writes
    // nothing: a list that is none would fail every activation.
    const [result] = new Runtime(module, this.ctx.storage).takes("resources", input);
    const running = this.#runtime !== null && this.#opened;
    if (result < 0) return { result, changed: false, running };
    const binding = JSON.stringify(bound);
    const kept = this.#declared();
    const changed = kept.binding !== binding || kept.resources === null || hex(kept.resources) !== hex(input);
    if (changed) {
      const sql = this.ctx.storage.sql;
      this.ctx.storage.transactionSync(() => {
        sql.exec(`CREATE TABLE IF NOT EXISTS ${RESOURCES} (n INTEGER PRIMARY KEY, bytes BLOB NOT NULL)`);
        sql.exec(`DELETE FROM ${RESOURCES}`);
        sql.exec(`INSERT INTO ${RESOURCES} (n, bytes) VALUES (0, ?1)`, input);
        sql.exec(`CREATE TABLE IF NOT EXISTS ${BOUND} (n INTEGER PRIMARY KEY, json TEXT NOT NULL)`);
        sql.exec(`DELETE FROM ${BOUND}`);
        sql.exec(`INSERT INTO ${BOUND} (n, json) VALUES (0, ?1)`, binding);
      });
      if (running) [this.#table, this.#bound] = [resourcesOf(input), bound];
    }
    return { result, changed, running };
  }

  /** For the next opening of a shard that is not open: what stands
   *  behind the names of its resources. False if the shard is open. */
  async bind(bound: Record<string, Bound>): Promise<boolean> {
    // One that was opened and is not in memory activates itself from
    // what it kept, and would take nothing of this.
    const sql = this.ctx.storage.sql;
    const kept = sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", ACTIVATION).toArray().length > 0;
    if (this.#opened || (kept && sql.exec(`SELECT 1 FROM ${ACTIVATION} LIMIT 1`).toArray().length > 0)) return false;
    this.#binding = JSON.stringify(bound);
    return true;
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
    // unless a host is giving it modules or resources to open it itself: then
    // the event fails, and is not run over another activation.
    if (this.#runtime !== null) {
      if (this.#given.length > 0 || this.#staged.length > 0 || this.#resources !== null || this.#binding !== null) throw new Failed("a host is activating the shard");
      this.#drop("an instance that was not opened gives way to the shard");
    }
    const [open, ...modules] = sql
      .exec<{ bytes: ArrayBuffer }>(`SELECT bytes FROM ${ACTIVATION} ORDER BY n`)
      .toArray()
      .map(({ bytes }) => new Uint8Array(bytes));
    // An object that was opened by a release before the resources has
    // no table of them.
    const { resources, binding } = this.#declared();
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
      // The releases, which an object of a release before them has no
      // table of.
      if (why === null && sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", RELEASES).toArray().length > 0) {
        for (const { n, kind, bytes } of sql.exec<{ n: number; kind: number; bytes: ArrayBuffer }>(`SELECT n, kind, bytes FROM ${RELEASES} ORDER BY n`).toArray()) {
          const input = new Uint8Array(bytes);
          const [result, identity] = runtime.takes(kind === HELD ? "hold" : "release", input);
          if (result < 0) {
            why = `a ${kind === HELD ? "module of a release" : "release"} was refused: ${result}`;
            break;
          }
          if (kind === HELD) {
            this.#held.add(hex(identity));
            this.#rows.set(hex(identity), n);
          } else {
            this.#told.add(hex(input));
            this.#release = Math.max(this.#release, Number(uleb(input, 0)[0]));
          }
        }
      }
      if (why === null && resources !== null) {
        const [result] = runtime.takes("resources", resources);
        if (result < 0) why = `the resources were refused: ${result}`;
      }
      if (why === null) {
        const levels = this.#opening(runtime);
        const [result] = runtime.takes("open", leveled(open, levels.at));
        if (result < 0) why = runtime.store.failed ?? `the shard was not opened: ${result}`;
        else {
          this.#opened = true;
          this.#levels = levels;
          // Before the first input of this life: a batch that wakes
          // the object is applied at once, and is in the trace.
          this.#traced(runtime);
          this.#base = runtime.memory_bytes();
          this.#equip(open, resources, binding);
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

  /** Whether `input` is a list of resources the runtime takes, as
   *  `ravm_resources` says before an opening: its result. */
  async takes(input: Uint8Array): Promise<number> {
    return new Runtime(module, this.ctx.storage).takes("resources", input)[0];
  }

  /** Gives the shard the module of `identity`, in hex, from R2
   *  (specification §11): to the shard that runs, activated first if it
   *  is not in memory, or to the instance a host opens, or to a new one
   *  that a host is to open. Nothing in the shard waits for it: the host
   *  asks for a module before it gives what needs it. One the instance
   *  has is not read again; one that is loaded into a shard that runs
   *  is kept with what the shard is activated with, in the same event,
   *  so that every later life loads it before its opening.
   *
   *  With `hold`, the module is for a release that will name it
   *  (`ravm_hold`): it is in no release by that, and one of its name
   *  may be there. */
  async module(identity: string, hold = false): Promise<Fetched> {
    const has = (): boolean => this.#loaded.has(identity) || (hold && this.#held.has(identity));
    if (!this.#activate() && this.#runtime === null) this.#instance();
    if (has()) return { result: 32, cached: true };
    const bytes = await this.#stored(identity);
    if (typeof bytes === "string") return { result: BAD_MODULE, error: bytes };
    // The instance may have changed while R2 was read.
    if (!this.#activate() && this.#runtime === null) this.#instance();
    if (has()) return { result: 32, cached: true };
    const { result } = await this.call(hold ? "hold" : "load", bytes, 0);
    return { result, cached: false };
  }

  /** Gives the shard the release `number` (specification §11): its
   *  modules, by their identities in hex, are taken from R2 and held,
   *  and the release is declared, to the shard that runs or to the
   *  instance a host opens. The root actors that are started from then
   *  on are of the release of the greatest number, and the actors there
   *  are stay on theirs. The object keeps the release with what the
   *  shard is activated with. A module that is not there, or what is no
   *  release, is said with its result, and the shard is as it was but
   *  for the modules it holds. */
  async release(number: number, identities: string[], end?: "held" | "declared"): Promise<{ result: number; error?: string; identity?: string }> {
    // Its modules are in no release until it is declared: nothing is
    // taken away meanwhile (`retire`).
    this.#releasing += 1;
    try {
      for (const identity of identities) {
        const fetched = await this.module(identity, true);
        if (fetched.result < 0) return { result: fetched.result, error: fetched.error ?? "refused", identity };
      }
      // For a test: the object is ended between the modules and the
      // release, or after it, with what was written waited for.
      if (end === "held") await this.#ended();
      const { result } = await this.call("release", releasing(number, identities), 0);
      if (end === "declared") await this.#ended();
      return result === BAD_RELEASE ? { result, error: "bad_release" } : { result };
    } finally {
      this.#releasing -= 1;
    }
  }

  /** Ends the object for a test, with what it wrote kept. */
  async #ended(): Promise<never> {
    this.#drop("ended by a test");
    await this.ctx.storage.sync();
    this.ctx.abort("ended by a test");
    throw new Failed("ended by a test");
  }

  /** Has the shard come to the release `number` of the registry
   *  (specification §11), if it is open and of a lesser one: its
   *  modules are read from the registry, one query, and those the
   *  object does not hold from R2, and the release is declared and
   *  kept. Whoever asks meanwhile waits for the same. With `told`, by a
 *  request or a batch, only up to the release of the deployment. A shard that
   *  cannot come to it (a registry or a bucket that fails, a release
   *  that is none) stays on the one it has, says why, and is not asked
   *  again for a time: it is no reason to refuse what it can do. */
  async follow(number: number, end?: "held" | "declared", told = false): Promise<Followed> {
    // Its own tries: a coming that another began, to a lesser release
    // perhaps, is waited for and is none of them.
    for (let tries = 0; tries < 2; ) {
      let open = false;
      try {
        open = this.#activate() && this.#opened;
      } catch (error) {
        return { release: 0, followed: false, error: error instanceof Error ? error.message : String(error) };
      }
      if (!open) return { release: 0, followed: false, error: "not_open" };
      if (this.#release >= number) return { release: this.#release, followed: true };
      if (this.#following === null) {
        if (end === undefined && Date.now() < this.#again) break;
        this.#following = this.#come(number, end, told).finally(() => (this.#following = null));
        tries += 1;
      }
      try {
        await this.#following;
      } catch (error) {
        // Only the end a test asked for: whoever asked for it is told.
        if (end !== undefined) throw error;
      }
    }
    if (this.#release >= number) return { release: this.#release, followed: true };
    return { release: this.#release, followed: false, error: this.follows.why ?? "not followed" };
  }

  /** `told`: the number is one a request or a batch named, and no
   *  release of the deployment yet is none to come to, so that a
   *  release a caller of the door gave one shard stays with it. */
  async #come(number: number, end: "held" | "declared" | undefined, told: boolean): Promise<void> {
    try {
      if (told && number > (await deployed(this.env.REGISTRY))) throw new Failed(`the release ${number} is not the deployment's`);
      const identities = await releaseOf(this.env.REGISTRY, number);
      if (identities === null) throw new Failed(`no release ${number} is registered`);
      const given = await this.release(number, identities, end);
      if (given.result < 0) throw new Failed(`the release ${number} was refused: ${given.result} ${given.error ?? ""} ${given.identity ?? ""}`);
      this.follows.came += 1;
      this.follows.why = null;
      // What no actor needs any more goes when a release comes.
      this.retire();
    } catch (error) {
      // The end of the object by a test is no release that failed.
      if (end !== undefined && this.#runtime === null) throw error;
      this.#again = Date.now() + FOLLOW_AGAIN_MS;
      this.follows.failed += 1;
      this.follows.why = error instanceof Error ? error.message : String(error);
      console.error(`the shard did not come to the release ${number}: ${this.follows.why}`);
    }
  }

  /** Takes away the releases no actor of the shard is of, and the
   *  modules that no release names then and no actor stands in
   *  (specification §11): from the shard, and the releases from what
   *  the object activates it with, so that the lives after this one
   *  declare them no more. The bucket keeps every module: an actor that
   *  calls a closure of one that was forgotten waits for it (`#fetch`).
   *  The shard reads a row or two of every durable actor for it, and
   *  does nothing if there are more than `RETIRE_ROWS`, or while a
   *  release is being given.
   *
   *  The row of a module that was forgotten goes only with `rows`,
   *  which a test asks for: a release of the runtime before this one,
   *  which a rollback brings back, holds what the rows say and fetches
   *  nothing, so an actor of it that calls a closure of a module whose
   *  row went would find `undef` (specification §11: a rollback is
   *  a deploy). Until a later deploy
   *  turns it on, the lives after this one hold the module again, in
   *  no release. */
  retire(rows = false): Retired {
    const none: Retired = { done: false, releases: [], modules: [] };
    if (this.#releasing > 0) return none;
    try {
      this.#activate();
    } catch {
      return none;
    }
    const runtime = this.#opened ? this.#runtime : null;
    if (runtime === null) return none;
    let output: Uint8Array;
    try {
      const [result, gave] = runtime.takes("retire", new Uint8Array(ulebOf(BigInt(RETIRE_ROWS))));
      // A store that failed under it has stopped the shard: the
      // instance is dropped, as after any call (contract 07 §6.4).
      if (result === STOPPED || runtime.store.failed !== null) this.#drop(runtime.store.failed ?? "the shard has stopped");
      if (result < 0 || gave[0] !== 1) return none;
      output = gave;
    } catch (error) {
      this.#drop(trapped(error));
      return none;
    }
    const view = new DataView(output.buffer, output.byteOffset, output.byteLength);
    const releases: number[] = [];
    const modules: string[] = [];
    let [count, at] = uleb(output, 1);
    for (; count > 0n; count -= 1n, at += 4) releases.push(view.getUint32(at, true));
    [count, at] = uleb(output, at);
    for (; count > 0n; count -= 1n, at += 32) modules.push(hex(output.subarray(at, at + 32)));
    const sql = this.ctx.storage.sql;
    if (releases.length > 0) {
      for (const { n, bytes } of sql.exec<{ n: number; bytes: ArrayBuffer }>(`SELECT n, bytes FROM ${RELEASES} WHERE kind = ?1`, DECLARED).toArray()) {
        const input = new Uint8Array(bytes);
        if (!releases.includes(Number(uleb(input, 0)[0]))) continue;
        sql.exec(`DELETE FROM ${RELEASES} WHERE n = ?1`, n);
        this.#told.delete(hex(input));
      }
    }
    for (const identity of modules) {
      const n = this.#rows.get(identity);
      if (rows && n !== undefined) {
        sql.exec(`DELETE FROM ${RELEASES} WHERE n = ?1`, n);
        this.#rows.delete(identity);
      }
      this.#held.delete(identity);
    }
    this.fetched.releases += releases.length;
    this.fetched.modules += modules.length;
    return { done: true, releases, modules };
  }

  /** Answers the shard that waits for the module of `identity`
   *  (contract 05 §10): the module of the bucket is held, and kept with
   *  what the object activates the shard with, since an actor may come
   *  to stand in it; or the shard is told that there is none, which
   *  only a bucket that answers says: one that fails is asked again
   *  until it does, and the actor waits. An instance that was lost
   *  meanwhile is not answered: the next asks again. */
  async #fetch(runtime: Runtime, identity: string): Promise<void> {
    let bytes: Uint8Array | "absent" | "hash_mismatch" = "absent";
    for (let tries = 1; ; tries += 1) {
      try {
        bytes = await within(this.#stored(identity), FOLLOW_MS);
        break;
      } catch (error) {
        if (this.#runtime !== runtime) return;
        if (tries === 1) console.error(`the module ${identity} could not be read, and is asked for again: ${error instanceof Error ? error.message : String(error)}`);
        await scheduler.wait(Math.min(FETCH_AGAIN_MS * 2 ** Math.min(tries - 1, 16), FETCH_SLOWEST_MS));
        if (this.#runtime !== runtime) return;
      }
    }
    if (this.#runtime !== runtime) return;
    let held = false;
    if (typeof bytes !== "string") held = (await this.call("hold", bytes, 0)).result >= 0;
    if (this.#runtime !== runtime) return;
    try {
      if (!held) runtime.takes("absent", unhex(identity));
    } catch (error) {
      this.#drop(trapped(error));
      return;
    }
    this.fetched[held ? "held" : "absent"] += 1;
    // It is answered: a module that is forgotten again before the pump
    // runs (`retire`) is asked for again, and fetched again.
    this.#wanted.delete(identity);
    void this.#pump();
  }

  /** Before a request that names the release of the deployment and its
   *  level ([`told`]): the level is kept, for the next opening, and the
   *  shard comes to the release first; the request is done whether it
   *  did. */
  async #toward(word: number): Promise<void> {
    const { release, level } = heard(word);
    this.#raise(level);
    // `follow` says why it could not, and does not throw; one that
    // takes too long goes on without the request.
    if (release > 0 && !(this.#opened && this.#release >= release)) await within(this.follow(release, undefined, true), FOLLOW_MS).catch(() => undefined);
  }

  /** The module file R2 has under `identity`, in hex, or why it is
   *  none. */
  async #stored(identity: string): Promise<Uint8Array | "absent" | "hash_mismatch"> {
    const object = await this.env.MODULES.get(moduleKey(identity));
    if (object === null) return "absent";
    // No module is larger (contract 03 §4): what is cannot be the module
    // of its identity, and is not read.
    if (object.size > MODULE_BYTES) return "hash_mismatch";
    const bytes = new Uint8Array(await object.arrayBuffer());
    // The bytes are the module of that identity, or none (contract 03 §3).
    return hex(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))) === identity ? bytes : "hash_mismatch";
  }

  /** Whether the modules of these identities, in hex, are a release
   *  the runtime takes, as `ravm_release` says of them once each is
   *  held: asked of an instance that opens nothing, which reads and
   *  writes nothing. */
  async releasable(identities: string[]): Promise<{ result: number; error?: string; identity?: string }> {
    const runtime = new Runtime(module, this.ctx.storage);
    for (const identity of identities) {
      const bytes = await this.#stored(identity);
      if (typeof bytes === "string") return { result: BAD_MODULE, error: bytes, identity };
      const [result] = runtime.takes("hold", bytes);
      if (result < 0) return { result, error: "bad_module", identity };
    }
    const [result] = runtime.takes("release", releasing(1, identities));
    return result < 0 ? { result, error: "bad_release" } : { result };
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

  /** The object of the shard `index`, by the table of the namespace. */
  #peer(index: number): string | undefined {
    if (this.#peers === null) {
      const sql = this.ctx.storage.sql;
      this.#peers = new Map();
      if (sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", PEERS).toArray().length > 0) {
        for (const { shard, name } of sql.exec<{ shard: number; name: string }>(`SELECT shard, name FROM ${PEERS}`)) {
          this.#peers.set(shard, name);
        }
      }
    }
    return this.#peers.get(index);
  }

  /** Says which object is which shard of the namespace, this one among
   *  them: what a channel finds its stub by, and what a batch is taken
   *  from (contract 08 §11.2). A table in place of the one before. */
  async peers(table: Record<string, string>): Promise<void> {
    const sql = this.ctx.storage.sql;
    this.ctx.storage.transactionSync(() => {
      sql.exec(`CREATE TABLE IF NOT EXISTS ${PEERS} (shard INTEGER PRIMARY KEY, name TEXT NOT NULL)`);
      sql.exec(`DELETE FROM ${PEERS}`);
      for (const [shard, name] of Object.entries(table)) sql.exec(`INSERT INTO ${PEERS} (shard, name) VALUES (?1, ?2)`, Number(shard), name);
    });
    this.#peers = null;
    this.#unknown.clear();
    for (const channel of this.#channels.values()) channel.stub = null;
    // A shard that is not in memory is activated for it: it may hold
    // records for a shard it knew no object of, and no alarm for them.
    if (this.#activate() && this.#opened) this.#carry(this.#runtime!);
  }

  /** How full the shard is (specification §10.6): the greatest of its
   *  actors of `max_actors`, of what spawning is held against of
   *  `shard_bytes`, and of what it stores of what an object may store. */
  #fill(runtime: Runtime): Fill | null {
    const counted = runtime.counted();
    if (counted === null) return null;
    const stored = this.ctx.storage.sql.databaseSize;
    const share = (part: number, whole: number): number => (whole > 0 ? Math.min(1000, Math.floor((part * 1000) / whole)) : 1000);
    return {
      shard: counted.shard,
      fill: Math.max(share(counted.actors, counted.max_actors), share(counted.admitted, counted.shard_bytes), share(stored, STORE_BYTES)),
      actors: counted.actors,
      bytes: counted.admitted,
      stored,
    };
  }

  /** Says the fill to the registry when it has changed by a step since
   *  it was last said, or has reached the mark: the gateway places by
   *  what is there, and asks no shard (specification §10.6). Only a
   *  shard that was told its namespace says it, under the name it has
   *  there, and only a shard the registry has under that name is
   *  written. Nothing waits for it, and a report that fails is made
   *  again by the next commit. */
  #report(runtime: Runtime): void {
    let now: Fill | null;
    try {
      now = this.#fill(runtime);
    } catch {
      return;
    }
    if (now === null) return;
    const sql = this.ctx.storage.sql;
    if (this.#reported === undefined) {
      const there = sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", FILL).toArray().length > 0;
      this.#reported = there ? (sql.exec<{ fill: number }>(`SELECT fill FROM ${FILL}`).toArray()[0]?.fill ?? null) : null;
    }
    const name = this.#peer(now.shard);
    if (name === undefined || Date.now() < this.#silent) return;
    // Its build, whether its fill has changed or not.
    this.#say(now.shard, name);
    // A shard that never said anything is taken as empty.
    const said = this.#reported ?? 0;
    if (Math.abs(now.fill - said) < FILL_STEP && !(now.fill >= ROOM && said < ROOM)) return;
    const { shard, fill, actors, bytes, stored } = now;
    this.#reported = fill;
    // No two reports of one life have the same time.
    this.#said = Math.max(Date.now(), this.#said + 1);
    const at = this.#said;
    // A report that arrives after a later one is not written over it.
    const written = this.env.REGISTRY.prepare(
      "INSERT INTO fill (namespace, shard, fill, actors, bytes, stored, at) SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7 " +
        "WHERE EXISTS (SELECT 1 FROM shards WHERE namespace = ?1 AND number = ?2 AND object = ?8) " +
        "ON CONFLICT (namespace, shard) DO UPDATE SET fill = excluded.fill, actors = excluded.actors, bytes = excluded.bytes, stored = excluded.stored, at = excluded.at " +
        "WHERE excluded.at >= fill.at",
    )
      .bind(NAMESPACE, shard, fill, actors, bytes, stored, at, name)
      .run()
      .then(
        () => {
          // Not over what a later report came through with.
          if (at < this.#kept) return;
          this.#kept = at;
          sql.exec(`CREATE TABLE IF NOT EXISTS ${FILL} (n INTEGER PRIMARY KEY, fill INTEGER NOT NULL)`);
          sql.exec(`INSERT OR REPLACE INTO ${FILL} (n, fill) VALUES (0, ?1)`, fill);
        },
        () => {
          // A database that fails is not asked again at every commit,
          // and what was last said is read again: what the object's
          // database has is what a report came through with.
          this.#silent = Date.now() + 1_000;
          this.#reported = undefined;
        },
      )
      .catch(() => {});
    this.ctx.waitUntil(written);
  }

  /** What the alarm is to be armed for: the first timeout of the shard,
   *  `timer`, which is −1 for none, or the time a channel needs the
   *  object by, whichever is first; null for neither. An actor that
   *  waits for a module is in no queue of the shard, so an object that
   *  ended while the module is fetched is brought back as one with a
   *  request under way is. */
  #due(timer: number): number | null {
    let at = Math.min(timer < 0 ? Infinity : timer, this.#calling ?? Infinity);
    if (this.#wanted.size > 0) at = Math.min(at, Date.now() + REQUEST_ALARM_MS);
    for (const guard of this.#guards.values()) at = Math.min(at, guard);
    return at === Infinity ? null : at;
  }

  /** The channel to `peer` needs the object awake by `at`: the alarm is
   *  armed for it unless one is armed for no later. */
  async #guard(peer: number, at: number): Promise<void> {
    this.#guards.set(peer, at);
    if (this.#armed == null || this.#armed > at) await this.#arm(at);
  }

  /** After a commit and after an activation (contract 08 §11.1): asks
   *  the shard which channels hold records, and for each that has no
   *  call under way begins one. It also writes out what the shard
   *  dropped of other shards' messages since the last time, which is
   *  the log of contract 05 §8.1. */
  #carry(runtime: Runtime): void {
    let listed: Uint8Array;
    try {
      const [result, output] = runtime.gives("channels");
      if (result < 0) return;
      listed = output;
    } catch (error) {
      this.#drop(trapped(error));
      return;
    }
    const [dropped, after] = uleb(listed, 0);
    const [rejected, peers] = uleb(listed, after);
    if (dropped > this.#dropped[0] || rejected > this.#dropped[1]) {
      console.warn(`messages of other shards dropped: ${dropped} at a full mailbox or budget, ${rejected} that did not decode`);
    }
    this.#dropped = [dropped, rejected];
    const view = new DataView(listed.buffer, listed.byteOffset, listed.byteLength);
    const named = new Set<number>();
    for (let at = peers; at + 4 <= listed.length; at += 4) named.add(view.getUint32(at, true));
    for (const peer of this.#guards.keys()) {
      if (!named.has(peer) && this.#channels.get(peer)?.busy !== true) this.#guards.delete(peer);
    }
    for (const peer of named) {
      let channel = this.#channels.get(peer);
      if (channel === undefined) {
        channel = { busy: false, stub: null, failures: 0 };
        this.#channels.set(peer, channel);
      }
      if (channel.busy) continue;
      channel.busy = true;
      this.ctx.waitUntil(this.#send(peer, channel));
    }
  }

  /** Carries the channel to `peer` (contract 08 §11.1): one call at a
   *  time, each with a batch that is asked for anew, and the answer
   *  given to the shard, whose commit of it is waited for. A call that
   *  fails, is not answered in time or is refused is made again later,
   *  through a new stub if the old one broke, for as long as the
   *  channel holds records. It ends when the channel holds none, or
   *  when the instance is gone: the next activation begins it again. */
  async #send(peer: number, channel: Channel): Promise<void> {
    try {
      for (;;) {
        const runtime = this.#opened ? this.#runtime : null;
        if (runtime === null) return;
        const name = this.#peer(peer);
        const [length, batch] = name === undefined ? [1, new Uint8Array()] : runtime.batch(peer);
        // The release of the instance the batch is of, and its level:
        // said with it.
        const release = told(this.#release, this.#levels?.at ?? 1);
        if (length <= 0) {
          this.#guards.delete(peer);
          // The alarm that was armed for the call is armed for what is
          // due without it, so that it does not wake the object for
          // nothing: when no pump runs, which arms it itself, and not
          // an alarm for now, which a pump left for its work.
          if (this.#pumping === null && this.#armed != null && this.#armed > Date.now()) {
            await this.#arm(this.#due(runtime.next_timer()));
          }
          return;
        }
        if (name === undefined) {
          // The records stay, and the channel fills (contract 08 §6.4).
          if (!this.#unknown.has(peer)) console.error(`no object is known for the shard ${peer}: its channel is not carried`);
          this.#unknown.add(peer);
          this.#guards.delete(peer);
          return;
        }
        if (this.#faults[0] === "hold") {
          // For a test: nothing leaves this memory, and nothing brings
          // the object back but its alarm.
          await this.#guard(peer, Date.now() + AGAIN_ALARM_MS);
          return;
        }
        // The alarm before the call: an object that ends with the call
        // under way is brought back, and sends again.
        await this.#guard(peer, Date.now() + CALL_MS + AGAIN_ALARM_MS);
        // For a test: `cut` loses every call until the list is another,
        // and the others each one.
        const fault = this.#faults[0] === "cut" ? "lose" : this.#faults.shift();
        const made = Date.now();
        let answer: Delivered | null = null;
        try {
          this.carried.calls += 1;
          if (fault === "lose") throw new Failed("the call was lost by a test");
          channel.stub ??= this.env.SHARD.get(this.env.SHARD.idFromName(name));
          answer = await within(channel.stub.deliver(batch, release), CALL_MS);
          if (fault === "twice") answer = await within(channel.stub.deliver(batch, release), CALL_MS);
          if (fault === "forget") throw new Failed("the answer was lost by a test");
          if (fault === "late") channel.late = batch;
          else if (channel.late !== undefined && answer.result === 0) {
            const late = channel.late;
            channel.late = undefined;
            await within(channel.stub.deliver(late, release), CALL_MS);
          }
          if (answer.result === 0 && !(DIGITS.test(answer.incarnation ?? "") && DIGITS.test(answer.number ?? ""))) {
            throw new Failed("an answer without its mark");
          }
        } catch (error) {
          // A stub that failed may be broken for good: the next call
          // has a new one (specification §10.2).
          channel.stub = null;
          answer = null;
          this.carried.failed += 1;
          if (fault === undefined) console.warn(`a call to the shard ${peer} failed: ${trapped(error)}`);
        }
        if (answer !== null && answer.result === 0) {
          // The answer is an input of the shard, and its commit is
          // waited for as that of any input (contract 08 §10.1).
          const input = Uint8Array.from([
            ...new Uint8Array(Uint32Array.of(peer).buffer),
            ...ulebOf(BigInt(answer.incarnation ?? "0")),
            ...ulebOf(BigInt(answer.number ?? "0")),
          ]);
          let refusal: Given | undefined;
          if (this.#input("acked", input, (refused) => (refusal = refused)) !== null) {
            await this.#wait<void>((waiter) => this.#committed.push(waiter));
            channel.failures = 0;
            channel.since = undefined;
            this.carried.answered += 1;
            this.carried.bytes += batch.length;
            continue;
          }
          if (this.#runtime === null) return;
          console.error(`the answer of the shard ${peer} was refused: ${refusal?.result}`);
        } else if (answer !== null) {
          this.carried.refused += 1;
          // A batch that is no batch is reported by both hosts, and the
          // channel goes on as after a call that failed (contract 08
          // §6.4). `busy` and a version that is not read are not news.
          if (answer.result === BAD_BATCH) console.error(`the shard ${peer} takes a batch of ${batch.length} bytes for none`);
        }
        channel.failures += 1;
        channel.since ??= made;
        const wait = Math.min(AGAIN_MS * 2 ** (channel.failures - 1), AGAIN_MOST_MS);
        if (wait >= AGAIN_ALARM_MS) await this.#guard(peer, Date.now() + wait);
        await scheduler.wait(wait);
      }
    } catch (error) {
      // The instance was dropped under the call: its next life sends.
      if (!(error instanceof Failed)) this.#drop(trapped(error));
    } finally {
      channel.busy = false;
    }
  }

  /** A batch of another shard (contract 08 §11.2): given to the shard
   *  with the time before it, and answered with the mark when the shard
   *  has applied it and the transaction that holds the mark is
   *  committed, which the gate of the object holds the answer for
   *  (`platform.md` §7.1). A batch that meets one that is not yet
   *  applied is held for it; one that is held too long, and one that
   *  is refused, is answered with the refusal. A batch whose sender is
   *  no shard of the namespace is not given to the shard. */
  async deliver(batch: Uint8Array, release = 0): Promise<Delivered> {
    // The head of a batch: two versions, and the sender (contract 08 §5.1).
    const from = Number(uleb(batch, 2)[0]);
    if (this.#peer(from) === undefined) {
      console.error(`a batch of the shard ${from}, which is none of the namespace`);
      this.carried.turned_away += 1;
      return { result: BAD_BATCH };
    }
    // The release of the sender: a shard comes to it before it takes
    // what a shard of that release sent (specification §11).
    await this.#toward(release);
    const until = Date.now() + HOLD_MS;
    for (;;) {
      let refusal: Given | undefined;
      if (this.#input("deliver", batch, (refused) => (refusal = refused)) !== null) break;
      const result = refusal?.result ?? STOPPED;
      if (result !== BUSY || Date.now() >= until) {
        this.carried.turned_away += 1;
        if (result === BAD_BATCH) console.error(`a batch of the shard ${from} of ${batch.length} bytes is none`);
        return { result };
      }
      await before(
        this.#wait<void>((waiter) => this.#applied.push(waiter)),
        Math.max(until - Date.now(), 0),
        undefined,
      );
    }
    this.carried.taken += 1;
    const [incarnation, number] = await this.#wait<[bigint, bigint]>((waiter) => {
      const waiters = this.#answers.get(from);
      if (waiters === undefined) this.#answers.set(from, [waiter]);
      else waiters.push(waiter);
    });
    return { result: 0, incarnation: incarnation.toString(), number: number.toString() };
  }

  /** For a test: what the next calls of the channels of this memory
   *  do, one fault for each call in their order. */
  async network(faults: Fault[]): Promise<void> {
    this.#faults = [...faults];
  }

  /** Whether the memory of the instance is past a mark ([`Mark`]):
   *  `"ceiling"`, whatever is alive, or `"floor"`, when ending the
   *  object loses nothing. */
  #grown(runtime: Runtime): "ceiling" | "floor" | null {
    const memory = runtime.memory_bytes();
    if (memory <= this.#mark.floor) return null;
    // An end that loses nothing is of the floor, also past the ceiling:
    // it does not spend what the ceiling may do once in a while.
    if (this.#spare(runtime, memory)) return "floor";
    return memory > this.#mark.ceiling && Date.now() - this.#ceiled() >= CEILING_AGAIN_MS ? "ceiling" : null;
  }

  /** Whether the memory is mostly of nothing that is alive, and ending
   *  the object loses nothing: the conditions of the floor but its
   *  size. */
  #spare(runtime: Runtime, memory: number): boolean {
    let counted: ReturnType<Runtime["counted"]>;
    let listed: Uint8Array;
    try {
      counted = runtime.counted();
      const [result, output] = runtime.gives("channels");
      if (counted === null || result < 0) return false;
      listed = output;
    } catch {
      // The module trapped: the pump finds and reports it.
      return false;
    }
    // A shard that recovers or has a transaction open says nothing of
    // its channels that holds (contract 08 §10.1).
    if (counted.recovering || !counted.settled) return false;
    if (memory <= this.#mark.ratio * (this.#base + counted.held) || counted.volatile > 0) return false;
    // Two counts of what was dropped, and then a channel for every
    // four bytes (contract 08 §10.1).
    const firstChannel = uleb(listed, uleb(listed, 0)[1])[1];
    return listed.length <= firstChannel;
  }

  /** The format of the shard's store (contract 06 §5.1), as its row
   *  says it; null for a store that has none. */
  #format(): number | null {
    const sql = this.ctx.storage.sql;
    if (sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 't_meta'").toArray().length === 0) return null;
    const [row] = sql.exec<{ v: ArrayBuffer }>("SELECT v FROM t_meta WHERE k = ?1", new TextEncoder().encode("format")).toArray();
    return row === undefined ? null : Number(uleb(new Uint8Array(row.v), 0)[0]);
  }

  /** The level the object was told last, 1 if it never was: that of
   *  its deployment as the gateway, a shard or a host said it (contract
   *  10 §6.3). It goes up only. */
  #level(): number {
    if (this.#levelTold === undefined) {
      const sql = this.ctx.storage.sql;
      const there = sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", LEVEL).toArray().length > 0;
      const [row] = there ? sql.exec<{ value: number }>(`SELECT value FROM ${LEVEL} WHERE n = 0`).toArray() : [];
      this.#levelTold = row?.value ?? 1;
    }
    return this.#levelTold;
  }

  /** Takes the level of the deployment as the object is told it: kept
   *  when it is more than it was told before. The instance that runs
   *  stays at its level until it is settled ([`Shard.#behind`]). */
  #raise(level: number): void {
    if (!Number.isSafeInteger(level) || level <= this.#level()) return;
    const sql = this.ctx.storage.sql;
    sql.exec(`CREATE TABLE IF NOT EXISTS ${LEVEL} (n INTEGER PRIMARY KEY, value)`);
    sql.exec(`INSERT OR REPLACE INTO ${LEVEL} (n, value) VALUES (0, ?1)`, level);
    this.#levelTold = level;
  }

  /** The level `runtime` is to be opened at, and the levels of its
   *  build: the level of the deployment, or the newest the build runs
   *  at when that is less, since a build of before a level goes on at
   *  its own until it is replaced. A build whose oldest level is after
   *  that of the deployment is not opened: it would write what the
   *  deployment does not read yet (contract 10 §6.4). */
  #opening(runtime: Runtime): { at: number; oldest: number; newest: number } {
    const { oldest, newest } = runtime.levels();
    const level = this.#level();
    if (level < oldest) throw new Failed(`the build runs from level ${oldest}, and the deployment is at ${level}`);
    return { at: Math.min(level, newest), oldest, newest };
  }

  /** Whether the instance is opened at a level below the one it could
   *  be opened at now: it ends when it is settled, as one whose memory
   *  has grown, and the next is opened at the level (contract 10 §6.3,
   *  step 5). */
  #behind(): boolean {
    return this.#levels !== null && this.#levels.at < Math.min(this.#level(), this.#levels.newest);
  }

  /** Says the build of the instance, the level it is opened at and the
   *  levels of the build to the registry, when one of them is not what
   *  the object last said (contract 10 §6.3): as `name`, the shard
   *  `shard` of the namespace. Nothing waits for it, and what fails is
   *  said again by the next commit. */
  #say(shard: number, name: string): void {
    if (this.#levels === null) return;
    const sql = this.ctx.storage.sql;
    if (this.#built === undefined) {
      const there = sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", LEVEL).toArray().length > 0;
      const [row] = there ? sql.exec<{ value: string }>(`SELECT value FROM ${LEVEL} WHERE n = 1`).toArray() : [];
      this.#built = row?.value ?? null;
    }
    const { at, oldest, newest } = this.#levels;
    const now = `${BUILD} ${at} ${oldest} ${newest}`;
    if (this.#built === now) return;
    // Not said again while this is on its way.
    const before = this.#built;
    this.#built = now;
    const written = this.env.REGISTRY.prepare(
      "INSERT INTO shard_builds (namespace, shard, build, level, oldest, newest, at) SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7 " +
        "WHERE EXISTS (SELECT 1 FROM shards WHERE namespace = ?1 AND number = ?2 AND object = ?8) " +
        "ON CONFLICT (namespace, shard) DO UPDATE SET build = excluded.build, level = excluded.level, oldest = excluded.oldest, newest = excluded.newest, at = excluded.at " +
        "WHERE excluded.at >= shard_builds.at",
    )
      .bind(NAMESPACE, shard, BUILD, at, oldest, newest, Date.now(), name)
      .run()
      .then(
        () => {
          sql.exec(`CREATE TABLE IF NOT EXISTS ${LEVEL} (n INTEGER PRIMARY KEY, value)`);
          sql.exec(`INSERT OR REPLACE INTO ${LEVEL} (n, value) VALUES (1, ?1)`, now);
        },
        () => {
          if (this.#built === now) this.#built = before;
          this.#silent = Date.now() + 1_000;
        },
      )
      .catch(() => {});
    this.ctx.waitUntil(written);
  }

  /** When the object last ended itself at the ceiling, in this life or
   *  one before it; 0 if it never did. */
  #ceiled(): number {
    if (this.#ceiledAt === undefined) {
      const sql = this.ctx.storage.sql;
      const there = sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", RECYCLED).toArray().length > 0;
      const [row] = there ? sql.exec<{ at: number }>(`SELECT at FROM ${RECYCLED} WHERE n = 0`).toArray() : [];
      this.#ceiledAt = row?.at ?? 0;
    }
    return this.#ceiledAt;
  }

  /** Whether nothing waits for the shard or for the object: no event,
   *  no commit, no actor's end and no pump. */
  #quiet(): boolean {
    return (
      this.#waiting === 0 &&
      this.#pumping === null &&
      this.#committed.length === 0 &&
      this.#idle.length === 0 &&
      this.#asked.size === 0 &&
      this.#requests.size === 0 &&
      this.#wanted.size === 0 &&
      this.#following === null &&
      this.#releasing === 0 &&
      this.#applied.length === 0 &&
      this.#answers.size === 0
    );
  }

  /** Starts the pump if it does not run, and gives it. A pump that
   *  waits for a timeout goes on at once. */
  #pump(): Promise<void> {
    this.#wake?.();
    this.#poked = true;
    this.#pumping ??= this.#slices().finally(() => {
      this.#pumping = null;
      // Asked for after its last look and before it was gone.
      if (this.#poked && this.#runtime !== null) void this.#pump();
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
      this.#poked = false;
      const runtime = this.#runtime;
      if (runtime === null) return;
      const store = runtime.store;
      const commits = store.commits;
      let result: number;
      let timer = -1;
      try {
        // A shard the pump runs has a host that gives it the modules
        // it asks for (contract 07 §3.10).
        if (!this.#fetches) this.#fetches = runtime.takes("fetching", new Uint8Array([1]))[0] >= 0;
        this.#traced(runtime);
        runtime.advance(Date.now());
        result = runtime.run();
        this.slices += 1;
        // Nothing is runnable, and an input may still be open.
        if (result === 0 && store.commits === commits && this.#committed.length > 0) {
          result = Math.min(runtime.persist(), 0);
        }
        if (result === 0) timer = runtime.next_timer();
        this.#crowd(this.#load(), Date.now());
        this.#traced(runtime);
        // After the commit, and after `stopped` too: what was committed
        // before may leave (contract 07 §3.6).
        this.#news(runtime);
        this.#begin();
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
      // What the commit left for other shards is asked for and sent
      // (contract 08 §11.1), before the alarm is armed: a channel that
      // has something to send needs the object by a time of its own.
      if (committed || result === 0) {
        this.#carry(runtime);
        if (this.#runtime !== runtime) return;
        this.#report(runtime);
      }
      // The alarm is armed before anybody is told of a commit, so that
      // it outlives an object that ends right after the answer
      // (contract 07 §6.2): for the first timeout, in memory or in
      // `due`, and none without one, when nothing is runnable; for now
      // when something is, so that a later life goes on with it
      // (specification §9.5). An alarm due by now is enough for that.
      let arming: Promise<void> | null = null;
      if (result === 0) arming = this.#arm(this.#due(timer));
      else if (committed && !(this.#armed != null && this.#armed <= Date.now())) arming = this.#arm(Date.now());
      if (committed || result === 0) for (const waiter of this.#committed.splice(0)) waiter.resolve();
      if (result === 0) {
        for (const waiter of [...this.#idle.splice(0), ...this.#applied.splice(0)]) waiter.resolve();
        await arming;
        if (this.#runtime !== runtime) return;
        // Whoever was told here may have given an input while the alarm
        // was armed, a batch that was held above all: its call of the
        // pump found this one, which is not to end without running it.
        if (this.#poked) continue;
        // A memory that has grown far past what is alive is given back:
        // the alarm ends the object when nothing waits for it, and one
        // that found something waiting is armed again here. Not while a
        // request waits for its actor, which may be for long: the alarm
        // stays armed for the shard's timers, and the idle pump after
        // the request has ended arms it for now.
        if ((this.#grown(runtime) !== null || this.#behind()) && this.#asked.size === 0 && this.#requests.size === 0 && this.#wanted.size === 0) {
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
        // The answer to a batch: its sender, and the mark.
        const peer = view.getUint32(at + 1, true);
        const [incarnation, then] = uleb(records, at + 5);
        const [number, next] = uleb(records, then);
        at = next;
        const waiters = this.#answers.get(peer);
        waiters?.shift()?.resolve([incarnation, number]);
        if (waiters?.length === 0) this.#answers.delete(peer);
        for (const waiter of this.#applied.splice(0)) waiter.resolve();
        continue;
      }
      if (records[at] === WANTED) {
        // An actor waits for a module in its turn (contract 05 §10):
        // it is fetched, once for all that wait for it.
        const identity = hex(records.subarray(at + 1, at + 33));
        at += 33;
        this.fetched.wanted += 1;
        if (!this.#wanted.has(identity)) {
          const fetch: Promise<void> = this.#fetch(runtime, identity).finally(() => {
            if (this.#wanted.get(identity) === fetch) this.#wanted.delete(identity);
          });
          this.#wanted.set(identity, fetch);
          this.ctx.waitUntil(fetch);
        }
        continue;
      }
      if (records[at] === UNWANTED) {
        // What the host holds of the request is dropped, and what can
        // be ended of it is (contract 09 §9.4).
        const held = this.#requests.get(view.getBigUint64(at + 1, true));
        if (held !== undefined) {
          this.#requests.delete(held.call.reference);
          this.made.unwanted += 1;
          held.abort.abort();
        }
        at += 9;
        continue;
      }
      if (records[at] === REQUESTED) {
        // A request of an actor to the host, which its commit let out
        // (contract 09 §9.3): it waits here for its turn.
        const [call, next] = requested(records, at);
        this.#requests.set(call.reference, { call, abort: new AbortController(), under_way: false });
        this.made.taken += 1;
        at = next;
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

  /** Begins the requests that wait, as many as may be under way at
   *  once (contract 09 §6): in the order they were taken. */
  #begin(): void {
    let waits = 0;
    for (const held of this.#requests.values()) {
      if (held.under_way) continue;
      if (this.#under_way >= REQUESTS_AT_ONCE) {
        waits += 1;
        continue;
      }
      held.under_way = true;
      this.#under_way += 1;
      // By when the object must be awake again for it: the pump arms
      // the alarm with this, before anybody is told of the commit.
      const by = Date.now() + REQUEST_ALARM_MS;
      if (this.#calling === null || this.#calling > by) this.#calling = by;
      this.made.most = Math.max(this.made.most, this.#under_way);
      this.ctx.waitUntil(this.#request(held.call, held.abort.signal));
    }
    this.made.waited = Math.max(this.made.waited, waits);
  }

  /** Counts a request the host is about to act on under the quotas of
   *  its namespace (contract 10 §2.1): null if it may be made, and the
   *  reason it is answered with otherwise, `unavailable` when the
   *  counter was not reached. */
  async #counted(call: Call): Promise<"quota" | "unavailable" | null> {
    const binding = this.#bound[call.name]?.binding;
    const as = countedAs(call, this.#table.get(call.name), binding !== undefined && (this.env as unknown as Record<string, unknown>)[binding] !== undefined);
    if (as === null) return null;
    const counter = this.env.QUOTAS.get(this.env.QUOTAS.idFromName(NAMESPACE));
    try {
      if ((await this.#shares.use(counter, as.calls, "")) !== null) return "quota";
      if (as.names !== null && (await this.#shares.name(counter, ...as.names)) !== null) return "quota";
      return null;
    } catch {
      return "unavailable";
    }
  }

  /** For a test: whether the next mishap is `step`, which is then done
   *  with; and the end of the object at a step. */
  #mishap(step: Mishap): boolean {
    if (this.#mishaps[0] !== step) return false;
    this.#mishaps.shift();
    return true;
  }
  async #end(step: Mishap): Promise<void> {
    if (!this.#mishap(step)) return;
    this.#drop("ended by a test");
    await this.ctx.storage.sync();
    this.ctx.abort("ended by a test");
  }

  /** One request, from the alarm that outlives it to the commit of its
   *  result (contract 09 §9.4). A request that is made once at most is
   *  marked begun first, and made only when the mark is committed and
   *  the request is still there. The result is an input of the shard,
   *  whose commit is waited for. An instance that is dropped under it
   *  takes it along: the next life is given what is still to do. */
  async #request(call: Call, signal: AbortSignal): Promise<void> {
    const runtime = this.#runtime;
    const reference = new Uint8Array(BigUint64Array.of(call.reference).buffer);
    // Whether the request is still this life's to answer.
    const wanted = (): boolean => this.#runtime === runtime && this.#requests.has(call.reference);
    const input = async (name: "begun" | "result", bytes: Uint8Array): Promise<Uint8Array | null> => {
      let refusal: Given | undefined;
      const output = this.#input(name, bytes, (refused) => (refusal = refused));
      if (output === null) {
        if (this.#runtime === runtime) console.error(`${name} of a request was refused: ${refusal?.result}`);
        return null;
      }
      if (name === "result") await this.#end("end-given");
      await this.#wait<void>((waiter) => this.#committed.push(waiter));
      return output;
    };
    // The input of `result`: the Reference, and the document after its length.
    const framed = (document: Uint8Array): Uint8Array => {
      const head = Uint8Array.from([...reference, ...ulebOf(BigInt(document.length))]);
      const whole = new Uint8Array(head.length + document.length);
      whole.set(head);
      whole.set(document, head.length);
      return whole;
    };
    try {
      // The alarm before the request: an object that ends with it
      // under way is brought back, and is given it again.
      const by = this.#calling;
      if (by !== null && (this.#armed == null || this.#armed > by)) await this.#arm(by);
      await this.#end("end-taken");
      if (!wanted()) return;
      // The quotas, before the host acts, and for a request that is
      // made once before it says that it makes it (contract 10 §2.2).
      const over = await this.#counted(call);
      if (!wanted()) return;
      if (over === null && call.class === ONCE) {
        const there = await input("begun", reference);
        if (there === null || there[0] !== 1 || !wanted()) return;
        this.made.begun += 1;
        await this.#end("end-begun");
      }
      // What was waited for may have ended the request.
      if (!wanted()) return;
      let result: unknown;
      if (over !== null) {
        this.made.over += 1;
        result = refused(over);
      } else if (this.#mishap("fail")) result = refused("unavailable");
      else {
        if (this.#mishap("slow")) {
          await scheduler.wait(SLOW_MS);
          if (!wanted()) return;
        }
        this.made.asked += 1;
        // A call of a binding cannot be ended: one that is no longer
        // wanted is left, so that it holds no place among the six.
        const left = new Promise<null>((leave) => signal.addEventListener("abort", () => leave(null), { once: true }));
        result = await Promise.race([
          make(call, this.#table.get(call.name), this.#bound[call.name], this.env as unknown as Record<string, unknown>, this.ctx.exports as unknown as Record<string, unknown>, keyOf(this.ctx.id.toString(), this.#number, call), signal),
          left,
        ]);
      }
      await this.#end("end-made");
      if (!wanted()) {
        this.made.late += 1;
        return;
      }
      let document: Uint8Array;
      try {
        document = encode(result);
      } catch (error) {
        document = encode(failed(error));
      }
      let delivered = await input("result", framed(document));
      // What the shard does not take as a term is a failure of the
      // service to the actor, which is not left without its reply.
      if (delivered === null && this.#runtime === runtime) {
        const said = encode(failed("the result is no term the shard takes"));
        delivered = await input("result", framed(said));
      }
      if (delivered?.[0] === 1) this.made.answered += 1;
      else this.made.late += 1;
      await this.#end("end-answered");
      // For a test: the result once more, which the shard has no
      // request for any more.
      if (delivered !== null && wanted() && this.#mishap("twice")) {
        const again = await input("result", framed(document));
        if (again?.[0] === 1) console.error("a result was delivered twice");
      }
    } catch (error) {
      // The instance was dropped under the request.
      if (!(error instanceof Failed)) this.#drop(trapped(error));
    } finally {
      if (this.#runtime === runtime) {
        this.#requests.delete(call.reference);
        this.#under_way -= 1;
        if (this.#under_way === 0) this.#calling = null;
        this.#begin();
      }
    }
  }

  /** For a test: what happens to the next requests (`Mishap`). */
  async mishaps(mishaps: Mishap[]): Promise<void> {
    this.#mishaps = mishaps;
  }

  /** Drops the instance with everything that was not let out, and fails
   *  whoever waits for something of it (contract 07 §6.4). */
  #drop(why: string): void {
    this.#runtime = null;
    this.#tracedIn = null;
    this.#opened = false;
    this.#given = [];
    this.#staged = [];
    this.#held.clear();
    this.#rows.clear();
    this.#fetches = false;
    this.#wanted.clear();
    this.#told.clear();
    this.#release = 0;
    this.#levels = null;
    this.#resources = null;
    this.#binding = null;
    // The requests go with the instance: the next life is given those
    // that are still to do (contract 09 §9.4).
    for (const held of this.#requests.values()) held.abort.abort();
    this.#requests.clear();
    this.#under_way = 0;
    this.#calling = null;
    this.#loaded.clear();
    this.#wake?.();
    const lost = new Failed(why);
    const answers = [...this.#answers.values()].flat();
    for (const waiter of [...this.#committed.splice(0), ...this.#idle.splice(0), ...this.#applied.splice(0), ...this.#asked.values(), ...answers]) {
      waiter.reject(lost);
    }
    this.#asked.clear();
    this.#answers.clear();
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

  /** What the shard says of its load, if there is one in memory that
   *  can say. Nothing is activated for it. */
  #load(): Load | null {
    const runtime = this.#runtime;
    if (runtime === null) return null;
    let result: number;
    let output: Uint8Array;
    try {
      [result, output] = runtime.gives("busy");
    } catch {
      return null;
    }
    if (result < 0) return null;
    const [runnable, after] = uleb(output, 0);
    const since = Number(new DataView(output.buffer, output.byteOffset + after, 8).getBigInt64(0, true));
    let at = after + 8;
    const count = (): number => {
      const [value, next] = uleb(output, at);
      at = next;
      return Number(value);
    };
    return { runnable: Number(runnable), since, requests: count(), refused: count(), dropped_full: count(), dropped_bad: count() };
  }

  /** Whether the shard is overloaded (contract 10 §3.2): the actor
   *  that has been runnable longest has had no slice for `wait`, and
   *  until that is less than `clear`. A shard that is not in memory is
   *  not, and is not woken to say so. No state of it is stored. */
  #strained(): boolean {
    const load = this.#load();
    const now = Date.now();
    this.#crowd(load, now);
    const since = load?.since ?? -1;
    const lag = since < 0 ? -1 : now - since;
    const crowded = this.#crowded !== null && now - this.#crowded >= this.#strain.clear;
    if (lag > this.#strain.wait || crowded) this.#overloaded = true;
    else if (lag < this.#strain.clear && this.#crowded === null) this.#overloaded = false;
    return this.#overloaded;
  }

  /** Notes whether the runnable actors are as many as the mark: the
   *  pump looks after every slice, so that "for all of `clear`" is of
   *  every slice in it. */
  #crowd(load: Load | null, now: number): void {
    if (load === null || load.runnable < this.#strain.runnable) this.#crowded = null;
    else this.#crowded ??= now;
  }

  /** An answer to the gateway, with whether the shard is overloaded. */
  #saying<T extends object>(answer: T, outside: boolean): T & { busy?: true } {
    return outside && this.#strained() ? { ...answer, busy: true } : answer;
  }

  /** The answer to what the gateway asks of a shard that is overloaded
   *  (contract 10 §3.3), or null: nothing was done, and no row made. */
  #turn(outside: boolean): Given | null {
    if (!outside || !this.#strained()) return null;
    this.turned += 1;
    return { result: LOADED, output: new Uint8Array(), busy: true };
  }

  /** `spawn`, `send` or `whereis` of a shard that the pump runs. It is
   *  answered when the transaction that holds the input is committed,
   *  and not before: nobody is told of an input that may be lost
   *  (contract 07 §6.2). The gate of the object holds the answer until
   *  that commit is durable (`platform.md` §7.1). */
  async give(name: "spawn" | "start" | "send" | "whereis", input: Uint8Array, end = false, release = 0, outside = false): Promise<Given> {
    const turned = this.#turn(outside);
    if (turned !== null) return turned;
    await this.#toward(release);
    let answer: Given | undefined;
    const output = this.#input(name, input, (refused) => (answer = refused));
    if (output === null) return this.#saying(answer!, outside);
    await this.#wait<void>((waiter) => this.#committed.push(waiter));
    // For a test: the object is ended as soon as the input is
    // committed, with what was written waited for.
    if (end) {
      this.#drop("ended by a test");
      await this.ctx.storage.sync();
      this.ctx.abort("ended by a test");
    }
    return this.#saying({ result: output.length, output }, outside);
  }

  /** What the actor `serial` of the shard is, or the shard with the
   *  serial 0 (the output of `ravm_inspect`, contract 10 §4.5). It is
   *  no input: nothing is waited for but a recovery. An actor that had to be read for
   *  it and could not ends by that, and the transaction this leaves
   *  open is the pump's (contract 07 §6.2). */
  async inspect(serial: bigint, release = 0, outside = false): Promise<Given> {
    const turned = this.#turn(outside);
    if (turned !== null) return turned;
    await this.#toward(release);
    const input = new Uint8Array(8);
    new DataView(input.buffer).setBigUint64(0, serial, true);
    let answer: Given | undefined;
    let output = this.#input("inspect", input, (refused) => (answer = refused));
    // A shard that recovers says nothing yet: the pump brings it
    // through, in a commit or in several, and it is asked again after
    // each. One that does not come through in many says that it is busy.
    for (let commits = 0; commits < 64 && output === null && answer!.result === BUSY && this.#runtime !== null; commits += 1) {
      await this.#wait<void>((waiter) => this.#committed.push(waiter));
      output = this.#input("inspect", input, (refused) => (answer = refused));
    }
    // An actor that was read for the question is dropped again by the
    // rule of the shard, which its next slice applies (contract 06 §8);
    // one that could not be read left a transaction open (07 §6.2).
    if (this.#runtime !== null && (serial !== 0n || output === null)) void this.#pump();
    if (output !== null) return this.#saying({ result: output.length, output }, outside);
    return this.#saying(answer!, outside);
  }

  /** A root actor without a name, placed here by the gateway (the input
   *  of `ravm_spawn`): refused with [`FULL`] from the mark on, whatever
   *  the gateway knew of this shard's fill (specification §10.6). An
   *  actor that is spawned by another, or started under a name, is not
   *  asked this. */
  async place(input: Uint8Array, by: "spawn" | "start" = "spawn", release = 0): Promise<Given> {
    const turned = this.#turn(true);
    if (turned !== null) return turned;
    await this.#toward(release);
    // An activation that fails has spawned nothing, and says so: a call
    // that fails at the gateway is one that may have.
    let active: boolean;
    try {
      active = this.#activate() && this.#opened;
    } catch {
      return { result: BAD_STATE, output: new Uint8Array() };
    }
    const runtime = active ? this.#runtime : null;
    if (runtime !== null) {
      let fill: Fill | null = null;
      try {
        fill = this.#fill(runtime);
      } catch {
        // A shard that cannot say is asked to spawn, and says why not.
      }
      if (fill !== null && fill.fill >= ROOM) {
        this.#report(runtime);
        return { result: FULL, output: new Uint8Array() };
      }
    }
    return this.give(by, input, false, 0, true);
  }

  /** A request: an actor is spawned from outside (the input of
   *  `ravm_spawn`), and the answer is how it ended, which is told when
   *  the transaction it ended in is committed. With it, how many slices
   *  the shard ran meanwhile and how long that took by the clock. */
  async request(input: Uint8Array, by: "spawn" | "start" = "spawn", release = 0, outside = false): Promise<Given | Asked> {
    const turned = this.#turn(outside);
    if (turned !== null) return turned;
    await this.#toward(release);
    let answer: Given | undefined;
    const began = Date.now();
    const slices = this.slices;
    const output = this.#input(by, input, (refused) => (answer = refused));
    if (output === null) return this.#saying(answer!, outside);
    // The store of the instance that took the request: the instance may
    // be dropped before the answer is put together.
    const store = this.#runtime?.store;
    const serial = new DataView(output.buffer, output.byteOffset).getBigUint64(0, true);
    const ended = await this.#wait<Ended>((waiter) => this.#asked.set(serial, waiter));
    const asked: Asked = {
      result: 0,
      serial: serial.toString(),
      ...ended,
      slices: this.slices - slices,
      ms: Date.now() - began,
      fuse: store?.probe?.fuse ?? null,
      memory: this.memory,
    };
    return this.#saying(asked, outside);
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
    // Or the deployment has a level the instance is not opened at.
    let restart: "ceiling" | "floor" | "level" | null = null;
    if (this.#restart && this.#runtime !== null && this.#opened) restart = this.#grown(this.#runtime) ?? (this.#behind() ? "level" : null);
    this.#restart = false;
    if (restart !== null && this.#quiet()) {
      rung.restarted = true;
      if (restart === "ceiling") {
        console.warn(`the object ends itself at ${this.#runtime!.memory_bytes()} bytes of memory, with what is alive in it`);
        const sql = this.ctx.storage.sql;
        this.ctx.storage.transactionSync(() => {
          sql.exec(`CREATE TABLE IF NOT EXISTS ${RECYCLED} (n INTEGER PRIMARY KEY, at INTEGER NOT NULL)`);
          sql.exec(`INSERT OR REPLACE INTO ${RECYCLED} (n, at) VALUES (0, ?1)`, Date.now());
        });
      }
      this.#drop("the object ends itself to give its memory back");
      await this.ctx.storage.setAlarm(Date.now());
      await this.ctx.storage.sync();
      this.ctx.abort("the object ends itself to give its memory back");
      return;
    }
    // A channel whose call is under way has its own time to give it up
    // by: its alarm is not rung again at once.
    for (const [peer, guard] of this.#guards) {
      if (guard <= rung.fired && this.#channels.get(peer)?.busy === true) this.#guards.set(peer, rung.fired + AGAIN_ALARM_MS);
    }
    // And so have the requests under way, which this memory still has.
    if (this.#calling !== null && this.#calling <= rung.fired) this.#calling = rung.fired + REQUEST_ALARM_MS;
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
    volatile: number | null;
    mark: Mark;
    build: string;
    format: number | null;
    level: { told: number; at: number | null; oldest: number | null; newest: number | null };
    fill: Fill | null;
    reported: number | null;
    release: number;
    follows: { came: number; failed: number; why: string | null };
    fetched: { wanted: number; held: number; absent: number; releases: number; modules: number };
    restart: boolean;
    carried: Carried;
    made: Made;
    load: (Load & { overloaded: boolean; turned: number; crowded_ms: number | null; marks: Strain }) | null;
    channels: { dropped: string; rejected: string; peers: number[]; guards: number; stalled: { peer: number; since: number; failures: number }[]; unknown: number[] };
    written: { rows_written: number; rows_read: number; commits: number } | null;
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
      volatile: runtime?.counted()?.volatile ?? null,
      mark: this.#mark,
      build: BUILD,
      level: { told: this.#level(), ...(this.#levels ?? { at: null, oldest: null, newest: null }) },
      format: this.#format(),
      fill: runtime === null ? null : this.#fill(runtime),
      reported: this.#reported ?? null,
      release: this.#release,
      follows: this.follows,
      fetched: this.fetched,
      restart: this.#restart,
      carried: this.carried,
      made: this.made,
      // What the shard says of its load, and what this memory refused
      // of the gateway's for it (contract 10 §3).
      load: ((load) =>
        load === null ? null : { ...load, overloaded: this.#strained(), turned: this.turned, crowded_ms: this.#crowded === null ? null : Date.now() - this.#crowded, marks: this.#strain })(this.#load()),
      channels: {
        dropped: this.#dropped[0].toString(),
        rejected: this.#dropped[1].toString(),
        peers: [...this.#guards.keys()],
        guards: this.#guards.size,
        // The shards that were not reached by the last call, and since
        // when: how a disruption is seen from outside (specification
        // §10.4). Those no object is known for are not called at all.
        // A channel nothing is sent on is none of them: an instance
        // that was dropped may have left it with nothing to send.
        stalled: [...this.#channels].flatMap(([peer, { busy, since, failures }]) => (busy && since !== undefined ? [{ peer, since, failures }] : [])),
        unknown: [...this.#unknown],
      },
      written:
        this.#runtime === null
          ? null
          : { rows_written: this.#runtime.store.rows_written, rows_read: this.#runtime.store.rows_read, commits: this.#runtime.store.commits },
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

  /** What the shard is traced by, as the table says it for every life
   *  of the object. */
  #wantsTrace(): Uint8Array | null {
    if (this.#tracing === undefined) {
      const sql = this.ctx.storage.sql;
      const there = sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", TRACING).toArray().length > 0;
      const [row] = there ? sql.exec<{ bytes: ArrayBuffer }>(`SELECT bytes FROM ${TRACING} WHERE n = 0`).toArray() : [];
      this.#tracing = row === undefined ? null : new Uint8Array(row.bytes);
    }
    return this.#tracing;
  }

  /** Tells an instance that was not told what the shard is traced by,
   *  and takes the records it has made (contract 10 §5.2): a call that
   *  is no input and opens no transaction. */
  #traced(runtime: Runtime): void {
    const wanted = this.#wantsTrace();
    if (wanted === null || !this.#opened) return;
    try {
      if (this.#tracedIn !== runtime) {
        if (runtime.takes("tracing", wanted)[0] < 0) return;
        this.#tracedIn = runtime;
      }
      const [result, output] = runtime.gives("trace");
      if (result <= 0) return;
      const [lost, at] = uleb(output, 0);
      this.#traceLost.records += lost;
      if (at >= output.length) return;
      const records = output.slice(at);
      this.#traces.push(records);
      this.#traceBytes += records.length;
      while (this.#traceBytes > TRACE_BYTES && this.#traces.length > 1) {
        const oldest = this.#traces.shift()!;
        this.#traceBytes -= oldest.length;
        this.#traceLost.bytes += oldest.length;
      }
    } catch {
      // The module trapped: the pump finds and reports it.
    }
  }

  /** Turns the trace of the shard on and off (contract 10 §5.1), for
   *  this life of the object and those after it: `what` is the set of
   *  kinds, 0 for none, and `only` the actors that are traced alone.
   *  What was held of a trace before is forgotten. */
  async tracing(what: number, only: bigint[]): Promise<{ what: number; only: number }> {
    const input = tracingOf(what, only);
    const sql = this.ctx.storage.sql;
    this.ctx.storage.transactionSync(() => {
      sql.exec(`CREATE TABLE IF NOT EXISTS ${TRACING} (n INTEGER PRIMARY KEY, bytes BLOB NOT NULL)`);
      sql.exec(`DELETE FROM ${TRACING}`);
      if (what !== 0) sql.exec(`INSERT INTO ${TRACING} (n, bytes) VALUES (0, ?1)`, input);
    });
    this.#tracing = what === 0 ? null : input;
    this.#tracedIn = null;
    this.#forget();
    // An instance that runs is told at once, a trace that ends too.
    if (this.#activate() && this.#opened) {
      const runtime = this.#runtime!;
      try {
        // What the shard holds is of the trace before, and goes with it.
        runtime.gives("trace");
        if (what === 0) runtime.takes("tracing", input);
        else this.#traced(runtime);
      } catch {
        // The module trapped: the pump finds and reports it.
      }
    }
    return { what, only: only.length };
  }

  /** Forgets what is held of a trace. */
  #forget(): void {
    this.#traces = [];
    this.#traceBytes = 0;
    this.#traceLost = { records: 0n, bytes: 0 };
  }

  /** The oldest records of the trace that were not read yet, which are
   *  forgotten: for an operator alone, since they are of turns that did
   *  not commit too (contract 10 §5.2). One answer has `TRACE_ANSWER`
   *  bytes of records or one piece that is larger, so that a long trace
   *  is not made into objects at once in the memory its shard has; `more`
   *  says that records are left. `lost` is what the shard dropped, in
   *  records, and `lost_bytes` what the object dropped of what it
   *  held, both since the last answer. */
  async trace(): Promise<{ tracing: boolean; lost: number; lost_bytes: number; records: Traced[]; more: boolean }> {
    const wanted = this.#wantsTrace();
    if (wanted !== null && this.#activate() && this.#opened) this.#traced(this.#runtime!);
    const records: Traced[] = [];
    for (let bytes = 0; this.#traces.length > 0 && (bytes === 0 || bytes + this.#traces[0]!.length <= TRACE_ANSWER); ) {
      const piece = this.#traces.shift()!;
      bytes += piece.length;
      this.#traceBytes -= piece.length;
      for (const record of traced(piece)) records.push(record);
    }
    const lost = this.#traceLost;
    this.#traceLost = { records: 0n, bytes: 0 };
    return { tracing: wanted !== null, lost: Number(lost.records), lost_bytes: lost.bytes, records, more: this.#traces.length > 0 };
  }

  /** For a test: the marks a shard is overloaded by. */
  async strain(strain: Strain): Promise<void> {
    this.#strain = strain;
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
   *  it: the calls are those of the tape and no others.
   *
   *  The tape of several shards has the steps of one life of a shard
   *  among those of the others (`npm run plans`): with `life` the
   *  instance is kept for the next script, `"first"` beginning one and
   *  `"next"` going on with the one that is kept. `null` is answered if
   *  there is none: the object lost its memory since, and the life with
   *  it. */
  async script(steps: Step[], life?: "first" | "next"): Promise<Stepped[] | null> {
    this.#drop("a script takes the place of the instance");
    const kept = life === "next" ? this.#scripted : null;
    this.#scripted = null;
    if (life === "next" && kept === null) return null;
    // The random bytes of a tape are those of the runtime without Wasm.
    const runtime = kept ?? new Runtime(module, this.ctx.storage, 0n);
    const store = runtime.store;
    const tested = (store.probe ??= probe());
    if (life !== undefined) this.#scripted = runtime;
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
        this.#scripted = null;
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
    this.#scripted = null;
    this.#forget();
    this.#tracing = undefined;
    this.#ceiledAt = undefined;
    this.#levelTold = undefined;
    this.#built = undefined;
    this.#ballast.length = 0;
    this.#peers = null;
    this.#channels.clear();
    this.#guards.clear();
    this.#unknown.clear();
    this.#faults = [];
    this.#reported = undefined;
    this.#again = 0;
    Object.assign(this.follows, { came: 0, failed: 0, why: null });
    Object.assign(this.fetched, { wanted: 0, held: 0, absent: 0, releases: 0, modules: 0 });
    this.#armed = null;
    await this.ctx.storage.deleteAlarm();
    await this.ctx.storage.deleteAll();
  }
}
