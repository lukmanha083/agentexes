import { type Experiment, type Measured, type Step, one, peer, said, whole } from "../experiment";

const NAME = "payload";
const MIB = 1024 * 1024;

/** A text of `bytes` characters, each of which is a byte when it is sent. */
const text = (bytes: number) => "x".repeat(bytes);

const steps: Record<string, Step> = {
  /** Takes a text and says how long it is. */
  async take(_state, params) {
    return { length: (params.pad ?? "").length };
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
    while (refused - carried > 1024) {
      const middle = Math.floor((carried + refused) / 2);
      const tried = await carry(middle);
      if (tried.carried === true) carried = middle;
      else [refused, failure] = [middle, tried];
    }
    measured.largest_carried_bytes = carried;
    measured.smallest_refused_bytes = refused;
    measured.the_failure = failure.error ?? "a wrong length";
    measured.probes = probes;
    return measured;
  },
};
