/** The counter of a namespace's quotas (contract 10 §2.3): one object,
 *  which counts every rate of the namespace and of its keys, and keeps
 *  the names of the sandboxes and Containers of a day.
 *
 *  A place that holds a quota asks it for a share: some uses it may
 *  then give out without asking again. A share is counted as used when
 *  it is given, and is stored before it is given, so the counter loses
 *  nothing a caller was answered for and a rate is never passed. The
 *  holders of this host give nothing back: they ask for what they used
 *  of late, so little is held and not made (platform.md §37). */

import { DurableObject } from "cloudflare:workers";
import { QUOTAS, quotasOf } from "./registry";

/** For how long a share is given, at most (contract 10 §2.3). */
export const SHARE_MS = 10_000;

/** The part of what is left of a window that one share is, at most. */
const PART = 16;

/** What a place is given of a quota. */
export interface Share {
  /** The uses it may give out until the share ends; 0 if the window is used up. */
  given: number;
  /** When the share ends, by the counter's clock, as a time from now in
   *  milliseconds: the clocks of two places are not held against each
   *  other. Of a share of nothing: when one may be asked for again. */
  for_ms: number;
  /** Whether nothing bounds: the quota is not declared. */
  free: boolean;
  /** Of a share of nothing: after how many seconds to ask again
   *  (contract 10 §2.4). */
  retry: number;
}

/** What the counter has of one quota, for the key with `admin`. */
export type Counted = {
  quota: string;
  of: string;
  window: number;
  used: number;
  amount: number;
};

/** How long a window of a rate is. */
const WINDOWS = { minute: 60_000, day: 86_400_000 } as const;

