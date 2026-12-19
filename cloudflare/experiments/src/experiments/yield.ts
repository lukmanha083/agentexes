import { type Experiment, type Measured, type Step, one, whole } from "../experiment";
import { WAYS, WAY_NAMES, type Way, compute } from "./work";

/** What an object's event that works in slices lets other events of the
 *  object know: the slice it is in, while it runs. */
const working = new WeakMap<DurableObjectState, { slice: number }>();

const steps: Record<string, Step> = {
  /** Works in `slices` slices of `rounds` rounds each, and after each
   *  stops in the way named. */
  async work(state, params) {
    const way = one(params, "way", WAY_NAMES);
    const slices = whole(params, "slices", 100, 100_000);
    const rounds = Number(params.rounds ?? 0);
    state.storage.sql.exec("CREATE TABLE IF NOT EXISTS written (at)");
    const progress = { slice: 0 };
    working.set(state, progress);
    const began = Date.now();
    let sum = 0;
    for (; progress.slice < slices; progress.slice += 1) {
      sum ^= compute(rounds);
      await WAYS[way](state);
    }
    working.delete(state);
    return { clock_ms: Date.now() - began, sum };
  },

  /** Another event: whether the work was going on when it ran, and in
   *  which slice. */
  async ping(state) {
    const progress = working.get(state);
    return { during: progress !== undefined, slice: progress?.slice ?? -1 };
  },
};

/** Fact 3: what it costs an event to stop for a moment in each way, and
 *  whether the object takes in other events while it does. */
export const yielding: Experiment = {
  fact: 3,
  about: "Ways for an event of an object to yield: what each costs, and whether other events are let in",
  steps,
  async drive(ask, params) {
    const ways: Way[] = params.way === undefined ? WAY_NAMES : [one(params, "way", WAY_NAMES)];
    const yields = whole(params, "yields", 1_000, 100_000);
    const slices = whole(params, "slices", 40, 10_000);
    const rounds = whole(params, "rounds", 5_000_000, 1_000_000_000);
    const measured: Measured = { yields, slices, rounds_in_a_slice: rounds };

    // The engine has compiled the work before anything is timed.
    await ask("work", { way: "nothing", slices: "5", rounds: String(rounds) });

    for (const way of ways) {
      // What the stop costs: many of them with no work between.
      let before = Date.now();
      await ask("work", { way, slices: String(yields), rounds: "0" });
      measured[`${way}: ms for ${yields} yields`] = Date.now() - before;

      // Whether others are let in: pings are asked for while slices of
      // real work go on. One that ran during the work says in which slice.
      before = Date.now();
      const work = ask("work", { way, slices: String(slices), rounds: String(rounds) });
      await scheduler.wait(20);
      const pings = await Promise.all([1, 2, 3, 4, 5].map(() => ask("ping")));
      await work;
      measured[`${way}: ms for the work in slices`] = Date.now() - before;
      const during = pings.filter((ping) => ping.during);
      measured[`${way}: pings let in during the work, of 5`] = during.length;
      measured[`${way}: the slice of the first`] = during.length > 0 ? Math.min(...during.map((ping) => ping.slice as number)) : null;
    }
    return measured;
  },
};
