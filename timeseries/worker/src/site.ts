import { DurableObject } from "cloudflare:workers";
import { Module, Refused, type Wrong } from "./module";

const HOUR = 3_600_000;
const DAY = 24 * HOUR;

/** The steps of a summary, by the numbers the module gives them. */
export const STEPS = ["minute", "hour", "day"] as const;
export type Step = (typeof STEPS)[number];

/** The most readings, and the most summaries, of one answer. */
export const MOST = 100_000;

/** The most days something is kept, if not for good. */
const DAYS = 36_500;

/** A time in milliseconds since 1970, and a number. */
export type Reading = [t: number, v: number];

export interface Channel {
  channel: number;
  readings: Reading[];
}

export interface Written {
  kept: number;
  /** Left out: of a time whose readings were deleted. */
  old: number;
  /** Left out: ahead of the clock, or before 1970. */
  wrong_time: number;
  /** Left out: not a finite number. */
  not_finite: number;
}

export interface Summary {
  t: number;
  count: number;
  min: number;
  max: number;
  sum: number;
}

/** For how many days what is kept; what is not named is kept for good. */
export type Keep = Partial<Record<"readings" | Step, number>>;

const told = ([kept, old, wrong_time, not_finite]: Float64Array): Written => ({
  kept: kept!,
  old: old!,
  wrong_time: wrong_time!,
  not_finite: not_finite!,
});

/** The readings of one device or one site, in a Durable Object. */
export class Site extends DurableObject<Env> {
  #module: Module | null = null;
  #armed = false;

  /** Does `work` with the database. After an error that is not the
   *  caller's, the next call opens it again from the rows. */
  #with<T>(work: (module: Module) => T): T {
    try {
      return work((this.#module ??= new Module(this.ctx.storage.sql)));
    } catch (error) {
      if (!(error instanceof Refused)) this.#module = null;
      throw error;
    }
  }

  /** The same for what writes: all of it is stored, or nothing. */
  #change<T>(work: (module: Module) => T): T {
    try {
      return this.#with((module) => this.ctx.storage.transactionSync(() => work(module)));
    } catch (error) {
      // The rows are as before, and the memory may not be: a call before
      // the one that was refused may have changed it.
      this.#module = null;
      throw error;
    }
  }

  /** Stores what a source sent. It is durable when the answer arrives. */
  async write(source: number, channels: Channel[]): Promise<Written> {
    const input = [Date.now(), source];
    for (const { channel, readings } of channels) {
      input.push(channel, readings.length);
      for (const [t, v] of readings) input.push(t, v);
    }
    const done = this.#change((module) => module.call("write", input));
    await this.#arm();
    return told(done);
  }

  /** The same with a batch as a device sends it (contract C6 §6.5). One
   *  that is wrong is not an error of the caller, who has to acknowledge it
   *  to the device: the answer says what is wrong, and nothing is stored. */
  async batch(source: number, batch: Uint8Array): Promise<Written | { wrong: Wrong }> {
    const done = this.#change((module) => module.batch(Date.now(), source, batch));
    if (typeof done === "string") return { wrong: done };
    await this.#arm();
    return told(done);
  }

  /** The readings from `from` to `to`, both taken in. With `more`, there
   *  are others after the last one given. */
  read(source: number, channel: number, from: number, to: number, limit = MOST): { readings: Reading[]; more: boolean } {
    if (!(limit >= 1 && limit <= MOST)) throw new Refused(`a limit is from 1 to ${MOST}`);
    const out = this.#with((module) => module.call("read", [source, channel, from, to, limit]));
    const readings: Reading[] = [];
    for (let at = 1; at < out.length; at += 2) readings.push([out[at]!, out[at + 1]!]);
    return { readings, more: out[0] === 1 };
  }

  /** The summaries of the steps that begin from `from` to `to`. */
  summaries(source: number, channel: number, step: Step, from: number, to: number): Summary[] {
    const by = STEPS.indexOf(step);
    const length = [HOUR / 60, HOUR, DAY][by];
    if (length === undefined) throw new Refused(`a step is one of ${STEPS.join(", ")}`);
    if ((to - from) / length > MOST) throw new Refused(`more than ${MOST} steps`);
    const out = this.#with((module) => module.call("summaries", [source, channel, by, from, to]));
    const summaries: Summary[] = [];
    for (let at = 0; at < out.length; at += 5) {
      const [t, count, min, max, sum] = out.subarray(at, at + 5);
      summaries.push({ t: t!, count: count!, min: min!, max: max!, sum: sum! });
    }
    return summaries;
  }

  /** Every series that was ever written. */
  series(): { source: number; channel: number }[] {
    const out = this.#with((module) => module.call("series", []));
    return Array.from({ length: out.length / 2 }, (_, i) => ({ source: out[2 * i]!, channel: out[2 * i + 1]! }));
  }

  /** The data centre the object is in, by its code, or null if it cannot
   *  tell. An object that was not there is made by this call. */
  async where(): Promise<string | null> {
    try {
      const trace = await fetch("https://www.cloudflare.com/cdn-cgi/trace");
      return /^colo=(\w+)$/m.exec(await trace.text())?.[1] ?? null;
    } catch {
      return null;
    }
  }

  /** Says for how many days things are kept. The next alarm deletes what
   *  is older. */
  async keep(keep: Keep): Promise<void> {
    for (const [what, days] of Object.entries(keep)) {
      if (what !== "readings" && !STEPS.includes(what as Step)) throw new Refused(`nothing is called ${what}`);
      if (!Number.isInteger(days) || days < 1 || days > DAYS) throw new Refused(`days are a whole number from 1 to ${DAYS}`);
    }
    this.ctx.storage.kv.put("keep", keep);
    await this.#arm();
  }

  /** Once a day: closes the day before, and deletes what is not kept. If it
   *  fails, it comes again: the platform gives up after some times, and a
   *  site that is not written to would never have another. */
  override async alarm(): Promise<void> {
    // Whatever comes of it, this alarm is gone.
    this.#armed = false;
    try {
      this.#tidy(Date.now());
    } catch (error) {
      console.error(error);
      await this.ctx.storage.setAlarm(Date.now() + HOUR);
    }
    await this.#arm();
  }

  #tidy(now: number): void {
    this.#change((module) => {
      module.call("close", [now]);
      const keep = this.ctx.storage.kv.get<Keep>("keep") ?? {};
      for (const [what, days] of Object.entries(keep)) {
        module.call("delete", [STEPS.indexOf(what as Step), now - days * DAY]);
      }
    });
  }

  /** Has the alarm come in the first hours of the next day, at a minute of
   *  the object's own. A day is closed an hour after its end. */
  async #arm(): Promise<void> {
    if (this.#armed) return;
    if ((await this.ctx.storage.getAlarm()) === null) {
      const minutes = parseInt(this.ctx.id.toString().slice(0, 4), 16) % 60;
      const midnight = (Math.floor(Date.now() / DAY) + 1) * DAY;
      await this.ctx.storage.setAlarm(midnight + HOUR + (1 + minutes) * 60_000);
    }
    this.#armed = true;
  }
}
