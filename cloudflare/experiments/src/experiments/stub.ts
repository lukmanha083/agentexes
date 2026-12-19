import { type Experiment, type Step, one, peer, whole } from "../experiment";
import { memory, object } from "./busy";

const NAME = "stub";

const steps: Record<string, Step> = {
  /** Of the other object: the memory it is in and the object that was
   *  built there, which is another once it was dropped and built again. */
  async who(state) {
    return { built: `${memory()}/${object(state)}` };
  },

  /** Calls the other object once and then asks nothing of it for
   *  `seconds`, in an event that goes on for that long, so that this
   *  object stays in memory. With `held=yes` it keeps the stub it called
   *  through, and asks through it afterwards. */
  async idle(state, params, env) {
    const seconds = Number(params.seconds);
    let stub: ReturnType<typeof peer> | undefined = peer(state, env);
    const before = await stub.step(NAME, "who", {});
    if (params.held !== "yes") stub = undefined;
    const mine = object(state);
    await scheduler.wait(seconds * 1_000);
    const after = await (stub ?? peer(state, env)).step(NAME, "who", {});
    return {
      the_other_before: before.built ?? null,
      the_other_after: after.built ?? null,
      the_other_was_kept_in_memory: before.built === after.built,
      this_object_was_kept_in_memory: mine === object(state),
    };
  },
};

/** Whether a stub that is held keeps the object it leads to in memory,
 *  where it would be billed for the time: an object holds a stub of
 *  another and asks nothing through it for `seconds`. */
export const stub: Experiment = {
  fact: null,
  about: "Whether a stub that is held, and not called through, keeps the other object in memory",
  steps,
  async drive(ask, params) {
    const held = one(params, "held", ["yes", "no"]);
    const seconds = whole(params, "seconds", 200, 280);
    return { held, seconds, ...(await ask("idle", { held, seconds: String(seconds) })) };
  },
};
