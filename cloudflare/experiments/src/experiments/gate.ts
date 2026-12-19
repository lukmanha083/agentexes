import { type Experiment, type Measured, type Step, one, peer, said, whole } from "../experiment";

const NAME = "gate";

/** What the object writes before it calls the other. */
const WRITES = ["nothing", "sql", "kv", "kv, unconfirmed", "sql, then sync"] as const;

/** What the object does between the call and its own end: nothing, a
 *  wait of so many ms, or a wait for the answer to the call. */
const BETWEEN = { nothing: -1, "wait 0": 0, "wait 1": 1, "wait 5": 5, "wait 20": 20, "wait 100": 100, "the answer": -2 } as const;
const BETWEEN_NAMES = Object.keys(BETWEEN) as (keyof typeof BETWEEN)[];

/** What the other object was told, in its memory: it writes nothing. */
const told = new WeakMap<DurableObjectState, number[]>();

function kept(state: DurableObjectState): SqlStorage {
  state.storage.sql.exec("CREATE TABLE IF NOT EXISTS kept (n INTEGER PRIMARY KEY)");
  return state.storage.sql;
}

const steps: Record<string, Step> = {
  /** Of the other object: takes a number. */
  async note(state, params) {
    const all = told.get(state) ?? [];
    told.set(state, all);
    all.push(Number(params.n));
    return {};
  },

  /** Of the other object: the numbers it took. */
  async noted(state) {
    return { noted: (told.get(state) ?? []).join(" ") };
  },

  /** Makes the table and the other object. */
  async ready(state, _params, env) {
    kept(state);
    await peer(state, env).step(NAME, "note", { n: "-1" });
    return {};
  },

  /** Writes, and calls the other object, `count` times: how long the
   *  calls took, from when each was made until it was answered. */
  async timed(state, params, env) {
    const write = one(params, "write", WRITES);
    const count = whole(params, "count", 200, 2_000);
    const sql = kept(state);
    const other = peer(state, env);
    let calls = 0;
    let syncs = 0;
    for (let n = 0; n < count; n += 1) {
      const began = Date.now();
      if (write === "sql" || write === "sql, then sync") {
        sql.exec("INSERT OR REPLACE INTO kept (n) VALUES (?)", 1_000_000 + n);
      } else if (write !== "nothing") {
        void state.storage.put("k", n, { allowUnconfirmed: write === "kv, unconfirmed" });
      }
      if (write === "sql, then sync") await state.storage.sync();
      const sent = Date.now();
      syncs += sent - began;
      await other.step(NAME, "note", { n: "-1" });
      calls += Date.now() - sent;
    }
    return { calls: count, ms_for_the_calls: calls, ms_for_the_syncs: syncs };
  },

  /** Writes a row, calls the other object with the row's number, and ends
   *  itself, with nothing awaited but what `between` says. */
  async leave(state, params, env) {
    const wait = BETWEEN[one(params, "between", BETWEEN_NAMES)];
    // A call before the write, answered: the way to the other object is
    // open, so that the call after the write has only the gate to wait for.
    const other = peer(state, env);
    await other.step(NAME, "note", { n: "-2" });
    if (params.write !== "no") kept(state).exec("INSERT INTO kept (n) VALUES (?)", Number(params.n));
    const call = other.step(NAME, "note", { n: String(params.n) });
    if (wait === -2) await call;
    else call.catch(() => {});
    if (wait >= 0) await scheduler.wait(wait);
    state.abort("on purpose");
    return {};
  },

  /** The rows that are there, and what the other object was told. */
  async found(state, _params, env) {
    const rows = kept(state).exec<{ n: number }>("SELECT n FROM kept WHERE n < 1000000 ORDER BY n").toArray();
    const other = await peer(state, env).step(NAME, "noted", {});
    return { kept: rows.map((row) => row.n).join(" "), noted: other.noted ?? "" };
  },
};

/** Fact 5: whether a call to another object is held until what the caller
 *  wrote before it is durable. `part=time` holds the time of a call after
 *  a write against one after none. `part=leave` has the object end itself
 *  right after write and call, and looks for a call that arrived though
 *  its write was lost. */
export const gate: Experiment = {
  fact: 5,
  about: "Whether a call from one object to another waits until the writes before it are durable",
  steps,
  async drive(ask, params) {
    const part = one(params, "part", ["time", "leave"]);
    const measured: Measured = { part };
    await ask("ready");
    if (part === "time") {
      const count = whole(params, "count", 200, 2_000);
      for (const write of WRITES) {
        const timed = await ask("timed", { write, count: String(count) });
        measured[`after ${write}: ms for ${count} calls`] = timed.ms_for_the_calls ?? null;
        if (write === "sql, then sync") measured[`ms for ${count} writes to be durable`] = timed.ms_for_the_syncs ?? null;
      }
      return measured;
    }
    // With `write=no`, no row is written before the call: what an object
    // that ends takes with it of a call that nothing holds.
    const write = one(params, "write", ["yes", "no"]);
    measured.write = write;
    const each = whole(params, "each", 20, 200);
    // The object ends itself in every `leave`, which the call fails with.
    // One that fails with anything else did not do what is counted.
    let failed = 0;
    for (const [index, between] of BETWEEN_NAMES.entries()) {
      for (let n = 0; n < each; n += 1) {
        await ask("leave", { n: String(index * 1_000 + n), between, write }).catch((thrown) => {
          if (!said(thrown).includes("on purpose")) failed += 1;
        });
      }
    }
    await scheduler.wait(500);
    const found = await ask("found");
    const numbers = (text: unknown) => new Set(String(text).split(" ").filter(Boolean).map(Number));
    const rows = numbers(found.kept);
    const calls = numbers(found.noted);
    measured.each = each;
    measured.failed_otherwise_than_by_ending = failed;
    // The other object keeps what it was told in its memory. The call of
    // `ready` is in it for as long as that memory was not lost.
    measured.the_other_kept_its_memory = calls.has(-1);
    for (const [index, between] of BETWEEN_NAMES.entries()) {
      const count = (row: boolean, call: boolean) => {
        let so = 0;
        for (let n = index * 1_000; n < index * 1_000 + each; n += 1) {
          if (rows.has(n) === row && calls.has(n) === call) so += 1;
        }
        return so;
      };
      measured[`${between}: row kept and call arrived`] = count(true, true);
      measured[`${between}: row kept, no call`] = count(true, false);
      measured[`${between}: neither`] = count(false, false);
      measured[`${between}: call arrived, row lost`] = count(false, true);
    }
    return measured;
  },
};
