/** The shares a place holds of the quotas of its namespace (contract 10
 *  §2.3): the uses it may give out without asking the counter again.
 *
 *  A place asks for as many uses as it made in its last share, and for
 *  twice as many when that share was used up before its time: so one
 *  that is asked little holds little, and what is held and not made
 *  when a share ends is small. Nothing is given back. */

import type { Quotas, Share } from "./quotas";

/** The most uses one share is asked for. */
const MOST_WANTED = 4096;

/** The most names a place remembers as counted. */
const MOST_NAMES = 4096;

/** For how long a quota that was not declared is taken as such when
 *  the counter is not reached. */
const FREE_MS = 10_000;

/** How long an ask of the counter is waited for by others that need
 *  the same share. */
const ASK_MS = 5_000;

/** Not more often than this are refusals told to the counter. */
const TELL_MS = 1_000;

interface Held {
  left: number;
  until: number;
  /** What was asked for, and what was used of what was given. */
  want: number;
  used: number;
  /** Of a share of nothing: when one may be asked for again, as a time. */
  again: number;
  /** Whether the quota was not declared, so that nothing bounds. */
  free: boolean;
}

/** A quota that refused: after how many seconds to ask again. */
export interface Over {
  retry: number;
}

export class Holder {
  #shares = new Map<string, Held>();
  /** The asks that are under way, each with when it began. */
  #asking = new Map<string, { ask: Promise<void>; at: number }>();
  /** The quotas of names that were not declared when last asked, each
   *  with the time until which that is gone by. */
  #free = new Map<string, number>();
  /** The names that are counted, each with the time until which. */
  #names = new Map<string, number>();
  #refused = new Map<string, number>();
  #told = 0;

  /** One use of the rate `quota` of `key` (of the namespace, if that
   *  is empty): null if it may be made. Fails when the counter cannot
   *  be reached, and the use may then not be made. */
  async use(counter: DurableObjectStub<Quotas>, quota: string, key: string): Promise<Over | null> {
    const id = `${quota}|${key}`;
    for (;;) {
      const now = Date.now();
      const share = this.#shares.get(id);
      if (share !== undefined && now < share.until) {
        if (share.left > 0) {
          share.left -= 1;
          share.used += 1;
          return null;
        }
        if (share.again > 0) return await this.#over(counter, quota, key, Math.max(1, Math.ceil((share.again - now) / 1000)));
      }
      // An ask of a request that was ended before it was answered is
      // never answered: one that is old is not waited for.
      const asking = this.#asking.get(id);
      if (asking !== undefined && now - asking.at < ASK_MS) {
        await asking.ask;
        continue;
      }
      // Used up before its time: twice as many. Ended with some left,
      // or with none asked: what was used.
      let want = 1;
      if (share !== undefined) want = share.left === 0 && share.again === 0 ? Math.min(share.want * 2, MOST_WANTED) : Math.max(1, share.used);
      const mine = { at: now } as { ask: Promise<void>; at: number };
      mine.ask = (async () => {
        // The share ends by when it was asked for: what the call took
        // is not added to its time.
        const at = Date.now();
        let given: Share;
        try {
          given = await counter.take(quota, key, want);
        } catch (error) {
          // A quota that was not declared when it was last asked for
          // bounds nothing, and a counter that is not reached does not
          // make it one: only what is counted waits for the counter.
          // An ask that a later one took the place of says nothing.
          if (share?.free !== true || this.#asking.get(id) !== mine) throw error;
          given = { given: 1, for_ms: FREE_MS, free: true, retry: 0 };
        }
        this.#shares.set(id, {
          left: given.free ? Number.MAX_SAFE_INTEGER : given.given,
          until: at + given.for_ms,
          want,
          used: 0,
          again: given.given === 0 ? at + given.retry * 1000 : 0,
          free: given.free,
        });
      })().finally(() => {
        if (this.#asking.get(id) === mine) this.#asking.delete(id);
      });
      this.#asking.set(id, mine);
      await mine.ask;
    }
  }

  /** Whether a request for `name` may be acted on under the quota of
   *  names `quota` (contract 10 §2.3): a name that was counted in this
   *  window and this life is not asked for again. */
  async name(counter: DurableObjectStub<Quotas>, quota: string, name: string): Promise<Over | null> {
    const id = `${quota}|${name}`;
    if ((this.#names.get(id) ?? 0) > Date.now()) return null;
    const at = Date.now();
    if ((this.#free.get(quota) ?? 0) > at) return null;
    let given: Share;
    try {
      given = await counter.named(quota, name);
    } catch (error) {
      // As of a rate: what was not declared is not made a quota by a
      // counter that is not reached.
      if (!this.#free.has(quota)) throw error;
      given = { given: 1, for_ms: FREE_MS, free: true, retry: 0 };
    }
    if (given.free) {
      this.#free.set(quota, at + given.for_ms);
      return null;
    }
    this.#free.delete(quota);
    if (given.given === 0) return await this.#over(counter, quota, "", given.retry);
    if (this.#names.size >= MOST_NAMES) this.#names.clear();
    this.#names.set(id, at + given.for_ms);
    return null;
  }

  /** Notes a refusal, which the counter is told of now and then
   *  (contract 10 §2.4), and gives it. */
  async #over(counter: DurableObjectStub<Quotas>, quota: string, key: string, retry: number): Promise<Over> {
    await this.refused(counter, quota, key);
    return { retry };
  }

  /** Notes a refusal for `quota` of `key`. A counter that cannot be
   *  told keeps nothing from being refused. */
  async refused(counter: DurableObjectStub<Quotas>, quota: string, key: string): Promise<void> {
    const id = `${quota}|${key}`;
    this.#refused.set(id, (this.#refused.get(id) ?? 0) + 1);
    const now = Date.now();
    if (now - this.#told < TELL_MS) return;
    this.#told = now;
    const counts = [...this.#refused];
    this.#refused.clear();
    try {
      await counter.refusals(
        counts.map(([id, count]): [string, string, number] => {
          const [quota, key] = id.split("|") as [string, string];
          return [quota, key, count];
        }),
      );
    } catch {
      for (const [id, count] of counts) this.#refused.set(id, (this.#refused.get(id) ?? 0) + count);
    }
  }

  /** For a test: forgets what is held. */
  clear(): void {
    this.#shares.clear();
    this.#names.clear();
    this.#free.clear();
  }
}
