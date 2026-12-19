import { type Experiment, type Measured, type Step, deployed, said, whole } from "../experiment";
import { compute } from "./work";

/** A mark of the memory this code runs in: another in another isolate, and
 *  in the same one after its code was loaded anew. */
let made: string | undefined;
export const memory = () => (made ??= crypto.randomUUID().slice(0, 8));

/** A mark of each object that was built in this memory: another after the
 *  object was dropped and built again, though the memory be the same. */
const built = new WeakMap<DurableObjectState, string>();
export function object(state: DurableObjectState): string {
  const mark = built.get(state) ?? crypto.randomUUID().slice(0, 4);
  built.set(state, mark);
  return mark;
}

/** The objects whose work goes on in this memory. */
const working = new WeakSet<DurableObjectState>();

function counter(state: DurableObjectState): SqlStorage {
  state.storage.sql.exec("CREATE TABLE IF NOT EXISTS seen (n INTEGER PRIMARY KEY, who TEXT, what TEXT, slice INTEGER)");
  return state.storage.sql;
}

const steps: Record<string, Step> = {
  /** Computes in `slices` slices of `rounds` rounds. After each it writes
   *  a row that says which slice it has done, and waits for no time. */
  async work(state, params) {
    const slices = Number(params.slices);
    const rounds = Number(params.rounds);
    const sql = counter(state);
    working.add(state);
    let slice = 0;
    for (; slice < slices; slice += 1) {
      compute(rounds);
      if (params.work_writes !== "no") {
        sql.exec("INSERT INTO seen (who, what, slice) VALUES (?, 'slice', ?)", memory(), slice);
      }
      if (params.work_syncs === "yes") await state.storage.sync();
      await scheduler.wait(Number(params.pause_ms ?? 0));
    }
    working.delete(state);
    return { memory: memory(), object: object(state), slices_done: slice };
  },

  /** Another event of the object: the memory that answers it, whether the
   *  work goes on in that memory, and the last slice it finds written.
   *  It writes a row of its own. */
  async who(state, params) {
    const sql = counter(state);
    const last = sql.exec<{ slice: number | null }>("SELECT max(slice) AS slice FROM seen WHERE what = 'slice'").one().slice;
    if (params.others_write !== "no") {
      sql.exec("INSERT INTO seen (who, what, slice) VALUES (?, 'asked', ?)", memory(), last);
    }
    return {
      memory: memory(),
      version: deployed.version,
      the_work_is_in_this_memory: working.has(state),
      last_slice_written: last ?? -1,
    };
  },

  /** Ends the object: its memory is lost. */
  async end(state) {
    state.abort("on purpose");
    return {};
  },

  /** Every row, in the order in which the database took them. */
  async rows(state) {
    const rows = counter(state).exec<{ who: string; what: string; slice: number | null }>("SELECT who, what, slice FROM seen ORDER BY n").toArray();
    return { rows: rows.map((row) => `${row.who}:${row.what}:${row.slice ?? "-"}`).join(" ") };
  },
};

/** Fact 3, what was not expected: an object that computes for seconds in
 *  one event, with a stop after each slice, while other events are asked
 *  of it. Which memory answers them, whether it is the one that computes,
 *  and what each sees of the other in the database they share. */
