import { type Experiment, type Measured, type Params, type Step, one, said, spread, whole } from "../experiment";
import fill from "../runtime/fill.wasm";
import { memory, object } from "./busy";

/** Pages of Wasm memory in a mebibyte. */
const PAGES = 16;

/** The Wasm memory an object holds, which goes with the object. */
const of_the_object = new WeakMap<DurableObjectState, WebAssembly.Memory>();
/** The same, held by the code of the Worker under the object's id: it
 *  stays for as long as the isolate does. */
const of_the_module = new Map<string, WebAssembly.Memory>();

/** Counts what was put there, so that no two have one key. */
let taken = 0;

const where = (state: DurableObjectState) => ({ memory: memory(), object: object(state) });

const steps: Record<string, Step> = {
  /** Where the object is, and by which version of the Worker. */
  async who(state, _params, env) {
    return { ...where(state), version: env.VERSION.id };
  },

  /** Ends the object: its memory is lost. */
  async end(state) {
    state.abort("on purpose");
    return {};
  },

  /** Takes `mib` MiB of Wasm memory, writes to it and keeps it. */
  async take(state, params) {
    const grown = new WebAssembly.Instance(fill, {}).exports.memory as WebAssembly.Memory;
    const from = grown.buffer.byteLength;
    grown.grow(Number(params.mib) * PAGES);
    new Uint8Array(grown.buffer, from).fill(1);
    if (params.held_by === "module") of_the_module.set(`${state.id.toString()} ${(taken += 1)}`, grown);
    else of_the_object.set(state, grown);
    return where(state);
  },

  /** Lets go of what the code of the Worker holds for this object. */
  async forget(state) {
    const id = state.id.toString();
    for (const key of of_the_module.keys()) if (key.startsWith(id)) of_the_module.delete(key);
    return {};
  },

  /** An event that only waits. */
  async wait(state, params) {
    await scheduler.wait(Number(params.ms));
    return where(state);
  },
};

/** Fact 8: an object that restarts itself with `abort`. `part=cost`: what
 *  the restart takes, and what it is built in afterwards. `part=memory`:
 *  whether the memory it held is given back, when the object held it and
 *  when the code of the Worker did. `part=others`: what becomes of
 *  another event of the object that was waiting. */
export const restart: Experiment = {
  fact: 8,
  about: "An object that ends itself: what it costs, what is given back, and what other events see",
  steps,
  async drive(ask, params) {
    const part = one(params, "part", ["cost", "memory", "others"]);
    const measured: Measured = { part };
    /** The answer to a step, or what it failed with, and how long it took. */
    const timed = async (step: string, given: Params = {}) => {
      const began = Date.now();
      const answer: Measured = await ask(step, given).catch((thrown) => ({ failed: said(thrown) }));
      return { answer, ms: Date.now() - began };
    };

    if (part === "cost") {
      const times = whole(params, "times", 20, 200);
      const first = await ask("who");
      const plain: number[] = [];
      for (let n = 0; n < times; n += 1) plain.push((await timed("who")).ms);
      const ends: number[] = [];
      const afterwards: number[] = [];
      const said_at_the_end = new Set<string>();
      const memories = new Set([String(first.memory)]);
      const objects = new Set([String(first.object)]);
      let failed_afterwards = 0;
      for (let n = 0; n < times; n += 1) {
        const end = await timed("end");
        ends.push(end.ms);
        said_at_the_end.add(String(end.answer.failed ?? "nothing"));
        const next = await timed("who");
        afterwards.push(next.ms);
        if (next.answer.failed !== undefined) failed_afterwards += 1;
        else {
          memories.add(String(next.answer.memory));
          objects.add(String(next.answer.object));
        }
      }
      Object.assign(
        measured,
        { times },
        spread("ms for a call", plain),
        spread("ms for the call that ends the object", ends),
        spread("ms for the first call afterwards", afterwards),
      );
      measured.the_call_that_ends_it_fails_with = [...said_at_the_end].join(" | ");
      measured.first_calls_afterwards_that_failed = failed_afterwards;
      measured.objects_built = objects.size;
      measured.memories_they_were_built_in = memories.size;
    } else if (part === "memory") {
      const held_by = one(params, "held_by", ["object", "module"]);
      const mib = whole(params, "mib", 100, 180);
      const cycles = whole(params, "cycles", 6, 20);
      Object.assign(measured, { held_by, mib_each_time: mib, cycles });
      const memories = new Set<string>();
      let taken = 0;
      for (let n = 0; n < cycles; n += 1) {
        const took = (await timed("take", { mib: String(mib), held_by })).answer;
        if (took.failed !== undefined) {
          measured.failed_at_cycle = n + 1;
          measured.failed_with = String(took.failed);
          break;
        }
        taken += 1;
        memories.add(String(took.memory));
        await ask("end").catch(() => {});
      }
      measured.times_it_took_the_memory = taken;
      measured.memories_it_was_in = memories.size;
      await ask("forget").catch(() => {});
    } else {
      const waiting = timed("wait", { ms: "5000" });
      await scheduler.wait(500);
      const end = await timed("end");
      const waited = await waiting;
      measured.the_event_that_waited = String(waited.answer.failed ?? "was answered");
      measured.ms_until_it_knew = waited.ms;
      measured.the_event_that_ended_the_object = String(end.answer.failed ?? "was answered");
    }
    return measured;
  },
};
