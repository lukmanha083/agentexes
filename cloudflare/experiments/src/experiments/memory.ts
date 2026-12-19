import { type Experiment, type Measured, type Step, one, said, whole } from "../experiment";
import fill from "../runtime/fill.wasm";
import { memory, object } from "./busy";

const MIB = 1024 * 1024;
/** Pages of Wasm memory in a mebibyte. */
const PAGES = 16;

const PARTS = ["wasm", "heap", "program"] as const;

function notes(state: DurableObjectState): SqlStorage {
  state.storage.sql.exec("CREATE TABLE IF NOT EXISTS reached (n INTEGER PRIMARY KEY, mib INTEGER, what TEXT)");
  return state.storage.sql;
}

const steps: Record<string, Step> = {
  /** Takes memory, `step_mib` at a time, until it is refused or has
   *  `most_mib`, and writes down how far it is after each, durably: what
   *  is left to read if the object is ended.
   *
   *  `wasm` grows the memory of a Wasm instance and writes to what it
   *  got; `heap` makes arrays of bytes; `program` runs a program in Wasm
   *  that asks its allocator, as the runtime would, in one go. */
  async take(state, params) {
    const part = one(params, "part", PARTS);
    const step = Number(params.step_mib);
    const most = Number(params.most_mib);
    const sql = notes(state);
    const note = async (mib: number, what: string) => {
      sql.exec("INSERT INTO reached (mib, what) VALUES (?, ?)", mib, what);
      await state.storage.sync();
    };
    await note(0, `${memory()}/${object(state)}`);

    if (part === "program") {
      const instance = new WebAssembly.Instance(fill, {});
      const given = (instance.exports.main as (argc: number, argv: number) => number)(0, 0);
      const mib = Math.floor((instance.exports.memory as WebAssembly.Memory).buffer.byteLength / MIB);
      await note(mib, `the program was given ${given} MiB`);
      return { reached_mib: mib, ended: `the program was given ${given} MiB` };
    }

    const held: Uint8Array[] = [];
    const grown = part === "wasm" ? (new WebAssembly.Instance(fill, {}).exports.memory as WebAssembly.Memory) : undefined;
    let mib = 0;
    while (mib < most) {
      const more = Math.min(step, most - mib);
      try {
        if (grown === undefined) {
          held.push(new Uint8Array(more * MIB).fill(1));
        } else {
          const from = grown.buffer.byteLength;
          grown.grow(more * PAGES);
          new Uint8Array(grown.buffer, from).fill(1);
        }
      } catch (thrown) {
        const ended = `refused: ${said(thrown)}`;
        await note(mib, ended);
        return { reached_mib: mib, ended };
      }
      mib += more;
      await note(mib, "held");
    }
    // Holds what it has for `keep_ms`, and writes that down too.
    const keep = Number(params.keep_ms ?? 0);
    if (keep > 0) {
      await scheduler.wait(keep);
      // Named after the wait, so that it is all still held then.
      const has = grown === undefined ? held.reduce((sum, piece) => sum + piece.length, 0) / MIB : grown.buffer.byteLength / MIB;
      await note(mib, `kept for ${keep} ms, and has ${Math.floor(has)} MiB`);
    }
    return { reached_mib: mib, ended: "had all that was asked" };
  },

  /** What was written down, and what the object is now. */
  async reached(state) {
    const rows = notes(state).exec<{ mib: number; what: string }>("SELECT mib, what FROM reached ORDER BY n").toArray();
    return {
      began_as: rows[0]?.what ?? null,
      last_mib: rows[rows.length - 1]?.mib ?? null,
      last_note: rows[rows.length - 1]?.what ?? null,
      notes: rows.length,
      now: `${memory()}/${object(state)}`,
    };
  },
};

/** Fact 9: memory near the limit of an isolate. What taking more than it
 *  allows ends with, how far the object got, and what is left of it. */
export const memory_limit: Experiment = {
  fact: 9,
  about: "Memory near the limit of an isolate: what the failure is, and what is left of the object",
  steps,
  async drive(ask, params) {
    const part = one(params, "part", PARTS);
    const step = whole(params, "step_mib", 8, 64);
    const most = whole(params, "most_mib", 512, 4_000);
    const keep = params.keep_ms === undefined ? 0 : whole(params, "keep_ms", 0, 120_000);
    const measured: Measured = { part, step_mib: step, most_mib: most, keep_ms: keep };
    const began = Date.now();
    try {
      const taken = await ask("take", { part, step_mib: String(step), most_mib: String(most), keep_ms: String(keep) });
      measured.the_event = String(taken.ended);
      measured.reached_mib = taken.reached_mib ?? null;
    } catch (thrown) {
      measured.the_event = `failed: ${said(thrown)}`;
    }
    measured.ms = Date.now() - began;
    const reached = await ask("reached");
    measured.last_mib_written_down = reached.last_mib ?? null;
    measured.last_note = reached.last_note ?? null;
    measured.the_object_is_the_one_that_began = reached.began_as === reached.now;
    measured.the_memory_is_the_one_it_began_in = String(reached.began_as).slice(0, 8) === String(reached.now).slice(0, 8);
    return measured;
  },
};
