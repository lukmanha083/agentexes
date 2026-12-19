import { type Experiment, type Measured, type Step, one, owns_alarm, spread, whole } from "../experiment";

/** A mark of the object as it is in memory: another after its memory was
 *  lost. */
const marks = new WeakMap<DurableObjectState, string>();

function mark(state: DurableObjectState): string {
  const made = marks.get(state) ?? crypto.randomUUID();
  marks.set(state, made);
  return made;
}

/** What the alarms to come do: how many are still to fire, and how long
 *  after one the next is armed for. */
interface Plan {
  left: number;
  delay: number;
  due: number;
}

function table(state: DurableObjectState): SqlStorage {
  state.storage.sql.exec(
    "CREATE TABLE IF NOT EXISTS fired (n INTEGER PRIMARY KEY, at INTEGER, late INTEGER, retry INTEGER, mark TEXT)",
  );
  return state.storage.sql;
}

const steps: Record<string, Step> = {
  /** Arms the alarm for `delay` ms from now (before now, if negative),
   *  and has each alarm arm the next so, `count` in all. */
  async arm(state, params) {
    table(state);
    await owns_alarm(state, "alarm");
    const delay = Number(params.delay);
    const plan: Plan = { left: Number(params.count ?? 1), delay, due: Date.now() + delay };
    await state.storage.put("plan", plan);
    await state.storage.setAlarm(plan.due);
    return { armed_by: mark(state), due: plan.due };
  },

  /** Arms the alarm for two seconds from now and then, in the same event,
   *  for a fifth of a second from now. */
  async twice(state) {
    table(state);
    await owns_alarm(state, "alarm");
    const now = Date.now();
    await state.storage.setAlarm(now + 2_000);
    await state.storage.put("plan", { left: 1, delay: 0, due: now + 200 } satisfies Plan);
    await state.storage.setAlarm(now + 200);
    return {};
  },

  /** What has fired. */
  async fired(state) {
    const rows = table(state)
      .exec<{ at: number; late: number; retry: number; mark: string }>("SELECT at, late, retry, mark FROM fired ORDER BY n")
      .toArray();
    const armed = await state.storage.getAlarm();
    return {
      count: rows.length,
      late: rows.map((row) => row.late).join(" "),
      first_at: rows[0]?.at ?? null,
      last_at: rows[rows.length - 1]?.at ?? null,
      retries: rows.reduce((sum, row) => sum + row.retry, 0),
      marks: [...new Set(rows.map((row) => row.mark))].join(" "),
      asked_of: mark(state),
      an_alarm_is_armed: armed !== null,
    };
  },

  async forget(state) {
    table(state).exec("DELETE FROM fired");
    return {};
  },

  /** Ends the object: its memory is lost, what it stored is not. */
  async end(state) {
    state.abort("on purpose");
    return {};
  },
};

/** The numbers of a text of numbers. */
function numbers(text: unknown): number[] {
  return String(text).split(" ").filter(Boolean).map(Number);
}

/** Fact 4: how late an alarm fires for each delay; how fast alarms follow
 *  one another when each is armed for now; what a second arming does to a
 *  first; and whether an alarm fires after the object's memory was lost,
 *  by being ended (`part` = `lost`) or by being left alone for
 *  `idle_seconds` (`idle`). */
export const alarm: Experiment = {
  fact: 4,
  about: "Alarms of an object: how late they fire, how fast they follow, and whether they outlive its memory",
  steps,
  async alarm(state, retry) {
    const now = Date.now();
    const plan = (await state.storage.get<Plan>("plan"))!;
    table(state).exec(
      "INSERT INTO fired (at, late, retry, mark) VALUES (?, ?, ?, ?)",
      now,
      now - plan.due,
      retry,
      mark(state),
    );
    if (plan.left > 1) {
      const next: Plan = { ...plan, left: plan.left - 1, due: Date.now() + plan.delay };
      await state.storage.put("plan", next);
      await state.storage.setAlarm(next.due);
    }
  },
  async drive(ask, params) {
    const part = one(params, "part", ["late", "chain", "twice", "lost", "idle"]);
    const measured: Measured = { part };
    /** Waits until `count` alarms have fired, at most `most` ms. */
    const until = async (count: number, most: number) => {
      const deadline = Date.now() + most;
      let fired = await ask("fired");
      while ((fired.count as number) < count && Date.now() < deadline) {
        await scheduler.wait(50);
        fired = await ask("fired");
      }
      return fired;
    };

    if (part === "late") {
      const each = whole(params, "each", 10, 100);
      for (const delay of [-1_000, 0, 1, 10, 100, 1_000]) {
        await ask("forget");
        await ask("arm", { delay: String(delay), count: String(each) });
        const fired = await until(each, each * (Math.max(delay, 0) + 2_000));
        measured[`armed for ${delay} ms: fired, of ${each}`] = fired.count ?? null;
        Object.assign(measured, spread(`armed for ${delay} ms: ms late`, numbers(fired.late)));
      }
    } else if (part === "chain") {
      const count = whole(params, "count", 200, 5_000);
      await ask("arm", { delay: "0", count: String(count) });
      const fired = await until(count, 120_000);
      measured.alarms = count;
      measured.fired = fired.count ?? null;
      measured.ms_from_the_first_to_the_last = (fired.last_at as number) - (fired.first_at as number);
      measured.retries = fired.retries ?? null;
      Object.assign(measured, spread("ms late", numbers(fired.late)));
    } else if (part === "twice") {
      await ask("twice");
      await scheduler.wait(3_000);
      const fired = await ask("fired");
      measured.fired = fired.count ?? null;
      measured.ms_late_for_the_second_arming = fired.late ?? null;
      measured.an_alarm_is_armed_afterwards = fired.an_alarm_is_armed ?? null;
    } else {
      const idle = whole(params, "idle_seconds", 120, 280);
      const delay = part === "lost" ? 2_000 : idle * 1_000;
      const armed = await ask("arm", { delay: String(delay) });
      if (part === "lost") await ask("end").catch(() => {});
      // Nothing is asked of the object until its alarm is due.
      await scheduler.wait(delay + 1_500);
      const fired = await until(1, 10_000);
      measured.armed_for_ms = delay;
      measured.fired = fired.count ?? null;
      measured.ms_late = fired.late ?? null;
      measured.fired_in_the_memory_that_armed_it = fired.marks === armed.armed_by;
      measured.asked_afterwards_of_the_memory_that_fired_it = fired.marks === fired.asked_of;
    }
    return measured;
  },
};
