import { Store } from "./store";

/** The number of the boundary this host is written for (contract 07 §1.2). */
export const ABI = 7;

/** A result that ends the life of an instance: an operation of the store
 *  failed (contract 07 §3.7). */
export const STOPPED = -1;
/** A call that the state of the instance does not allow. */
export const BAD_STATE = -2;
/** An input that is not the layout of its call. */
export const BAD_INPUT = -3;
/** `ravm_deliver`: another batch is not yet applied, or the shard
 *  recovers (contract 08 §10.3). */
export const BUSY = -10;
/** `ravm_deliver`: the bytes are not a batch. */
export const BAD_BATCH = -11;
/** The result of a module the runtime does not take (contract 07 §3.7). */
export const BAD_MODULE = -9;

/** The exports that take the bytes of the input buffer and give bytes. */
export const TAKES = ["load", "open", "spawn", "send", "whereis", "acked", "deliver"] as const;
/** The exports that take nothing and give bytes. */
export const GIVES = ["status", "take", "channels", "check_store"] as const;
/** The exports that give a number. */
export const COUNTS = ["advance", "run", "persist", "next_timer"] as const;

type Exports = {
  memory: WebAssembly.Memory;
  ravm_abi(): number;
  ravm_input(length: number): number;
  ravm_output(): number;
  ravm_advance(now: bigint): number;
  ravm_next_timer(): bigint;
  ravm_batch(peer: number): number;
} & Record<`ravm_${(typeof TAKES)[number]}`, (length: number) => number> &
  Record<`ravm_${(typeof GIVES)[number] | "run" | "persist"}`, () => number>;

/** The instance failed: it is to be dropped (contract 07 §6.4). */
export class Failed extends Error {}

/** One instance of the runtime as a Wasm module, over a store: one life
 *  of a shard. What it exports is called here and nowhere else, one call
 *  at a time, and none of its imports waits (contract 07 §6.1). */
export class Runtime {
  readonly store: Store;
  readonly #exports: Exports;

  constructor(module: WebAssembly.Module, storage: DurableObjectStorage) {
    this.store = new Store(storage, () => new Uint8Array(this.#exports.memory.buffer));
    const instance = new WebAssembly.Instance(module, { ravm_host: this.store.imports() });
    this.#exports = instance.exports as unknown as Exports;
    const abi = this.#exports.ravm_abi();
    if (abi !== ABI) throw new Failed(`the module's boundary is number ${abi}, and this host is written for ${ABI}`);
  }

  /** How many bytes the memory of the instance is (specification §7.6). */
  memory_bytes(): number {
    return this.#exports.memory.buffer.byteLength;
  }

  /** The bytes a call left in the output buffer, of which it returned the
   *  length; nothing for a call that was refused. */
  #output(result: number): Uint8Array {
    if (result <= 0) return new Uint8Array();
    // Read again after every call: the memory may have grown.
    const at = this.#exports.ravm_output() >>> 0;
    return new Uint8Array(this.#exports.memory.buffer).slice(at, at + result);
  }

  /** Calls an export that takes `input` and gives bytes: its result, and
   *  what it gave. */
  takes(call: (typeof TAKES)[number], input: Uint8Array): [number, Uint8Array] {
    const at = this.#exports.ravm_input(input.length) >>> 0;
    if (at === 0) throw new Failed("the module gave no input buffer");
    new Uint8Array(this.#exports.memory.buffer).set(input, at);
    const result = this.#exports[`ravm_${call}`](input.length);
    return [result, this.#output(result)];
  }

  /** Calls an export that takes nothing and gives bytes. */
  gives(call: (typeof GIVES)[number]): [number, Uint8Array] {
    const result = this.#exports[`ravm_${call}`]();
    return [result, this.#output(result)];
  }

  /** The batch of the channel to the shard `peer`, or no bytes
   *  (contract 08 §10.1). */
  batch(peer: number): [number, Uint8Array] {
    const result = this.#exports.ravm_batch(peer | 0);
    return [result, this.#output(result)];
  }

  /** Tells the shard the time, in milliseconds. */
  advance(now: number): number {
    return this.#exports.ravm_advance(BigInt(now));
  }

  /** One shard slice. */
  run(): number {
    return this.#exports.ravm_run();
  }

  /** Ends the open transaction if the shard is settled. */
  persist(): number {
    return this.#exports.ravm_persist();
  }

  /** The time at which the first timeout expires, or −1. */
  next_timer(): number {
    return Number(this.#exports.ravm_next_timer());
  }

  /** What the actors in memory hold, in bytes, as the shard counts it
   *  (`ravm_status`, contract 07 §3.5); null if it was refused. */
  held(): number | null {
    return this.counted()?.held ?? null;
  }

  /** The counts of `ravm_status`: the actors that are alive, those in
   *  memory, and what these hold; the part of that which spawning is
   *  held against, the two caps, and the number of the shard; null if it
   *  was refused. */
  counted(): { actors: number; in_memory: number; held: number; admitted: number; max_actors: number; shard_bytes: number; shard: number } | null {
    const [result, status] = this.gives("status");
    if (result < 0) return null;
    // Two counts, three flags and five counts.
    let at = 0;
    const uleb = (): number => {
      let value = 0;
      for (let shift = 1; ; shift *= 128) {
        const byte = status[at++];
        if (byte === undefined) throw new Failed("a status that ends too soon");
        value += (byte & 0x7f) * shift;
        if (byte < 0x80) return value;
      }
    };
    const actors = uleb();
    const in_memory = uleb();
    at += 3;
    return { actors, in_memory, held: uleb(), admitted: uleb(), max_actors: uleb(), shard_bytes: uleb(), shard: uleb() };
  }
}