export class Quotas extends DurableObject<Env> {
  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    const sql = ctx.storage.sql;
    // `amount` is that of the window: a change holds from the next one.
    sql.exec("CREATE TABLE IF NOT EXISTS counts (quota TEXT NOT NULL, key TEXT NOT NULL, window INTEGER NOT NULL, used INTEGER NOT NULL, amount INTEGER NOT NULL, lent INTEGER NOT NULL, PRIMARY KEY (quota, key)) STRICT");
    sql.exec("CREATE TABLE IF NOT EXISTS names (quota TEXT NOT NULL, window INTEGER NOT NULL, name TEXT NOT NULL, PRIMARY KEY (quota, name)) STRICT");
    sql.exec("CREATE TABLE IF NOT EXISTS refused (quota TEXT NOT NULL, key TEXT NOT NULL, count INTEGER NOT NULL, PRIMARY KEY (quota, key)) STRICT");
  }

  /** The window of `quota` now, its number and when it ends. */
  #window(quota: string, now: number): { window: number; ends: number } {
    const length = QUOTAS[quota]?.kind === "minute" ? WINDOWS.minute : WINDOWS.day;
    const window = Math.floor(now / length);
    return { window, ends: (window + 1) * length };
  }

  /** The window of `quota` now, with the amount of `key` in it and
   *  what is used of it; `state` is null if the quota is not declared.
   *  The amount of a window that has begun is the one it began with.
   *  Nothing is waited for between the last look at the clock and at
   *  the row and what this gives, so a caller that writes at once
   *  counts from a number no other call has. */
  async #state(quota: string, key: string): Promise<{ state: { used: number; amount: number; lent: number } | null; now: number; window: number; ends: number }> {
    const row = (): { window: number; used: number; amount: number; lent: number } | undefined =>
      this.ctx.storage.sql.exec<{ window: number; used: number; amount: number; lent: number }>("SELECT window, used, amount, lent FROM counts WHERE quota = ?1 AND key = ?2", quota, key).toArray()[0];
    for (;;) {
      const has = row();
      const now = Date.now();
      const { window, ends } = this.#window(quota, now);
      if (has !== undefined && has.window === window) {
        // A quota that was taken away bounds no more once this place
        // knows of it (contract 10 §2.5), which the copy of the registry
        // says, and that copy is no older than the window's row. Its row
        // goes, so that one declared again counts from then.
        if ((await quotasOf(this.env.REGISTRY)).has(`${quota}|${key}`)) {
          // The copy may have been read: the clock and the row again.
          const at = Date.now();
          const still = row();
          if (still !== undefined && still.window === window && this.#window(quota, at).window === window) return { state: still, now: at, window, ends };
          continue;
        }
        this.ctx.storage.sql.exec("DELETE FROM counts WHERE quota = ?1 AND key = ?2", quota, key);
        if (key === "") this.ctx.storage.sql.exec("DELETE FROM names WHERE quota = ?1", quota);
        return { state: null, now, window, ends };
      }
      // A window keeps the amount it begins with, so it begins with
      // the registry as it is now and not with a copy.
      const amount = (await quotasOf(this.env.REGISTRY, 0)).get(`${quota}|${key}`);
      // The registry was waited for: the window may have ended, and
      // another call may have begun this one.
      const after = Date.now();
      if (this.#window(quota, after).window !== window) continue;
      const begun = row();
      if (begun !== undefined && begun.window === window) return { state: begun, now: after, window, ends };
      if (amount === undefined) return { state: null, now: after, window, ends };
      // The window begins: its row is written now, so that it keeps
      // this amount also when nothing of it is given, and the names of
      // the window before are no names of this one.
      const sql = this.ctx.storage.sql;
      sql.exec(
        "INSERT INTO counts (quota, key, window, used, amount, lent) VALUES (?1, ?2, ?3, 0, ?4, 0) " +
          "ON CONFLICT (quota, key) DO UPDATE SET window = excluded.window, used = 0, amount = excluded.amount, lent = 0",
        quota,
        key,
        window,
        amount,
      );
      sql.exec("DELETE FROM names WHERE quota = ?1 AND window <> ?2", quota, window);
      return { state: { used: 0, amount, lent: 0 }, now: after, window, ends };
    }
  }

  /** A share of the rate `quota` of `key` (the namespace's, if that is
   *  empty): at most `want` uses, and at most a sixteenth of what is
   *  left of the window, rounded up. */
  async take(quota: string, key: string, want: number): Promise<Share> {
    const { state, now, window, ends } = await this.#state(quota, key);
    if (state === null) return { given: Math.max(1, want), for_ms: SHARE_MS, free: true, retry: 0 };
    const left = state.amount - state.used;
    if (left <= 0) {
      // While a share is out it may come back (contract 10 §2.4).
      const out = state.lent > now;
      const seconds = Math.max(1, Math.ceil((ends - now) / 1000));
      return { given: 0, for_ms: out ? 1_000 : ends - now, free: false, retry: out ? Math.min(seconds, SHARE_MS / 1000) : seconds };
    }
    const given = Math.min(Math.max(1, Math.floor(want)), Math.ceil(left / PART));
    const until = Math.min(now + SHARE_MS, ends);
    this.ctx.storage.sql.exec(
      "INSERT INTO counts (quota, key, window, used, amount, lent) VALUES (?1, ?2, ?3, ?4, ?5, ?6) " +
        "ON CONFLICT (quota, key) DO UPDATE SET window = excluded.window, used = excluded.used, amount = excluded.amount, lent = excluded.lent",
      quota,
      key,
      window,
      state.used + given,
      state.amount,
      until,
    );
    return { given, for_ms: until - now, free: false, retry: 0 };
  }

  /** Whether a request for `name` may be acted on under the quota of
   *  names `quota`: a name the window has is counted once (contract 10
   *  §2.3). The answer holds to the end of the window. */
  async named(quota: string, name: string): Promise<Share> {
    const sql = this.ctx.storage.sql;
    const { state, now, window, ends } = await this.#state(quota, "");
    if (state === null) return { given: 1, for_ms: SHARE_MS, free: true, retry: 0 };
    // What is used of the window is how many names it has.
    const { used, amount } = state;
    const known = sql.exec("SELECT 1 FROM names WHERE quota = ?1 AND name = ?2 AND window = ?3", quota, name, window).toArray().length > 0;
    if (!known && used >= amount) return { given: 0, for_ms: ends - now, free: false, retry: Math.max(1, Math.ceil((ends - now) / 1000)) };
    if (!known) {
      sql.exec("INSERT INTO names (quota, window, name) VALUES (?1, ?2, ?3)", quota, window, name);
      sql.exec("UPDATE counts SET used = ?3 WHERE quota = ?1 AND key = '' AND window = ?2", quota, window, used + 1);
    }
    return { given: 1, for_ms: ends - now, free: false, retry: 0 };
  }

  /** Counts refusals that places made without asking (contract 10
   *  §2.4): `[quota, key, how many]` each. */
  async refusals(list: [string, string, number][]): Promise<void> {
    for (const [quota, key, count] of list) {
      this.ctx.storage.sql.exec("INSERT INTO refused (quota, key, count) VALUES (?1, ?2, ?3) ON CONFLICT (quota, key) DO UPDATE SET count = count + excluded.count", quota, key, count);
    }
  }

  /** What is counted, and what was refused. */
  async read(): Promise<{ counted: Counted[]; refused: { quota: string; of: string; count: number }[]; names: { quota: string; names: number }[] }> {
    const sql = this.ctx.storage.sql;
    return {
      counted: sql.exec<Counted>("SELECT quota, key AS of, window, used, amount FROM counts ORDER BY quota, key").toArray(),
      refused: sql.exec<{ quota: string; of: string; count: number }>("SELECT quota, key AS of, count FROM refused ORDER BY quota, key").toArray(),
      names: sql.exec<{ quota: string; names: number }>("SELECT quota, COUNT(*) AS names FROM names GROUP BY quota ORDER BY quota").toArray(),
    };
  }

  /** For a test: forgets every count, so that a quota that is declared
   *  anew counts from nothing in a window that has begun. */
  async clear(): Promise<void> {
    for (const table of ["counts", "names", "refused"]) this.ctx.storage.sql.exec(`DELETE FROM ${table}`);
  }

  /** For a test: ends the object, which loses its memory. */
  async end(): Promise<void> {
    await this.ctx.storage.sync();
    this.ctx.abort("ended by a test");
  }
}
