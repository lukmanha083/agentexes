import { type Experiment, type Measured, type Step, one, owns_alarm, said, whole } from "../experiment";
import { compute } from "./work";

const steps: Record<string, Step> = {
  /** Computes without stopping. */
  async burn(_state, params) {
    return { sum: compute(Number(params.rounds)) };
  },

  /** Computes in slices of `rounds` rounds, and waits for no time after
   *  each: the slices it got through are in memory for `done`. */
  async sliced(state, params) {
    const slices = Number(params.slices);
    const rounds = Number(params.rounds);
    const progress = { slice: 0 };
    reached.set(state, progress);
    let sum = 0;
    for (; progress.slice < slices; progress.slice += 1) {
      sum ^= compute(rounds);
      await scheduler.wait(0);
    }
    return { sum, slices_done: progress.slice };
  },

  /** Another event of the object: how far the slices are. */
  async done(state) {
    return { slice: reached.get(state)?.slice ?? -1 };
  },

  /** Has the object's alarm compute a slice of `rounds` rounds and arm
   *  itself again, `slices` times. */
  async by_alarm(state, params) {
    await owns_alarm(state, "cpu");
    await state.storage.put("left", { slices: Number(params.slices), rounds: Number(params.rounds), done: 0 });
    await state.storage.setAlarm(Date.now());
    return {};
  },

  /** How many slices the alarms have done. */
  async alarms_done(state) {
    const left = await state.storage.get<Left>("left");
    return { slices_done: left?.done ?? 0, slices_left: left?.slices ?? 0 };
  },
};

interface Left {
  slices: number;
  rounds: number;
  done: number;
}

const reached = new WeakMap<DurableObjectState, { slice: number }>();

/** Fact 3, the second half: how the limit on the time an object may
 *  compute counts when an event stops between slices, and when other
 *  events arrive meanwhile. The object computes for `seconds` in all:
 *  without stopping (`how` = `at once`), in slices of about a second with
 *  a stop after each (`sliced`), so while another event arrives every
 *  two seconds (`sliced, with events`), each slice as an event of its own
 *  that the Worker asks for (`an event each`), or each slice as an alarm
 *  of the object (`an alarm each`). */
export const cpu: Experiment = {
  fact: 3,
  about: "The limit on an object's computing time, across yields and across other events",
  steps,
  async alarm(state) {
    const left = (await state.storage.get<Left>("left"))!;
    compute(left.rounds);
    const next: Left = { ...left, slices: left.slices - 1, done: left.done + 1 };
    await state.storage.put("left", next);
    if (next.slices > 0) await state.storage.setAlarm(Date.now());
  },
  async drive(ask, params) {
    const how = one(params, "how", ["at once", "sliced", "sliced, with events", "an event each", "an alarm each"]);
    const seconds = whole(params, "seconds", 45, 280);
    const measured: Measured = { how, seconds_asked: seconds };

    // How many rounds a second is, as the Worker's clock sees the object.
    const trial = 200_000_000;
    let before = Date.now();
    await ask("burn", { rounds: String(trial) });
    const second = Math.round((trial * 1000) / Math.max(1, Date.now() - before));
    measured.rounds_in_a_second = second;

    before = Date.now();
    let pinging = true;
    const pings =
      how === "sliced, with events"
        ? (async () => {
            // The slice each other event found the work in, when it was
            // answered: -1 of an object that knows of no work, which is one
            // made anew after the first was ended.
            const found: string[] = [];
            while (pinging) {
              await scheduler.wait(2_000);
              if (!pinging) break;
              const asked = Date.now() - before;
              try {
                const slice = (await ask("done")).slice;
                found.push(`${slice} (asked at ${asked} ms, answered at ${Date.now() - before})`);
              } catch (thrown) {
                found.push(`failed (asked at ${asked} ms): ${said(thrown)}`);
              }
            }
            return found;
          })()
        : Promise.resolve([]);
    try {
      if (how === "an event each") {
        measured.slices_done = 0;
        for (let slice = 0; slice < seconds; slice += 1) {
          await ask("burn", { rounds: String(second) });
          measured.slices_done = slice + 1;
        }
      } else if (how === "an alarm each") {
        await ask("by_alarm", { rounds: String(second), slices: String(seconds) });
        const deadline = Date.now() + seconds * 3_000;
        let found = await ask("alarms_done");
        while ((found.slices_left as number) > 0 && Date.now() < deadline) {
          await scheduler.wait(1_000);
          found = await ask("alarms_done");
        }
        measured.slices_done = found.slices_done ?? null;
        if ((found.slices_left as number) > 0) throw new Error("the alarms did not finish the slices in time");
      } else if (how === "at once") {
        await ask("burn", { rounds: String(second * seconds) });
      } else {
        const found = await ask("sliced", { rounds: String(second), slices: String(seconds) });
        measured.slices_done = found.slices_done ?? null;
      }
      measured.ended = "the work was done";
    } catch (thrown) {
      measured.ended = said(thrown);
    }
    measured.ms_until_it_ended = Date.now() - before;
    pinging = false;
    if (how === "sliced, with events") {
      const found = await pings;
      measured.other_events_asked = found.length;
      // Those that the object that does the work answered: an answer of an
      // object that knows of no work begins with -1.
      measured.other_events_answered_by_the_object_that_works = found.filter((text) => /^\d/.test(text)).length;
      measured.what_each_found = found.join("; ");
    }
    return measured;
  },
};
