import { type Experiment, type Measured, type Step, one, peer, whole } from "../experiment";
import { memory } from "./busy";

const NAME = "order";

/** What makes a call large: every second one carries it, with `sizes=mixed`. */
const LARGE = "x".repeat(64 * 1024);

/** The numbers of the calls an object took, in the order it took them. */
const taken = new WeakMap<DurableObjectState, number[]>();

/** How many of `numbers` come after a greater one, and the first of them. */
function late(numbers: number[]): { count: number; first: number } {
  let most = -1;
  let count = 0;
  let first = -1;
  for (const n of numbers) {
    if (n < most) {
      count += 1;
      if (first < 0) first = n;
    }
    most = Math.max(most, n);
  }
  return { count, first };
}

const steps: Record<string, Step> = {
  /** Takes a call. */
  async arrive(state, params) {
    const all = taken.get(state) ?? [];
    taken.set(state, all);
    all.push(Number(params.n));
    return {};
  },

  /** What was taken, held against the order of the numbers. */
  async arrived(state) {
    const all = taken.get(state) ?? [];
    const { count, first } = late(all);
    return {
      arrived: all.length,
      arrived_after_a_later_one: count,
      the_first_such: first,
      memory: memory(),
    };
  },

  /** Calls the other object `count` times without waiting for an answer
   *  between two calls, and asks it what arrived. */
  async send(state, params, env) {
    const count = Number(params.count);
    const far = params.far === "yes";
    const same = peer(state, env, far);
    await same.step(NAME, "arrived", {});
    const answered: number[] = [];
    const calls: Promise<void>[] = [];
    const began = Date.now();
    for (let n = 0; n < count; n += 1) {
      const to = params.stub === "each" ? peer(state, env, far) : same;
      const pad = params.sizes === "mixed" && n % 2 === 0 ? LARGE : "";
      calls.push(to.step(NAME, "arrive", { n: String(n), pad }).then(() => void answered.push(n)));
    }
    await Promise.all(calls);
    const there = await peer(state, env, far).step(NAME, "arrived", {});
    return {
      ...there,
      ms_until_all_were_answered: Date.now() - began,
      answered_after_a_later_one: late(answered).count,
      the_other_is_in_the_memory_of_the_caller: there.memory === memory(),
    };
  },
};

/** Fact 6: in which order calls arrive that were made without waiting for
 *  one another. From an object to another, through one stub or one for
 *  each call, all small or every second one large, to an object near or
 *  far; or from the Worker to the object. */
export const order: Experiment = {
  fact: 6,
  about: "The order in which calls arrive that were sent without waiting for one another",
  steps,
  async drive(ask, params) {
    const from = one(params, "from", ["object", "worker"]);
    const stub = one(params, "stub", ["one", "each"]);
    const sizes = one(params, "sizes", ["same", "mixed"]);
    const far = one(params, "far", ["no", "yes"]);
    const count = whole(params, "count", 500, 900);
    const measured: Measured = { from, sizes, calls: count };
    if (from === "object") {
      Object.assign(measured, { stub, far }, await ask("send", { count: String(count), stub, sizes, far }));
    } else {
      // Every call of the Worker is through a stub of its own.
      await ask("arrived");
      const calls: Promise<Measured>[] = [];
      for (let n = 0; n < count; n += 1) {
        calls.push(ask("arrive", { n: String(n), pad: sizes === "mixed" && n % 2 === 0 ? LARGE : "" }));
      }
      await Promise.all(calls);
      Object.assign(measured, await ask("arrived"));
    }
    delete measured.memory;
    return measured;
  },
};
