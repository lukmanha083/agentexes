import { type Experiment, type Measured, type Step, one, peer, said, whole } from "../experiment";
import { memory, object } from "./busy";

const NAME = "payload";
const MIB = 1024 * 1024;

/** A text of `bytes` characters, each of which is a byte when it is sent. */
const text = (bytes: number) => "x".repeat(bytes);

const steps: Record<string, Step> = {
  /** Takes a text and says how long it is. */
  async take(_state, params) {
    return { length: (params.pad ?? "").length };
  },

  /** The memory this object is in and the object that was built there,
   *  which is another once it was ended and built again; and the same of
   *  the other object. */
  async built(state, params, env): Promise<Measured> {
    const here = `${memory()}/${object(state)}`;
    if (params.other === "no") return { here };
    return { here, there: (await peer(state, env).step(NAME, "built", { other: "no" })).here ?? null };
  },

  /** Answers with a text of `bytes` bytes. */
  async give(_state, params) {
    return { pad: text(Number(params.bytes)) };
  },

  /** Has `bytes` bytes carried between this object and the other: in
   *  what it calls the other with, or in what the other answers. */
  async carry(state, params, env): Promise<Measured> {
    const bytes = Number(params.bytes);
    const other = peer(state, env);
    try {
      const length =
        params.way === "answer"
          ? String((await other.step(NAME, "give", { bytes: String(bytes) })).pad).length
          : (await other.step(NAME, "take", { pad: text(bytes) })).length;
      return { carried: length === bytes };
    } catch (thrown) {
      return { carried: false, error: said(thrown) };
    }
  },
};

/** What a failure says, without the numbers in it. */
const shape = (tried: Measured) => String(tried.error ?? "a wrong length").replace(/\d+/g, "N");

/** Fact 7: the largest call. A text of so many bytes is carried, as the
 *  argument of a call from one object to another, as the answer to one,
 *  or as the argument of a call from the Worker to the object; the
 *  greatest that is carried is found by halving, to within a kibibyte. */
export const payload: Experiment = {
  fact: 7,
  about: "The largest payload of a call between objects, and what a larger one fails with",
  steps,
  async drive(ask, params) {
    const way = one(params, "way", ["argument", "answer", "from the worker"]);
    const most = whole(params, "most_mib", 48, 100) * MIB;
    const measured: Measured = { way, most_tried_mib: most / MIB };
    let probes = 0;
    const carry = async (bytes: number): Promise<Measured> => {
      probes += 1;
      try {
        if (way !== "from the worker") return await ask("carry", { bytes: String(bytes), way });
        return { carried: (await ask("take", { pad: text(bytes) })).length === bytes };
      } catch (thrown) {
        return { carried: false, error: said(thrown) };
      }
    };
    let carried = MIB;
    const first = await carry(carried);
    if (first.carried !== true) {
      measured.one_mib_failed_with = first.error ?? "a wrong length";
      return measured;
    }
    let refused = most;
    let failure = await carry(refused);
    if (failure.carried === true) {
      measured.largest_carried_bytes = most;
      return measured;
    }
    // A size is refused when its call fails as the largest did. A call
    // that fails with something else says nothing of its size, and the
    // run ends without a result.
    while (refused - carried > 1024) {
      const middle = Math.floor((carried + refused) / 2);
      const tried = await carry(middle);
      if (tried.carried === true) carried = middle;
      else if (shape(tried) === shape(failure)) [refused, failure] = [middle, tried];
      else {
        measured.no_result_because_bytes = middle;
        measured.failed_with = tried.error ?? "a wrong length";
        return measured;
      }
    }
    // The refused call is made again, between two asks of what each
    // object was built as: whether it ends an object, and whether its size
    // is refused indeed. One that is carried now, or fails otherwise, was
    // not refused for its size before, which the largest tried may not
    // have been.
    const before = await ask("built");
    const again = await carry(refused);
    const after = await ask("built");
    if (again.carried === true || shape(again) !== shape(failure)) {
      measured.no_result_because_bytes = refused;
      measured.failed_with = failure.error ?? "a wrong length";
      measured.and_then_with = again.carried === true ? "nothing: it was carried" : (again.error ?? "a wrong length");
      return measured;
    }
    measured.the_object_was_kept_by_a_refused_call = before.here === after.here;
    if (way !== "from the worker") measured.the_other_was_kept_by_a_refused_call = before.there === after.there;
    measured.largest_carried_bytes = carried;
    measured.smallest_refused_bytes = refused;
    measured.the_failure = failure.error ?? "a wrong length";
    measured.probes = probes;
    return measured;
  },
};
