import { type Experiment, type Measured, type Step, said } from "../experiment";

/** The rows of the table, which each step makes if it is not there. */
function rows(state: DurableObjectState): number {
  const sql = state.storage.sql;
  sql.exec("CREATE TABLE IF NOT EXISTS probe (k TEXT PRIMARY KEY) WITHOUT ROWID");
  return sql.exec<{ n: number }>("SELECT count(*) AS n FROM probe").one().n;
}

function put(state: DurableObjectState, key: string): void {
  rows(state);
  state.storage.sql.exec("INSERT INTO probe (k) VALUES (?)", key);
}

/** The objects whose event is in its wait: kept beside the object, so
 *  that another event of the same object can tell. */
const holding = new WeakSet<DurableObjectState>();
/** For each object, the waits that have begun, by the name the driver
 *  gave them: another event tells by it that it did not run too early. */
const begun = new WeakMap<DurableObjectState, Set<string>>();

function begin(state: DurableObjectState, name: string): void {
  const names = begun.get(state) ?? new Set();
  begun.set(state, names.add(name));
  holding.add(state);
}

const steps: Record<string, Step> = {
  /** How many rows there are, and which. */
  async peek(state) {
    const count = rows(state);
    const keys = state.storage.sql.exec<{ k: string }>("SELECT k FROM probe ORDER BY k").toArray();
    return { rows: count, keys: keys.map((row) => row.k).join(" ") };
  },

  /** Whether SQL may begin a transaction itself. */
  async statements(state) {
    rows(state);
    const measured: Measured = {};
    for (const text of ["BEGIN", "BEGIN IMMEDIATE", "SAVEPOINT s", "COMMIT", "ROLLBACK"]) {
      try {
        state.storage.sql.exec(text);
        measured[text] = "taken";
      } catch (thrown) {
        measured[text] = "refused";
        measured["a refusal says"] = said(thrown);
      }
    }
    return measured;
  },

  /** A transaction of one event that fails: what is left of its write. */
  async undone(state) {
    rows(state);
    try {
      state.storage.transactionSync(() => {
        put(state, "undone");
        throw new Error("on purpose");
      });
    } catch {
      // The failure is the experiment.
    }
    return { rows_after_a_failed_transaction: rows(state) };
  },

  /** Opens a transaction, writes a row in it and waits in it for a
   *  second; then ends as `end` says. */
  async hold(state, params) {
    rows(state);
    const began = Date.now();
    let failed: string | null = null;
    try {
      await state.storage.transaction(async () => {
        put(state, `held-${params.end}`);
        begin(state, String(params.end));
        await scheduler.wait(1_000);
        holding.delete(state);
        if (params.end === "fail") throw new Error("on purpose");
      });
    } catch (thrown) {
      failed = said(thrown);
    } finally {
      holding.delete(state);
    }
    return { held_ms: Date.now() - began, ended_with: failed ?? "commit", rows_after: rows(state) };
  },

  /** Another event, asked for while the event named `end` is in its wait:
   *  whether that wait had begun when this ran, whether it was still
   *  going on, what this saw, and a row of its own. An event that ran
   *  after the wait had begun and not during it was kept out until the
   *  other had ended. */
  async meanwhile(state, params) {
    const seen = rows(state);
    put(state, `meanwhile-${params.end}`);
    return {
      the_wait_had_begun: begun.get(state)?.has(String(params.end)) ?? false,
      ran_while_it_was_open: holding.has(state),
      rows_seen: seen,
    };
  },

  /** Writes without a transaction, in an event that waits for a second
   *  between two rows: what another event sees of it. */
  async slow(state) {
    put(state, "slow-1");
    begin(state, "slow");
    await scheduler.wait(1_000);
    holding.delete(state);
    put(state, "slow-2");
    return {};
  },

  /** Writes a row and ends the object: at once, inside a transaction
   *  that is open, or after it has let other events in (`in`). In no case
   *  does it wait until the row is durable. */
  async lose(state, params) {
    rows(state);
    if (params.in === "in a transaction") {
      await state.storage.transaction(async () => {
        put(state, "lost-in-transaction");
        state.abort("on purpose");
      });
    } else if (params.in === "after a yield") {
      put(state, "lost-after-yield");
      await scheduler.wait(1);
      state.abort("on purpose");
    } else {
      put(state, "lost-at-once");
      state.abort("on purpose");
    }
    return {};
  },

  /** Takes a bookmark, writes a row and waits until it is durable, asks
   *  for the bookmark to be restored when the object starts next, and
   *  ends the object. */
  async restore(state) {
    rows(state);
    await state.storage.sync();
    const bookmark = await state.storage.getCurrentBookmark();
    put(state, "after-the-bookmark");
    await state.storage.sync();
    await state.storage.onNextSessionRestoreBookmark(bookmark);
    state.abort("on purpose");
    return {};
  },

  /** Writes a row, waits until it is durable, and ends the object. */
  async keep(state) {
    put(state, "kept");
    await state.storage.sync();
    state.abort("on purpose");
    return {};
  },
};

/** The answer of a step that is expected to end the object. */
async function ended(asked: Promise<Measured>): Promise<string> {
  try {
    await asked;
    return "the step returned";
  } catch (thrown) {
    return said(thrown);
  }
}

/** Contract 06 §2.4: a shard's transaction stays open over several
 *  slices, between which the object admits other events. This shows what
 *  the object's own transactions do across events, and what is left of
 *  writes when the object's memory is lost. */
export const transaction: Experiment = {
  fact: null,
  about: "A transaction of the object's database across several events, and across the loss of the object",
  steps,
  async drive(ask) {
    const measured: Measured = {};
    const note = (prefix: string, found: Measured) => {
      for (const [name, value] of Object.entries(found)) measured[`${prefix}: ${name}`] = value;
    };

    note("sql", await ask("statements"));
    note("one event", await ask("undone"));

    // The other event is asked for a little after the one that waits, so
    // that it arrives while that one is in its wait.
    const during = async (first: Promise<Measured>, end: string) => {
      await scheduler.wait(200);
      const meanwhile = await ask("meanwhile", { end });
      return [await first, meanwhile] as const;
    };

    for (const end of ["fail", "commit"]) {
      const [held, meanwhile] = await during(ask("hold", { end }), end);
      note(`held, then ${end}`, held);
      note(`held, then ${end}: another event`, meanwhile);
      note(`held, then ${end}: afterwards`, await ask("peek"));
    }

    const [, beside] = await during(ask("slow"), "slow");
    note("no transaction, an event that waits: another event", beside);
    note("no transaction, an event that waits: afterwards", await ask("peek"));

    for (const how of ["at once", "after a yield", "in a transaction"]) {
      measured[`lost ${how}: the step`] = await ended(ask("lose", { in: how }));
      note(`lost ${how}: afterwards`, await ask("peek"));
    }
    measured["kept: the step"] = await ended(ask("keep"));
    note("kept: afterwards", await ask("peek"));
    measured["restored: the step"] = await ended(ask("restore"));
    note("restored: afterwards", await ask("peek"));
    return measured;
  },
};