export const busy: Experiment = {
  fact: 3,
  about: "Other events of an object while one event computes for seconds: which memory answers them",
  steps,
  async drive(ask, params) {
    const slices = whole(params, "slices", 10, 2_000);
    const slice_ms = whole(params, "slice_ms", 1_000, 5_000);
    const every = whole(params, "every_ms", 500, 5_000);
    const measured: Measured = { slices, slice_ms_asked: slice_ms, asked_every_ms: every };

    // How many rounds a millisecond is, and the memory the object is in.
    // With `watch_ms`, no work is done: the object is only asked who it
    // is, every `every_ms`, for that long.
    if (params.watch_ms !== undefined) {
      const watch = whole(params, "watch_ms", 5_000, 280_000);
      const began = Date.now();
      const found: string[] = [];
      while (Date.now() - began < watch) {
        const who = await ask("who", { others_write: params.others_write ?? "no" });
        found.push(`${who.memory} at ${Date.now() - began} ms`);
        await scheduler.wait(every);
      }
      measured.what_each_found = found.join("; ");
      measured.memories = new Set(found.map((text) => text.slice(0, 8))).size;
      return measured;
    }
    // With `warm_ms` or `idle_seconds`, the two questions §6.4 left open.
    // The object computes for `warm_ms` in one event and is left alone for
    // `settle_ms`; then, `times` times, it computes in `events` events,
    // and is left alone for `idle_seconds` between two of them. Each
    // memory is named with the object that was built in it.
    if (params.warm_ms !== undefined || params.idle_seconds !== undefined) {
      const warm = whole(params, "warm_ms", 0, 5_000);
      const settle = whole(params, "settle_ms", 500, 10_000);
      const idle = whole(params, "idle_seconds", 0, 600);
      const times = whole(params, "times", 1, 4);
      const events = whole(params, "events", 150, 2_000);
      const rounds = whole(params, "rounds", 10_000_000, 2_000_000_000);
      const rounds_in_a_ms = whole(params, "rounds_in_a_ms", 390_000, 10_000_000);
      const work = (count: number) => ask("work", { slices: "1", rounds: String(count), work_writes: "no" });
      Object.assign(measured, { warm_ms_asked: warm, settle_ms: settle, idle_seconds: idle, events, rounds_in_each: rounds });
      if (warm > 0) {
        const began = Date.now();
        const warmed = await work(warm * rounds_in_a_ms);
        measured.warm_ms_taken = Date.now() - began;
        measured.warmed_in = `${warmed.memory}/${warmed.object}`;
        await scheduler.wait(settle);
      }
      for (let time = 1; time <= times; time += 1) {
        if (time > 1) await scheduler.wait(idle * 1_000);
        const began = Date.now();
        const found: string[] = [];
        let last = "";
        for (let event = 0; event < events; event += 1) {
          const did = await work(rounds);
          const mark = `${did.memory}/${did.object}`;
          if (mark !== last) found.push(`${mark} from event ${event}, at ${Date.now() - began} ms`);
          last = mark;
        }
        measured[`time ${time}: ms_for_all`] = Date.now() - began;
        measured[`time ${time}: each_memory/object`] = found.join("; ");
      }
      return measured;
    }
    // With `events`, the work is that many events one after another, each
    // of one slice of `rounds` rounds: the memory that did each.
    if (params.events !== undefined) {
      const events = whole(params, "events", 10, 2_000);
      const rounds = whole(params, "rounds", 5_000_000, 2_000_000_000);
      // With `times`, the whole is done that often, and the object is
      // ended between two of them: a memory that is new each time.
      const times = whole(params, "times", 1, 5);
      measured.events = events;
      measured.rounds_in_each = rounds;
      for (let time = 1; time <= times; time += 1) {
        if (time > 1) await ask("end").catch(() => {});
        const began = Date.now();
        const found: string[] = [];
        let last = "";
        for (let event = 0; event < events; event += 1) {
          const work = await ask("work", { slices: "1", rounds: String(rounds), work_writes: params.work_writes ?? "no" });
          if (work.memory !== last) found.push(`${work.memory} from event ${event}, at ${Date.now() - began} ms`);
          last = String(work.memory);
        }
        const name = times === 1 ? "" : `time ${time}: `;
        measured[`${name}ms_for_all`] = Date.now() - began;
        measured[`${name}memories`] = found.length;
        measured[`${name}each_memory`] = found.join("; ");
      }
      return measured;
    }
    // With `rest_ms`, the object is left alone for that long after it was
    // made, before the work.
    const rest = Number(params.rest_ms ?? 0);

    // With `rounds` given, nothing is computed before the work to find
    // how many a millisecond is.
    const trial = 200_000_000;
    const first = await ask("who");
    let before = Date.now();
    let rounds = Number(params.rounds ?? 0);
    if (rounds === 0) {
      await ask("work", { slices: "1", rounds: String(trial) });
      rounds = Math.round((trial * slice_ms) / Math.max(1, Date.now() - before));
    }
    measured.rounds_in_a_slice = rounds;
    if (rest > 0) await scheduler.wait(rest);
    measured.rested_ms = rest;
    measured.memory_before_the_work = first.memory ?? null;
    measured.version_before_the_work = first.version ?? null;

    const options = {
      work_writes: params.work_writes ?? "yes",
      work_syncs: params.work_syncs ?? "no",
      others_write: params.others_write ?? "yes",
      pause_ms: params.pause_ms ?? "0",
    };
    Object.assign(measured, options);
    before = Date.now();
    let going = true;
    const others = (async () => {
      const found: string[] = [];
      while (going) {
        await scheduler.wait(every);
        if (!going) break;
        try {
          const who = await ask("who", options);
          found.push(`${who.memory}${who.the_work_is_in_this_memory ? " (working)" : ""} saw slice ${who.last_slice_written} at ${Date.now() - before} ms`);
        } catch (thrown) {
          found.push(`failed at ${Date.now() - before} ms: ${said(thrown)}`);
        }
      }
      return found;
    })();
    try {
      const work = await ask("work", { ...options, slices: String(slices), rounds: String(rounds) });
      measured.the_work = `done in memory ${work.memory}, ${work.slices_done} slices`;
    } catch (thrown) {
      measured.the_work = said(thrown);
    }
    measured.ms_for_the_work = Date.now() - before;
    going = false;
    const found = await others;
    measured.other_events = found.length;
    measured.what_each_found = found.join("; ");
    const after = await ask("who");
    measured.memory_after_the_work = after.memory ?? null;
    measured.version_after_the_work = after.version ?? null;
    measured.rows_in_the_order_written = (await ask("rows")).rows ?? null;
    return measured;
  },
};
