import compiled from "./built/timeseries_cf.wasm";
import { Store } from "./store";

const CALLS = ["open", "write", "read", "summaries", "series", "close", "delete"] as const;

type Exports = {
  memory: WebAssembly.Memory;
  ts_input(count: number): number;
  ts_output(): number;
} & Record<`ts_${(typeof CALLS)[number]}`, () => number>;

/** What the caller gave is wrong: nothing was done. */
export class Refused extends Error {
  override name = "Refused";
}

/** `Refusal::Input` of `timeseries-cf`. */
const INPUT = -3;

/** One instance of the database as a Wasm module, open over the SQLite of
 *  an object. What each call takes and gives is told in
 *  `crates/timeseries-cf/src/lib.rs`. */
export class Module {
  readonly store: Store;
  readonly #exports: Exports;

  constructor(sql: SqlStorage) {
    this.store = new Store(sql, () => this.#exports.memory.buffer);
    const instance = new WebAssembly.Instance(compiled, { timeseries_host: this.store.imports() });
    this.#exports = instance.exports as unknown as Exports;
    this.call("open", []);
  }

  /** Throws `Refused` if the input is wrong. Any other error ends the
   *  instance: the transaction is to be undone, and another one opened. */
  call(name: (typeof CALLS)[number], input: ArrayLike<number>): Float64Array {
    const { memory } = this.#exports;
    const at = this.#exports.ts_input(input.length) >>> 0;
    if (at === 0) throw new Error("the module has no memory for the input");
    new Float64Array(memory.buffer, at, input.length).set(input);
    const count = this.#exports[`ts_${name}`]();
    if (count === INPUT) throw new Refused("a number is not whole, or out of range");
    if (count < 0) throw new Error(`the database failed (${count})`, { cause: this.store.failed });
    return new Float64Array(memory.buffer, this.#exports.ts_output() >>> 0, count).slice();
  }
}
