import { type Experiment, type Measured, type Step, one, peer, said, whole } from "../experiment";
import { memory, object } from "./busy";
import { compute } from "./work";

const NAME = "isolate";
const MIB = 1024 * 1024;

/** What each object holds, in its memory. */
const held = new WeakMap<DurableObjectState, Uint8Array[]>();

const steps: Record<string, Step> = {
  /** Of one of the objects: computes for `rounds`, takes `mib` MiB and
   *  keeps them, and says where it is. */
  async hold(state, params) {
    compute(Number(params.rounds));
    const all = held.get(state) ?? [];
    held.set(state, all);
    for (let n = 0; n < Number(params.mib); n += 1) all.push(new Uint8Array(MIB).fill(1));
    return { memory: memory(), object: object(state) };
  },

  /** Of one of the objects: where it is, and how much it still holds. */
  async holds(state) {
    return { memory: memory(), object: object(state), mib: (held.get(state) ?? []).length };
  },

  /** Of one of the objects: lets go of what it holds. */
  async drop(state) {
    held.delete(state);
    return {};
  },

  /** Has `objects` objects of the class, one after another, compute and
   *  take `mib` MiB each, and asks all of them afterwards where they are
   *  and what they still hold. */
  async spread(state, params, env) {
    const objects = Number(params.objects);
    const other = (nth: number) => peer(state, env, false, nth + 1);
    const failures: string[] = [];
    const memories = new Map<string, number>();
    // The memory each began in, where its `hold` was answered.
    const began: (string | undefined)[] = [];
    let lost = 0;
    let moved = 0;
    let unknown = 0;
    try {
      for (let nth = 0; nth < objects; nth += 1) {
        try {
          const first = await other(nth).step(NAME, "hold", { mib: params.mib ?? "0", rounds: params.rounds ?? "0" });
          began[nth] = String(first.memory);
        } catch (thrown) {
          failures.push(`object ${nth}: ${said(thrown)}`);
        }
      }
      for (let nth = 0; nth < objects; nth += 1) {
        try {
          const now = await other(nth).step(NAME, "holds", {});
          memories.set(String(now.memory), (memories.get(String(now.memory)) ?? 0) + 1);
          if (now.mib !== Number(params.mib)) lost += 1;
          if (began[nth] !== undefined && began[nth] !== now.memory) moved += 1;
        } catch (thrown) {
          unknown += 1;
          failures.push(`object ${nth}, asked afterwards: ${said(thrown)}`);
        }
      }
    } finally {
      // Each is asked to let go, whatever became of the others.
      for (let nth = 0; nth < objects; nth += 1) await other(nth).step(NAME, "drop", {}).catch(() => {});
    }
    return {
      memories: memories.size,
      objects_in_each: [...memories.values()].sort((a, b) => b - a).join(" "),
      objects_that_lost_what_they_held: lost,
      objects_in_another_memory_than_they_began_in: moved,
      objects_that_did_not_answer_afterwards: unknown,
      failures: failures.join("; "),
      this_object_shares_one_of_them: memories.has(memory()),
    };
  },
};

/** Fact 12: whether objects of one class are in one isolate and share its
 *  memory. Several objects, new or after each has computed for a while
 *  (§6.4 of the document), each taking so much memory that together they
 *  have more than an isolate may. */
export const isolate: Experiment = {
  fact: 12,
  about: "Whether several objects of a class run in one isolate and share its memory",
  steps,
  async drive(ask, params) {
    const objects = whole(params, "objects", 8, 32);
    const mib = whole(params, "mib", 48, 100);
    const computed = one(params, "computed", ["no", "yes"]);
    // About two seconds of computing, which moves an object (§6.4).
    const rounds = computed === "yes" ? 800_000_000 : 0;
    const measured: Measured = { objects, mib_each: mib, computed_first: computed };
    return Object.assign(measured, await ask("spread", { objects: String(objects), mib: String(mib), rounds: String(rounds) }));
  },
};
