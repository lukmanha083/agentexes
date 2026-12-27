// One row for a reading against packed blocks, in one Durable Object: the
// measurement of timeseries/research.md §9. `scripts/bench.mjs` asks it.

import { DurableObject } from "cloudflare:workers";
import { Module } from "../src/module";

interface Env {
  BENCH: DurableObjectNamespace<Bench>;
}

const MINUTE = 60_000;
const DAY = 1440 * MINUTE;
/** Midnight, 1 November 2026. */
const START = 1_793_491_200_000;
const DAYS = 7;

export interface Load {
  devices: number;
  sensors: string[];
  every: number;
}

/** A series, and a range of time. */
type Range = [series: number, from: number, to: number];

/** Random numbers from 0 to 1 from a seed (mulberry32). */
function random(seed: number): () => number {
  return () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let z = Math.imul(seed ^ (seed >>> 15), seed | 1);
    z ^= z + Math.imul(z ^ (z >>> 7), z | 61);
    return ((z ^ (z >>> 14)) >>> 0) / 2 ** 32;
  };
}

/** The readings of a device by sensor, `[t, v, t, v, …]`: slow changes
 *  with noise in steps, as those of the native test. */
function device(load: Load, seed: number): Float64Array[] {
  const next = random(seed);
  const noise = (d: number) => (next() + next() + next() + next() - 2) * 1.73 * d;
  const steps = (v: number, n: number) => Math.round(v * n) / n;
  const beats = (DAYS * DAY) / load.every;
  const late = Math.floor(next() * (load.every - 20));
  const times = Array.from({ length: beats }, (_, i) => START + i * load.every + late + Math.floor(next() * 20));
  return load.sensors.map((sensor) => {
    const out: number[] = [];
    let walk = 0;
    for (const t of times) {
      const sun = Math.sin(((t - START) / DAY) * 2 * Math.PI);
      walk = walk * 0.9995 + noise(0.01);
      const warm = 21 + 4 * sun + walk;
      const damp = 55 - 10 * sun + 3 * walk;
      const v =
        sensor === "temperature" ? steps(warm + noise(0.03), 100)
        : sensor === "humidity" ? steps(damp + noise(0.1), 10)
        : sensor === "pressure" ? steps(1009 + 8 * walk + noise(0.1), 10)
        : sensor === "light" ? Math.round(Math.max(sun, 0) * 20_000 * (1 + noise(0.1)))
        : sensor === "dew" ? warm - (100 - damp) / 5.1
        : Math.round(4000 + 100 * walk + noise(3));
      if (next() >= 0.005) out.push(t, v);
    }
    return Float64Array.from(out);
  });
}

export class Bench extends DurableObject<Env> {
  #load!: Load;
  /** What was sent, by series. */
  #all: Float64Array[] = [];
  #sent: number[] = [];
  #module!: Module;
  #rows = 0;
  readonly #out = new Float64Array(1 << 18);

  begin(load: Load): number {
    this.#load = load;
    this.#all = Array.from({ length: load.devices }, (_, i) => device(load, 1000 + i)).flat();
    this.#sent = this.#all.map(() => 0);
    this.#module = new Module(this.ctx.storage.sql);
    this.ctx.storage.sql.exec("CREATE TABLE reading (series INTEGER, t INTEGER, v REAL NOT NULL, PRIMARY KEY (series, t)) WITHOUT ROWID");
    return this.#all.reduce((sum, one) => sum + one.length / 2, 0);
  }

  /** A day of syncs, each device every 5 minutes at a time of its own, and
   *  into both layouts. */
  day(nth: number): { rows: number; packed: number; arrivals: number } {
    const { devices, sensors } = this.#load;
    let arrivals = 0;
    // The last day ends with a sync of what is left.
    const beats = nth === DAYS - 1 ? 289 : 288;
    for (let beat = 1; beat <= beats; beat += 1) {
      for (let of = 0; of < devices; of += 1) {
        const now = START + nth * DAY + (beat + of / devices) * 5 * MINUTE;
        const input = [Math.floor(now), of];
        const rows: [number, Float64Array][] = [];
        for (let i = 0; i < sensors.length; i += 1) {
          const series = of * sensors.length + i;
          const all = this.#all[series]!;
          const from = this.#sent[series]!;
          let to = from;
          while (to < all.length && all[to]! < now) to += 2;
          this.#sent[series] = to;
          if (to === from) continue;
          const sent = all.subarray(from, to);
          input.push(i, sent.length / 2, ...sent);
          rows.push([series, sent]);
        }
        if (rows.length === 0) continue;
        arrivals += 1;
        this.ctx.storage.transactionSync(() => this.#module.call("write", input));
        this.ctx.storage.transactionSync(() => {
          for (const [series, sent] of rows) {
            for (let at = 0; at < sent.length; at += 2) {
              this.#rows += this.ctx.storage.sql.exec("INSERT INTO reading VALUES (?1, ?2, ?3)", series, sent[at]!, sent[at + 1]!).rowsWritten;
            }
          }
        });
      }
    }
    this.ctx.storage.transactionSync(() => this.#module.call("close", [START + (nth + 1) * DAY + 60 * MINUTE]));
    return { rows: this.#rows, packed: this.#module.store.rows_written, arrivals };
  }

  /** Both give `[t, v, t, v, …]`. */
  #ask(packed: boolean, [series, from, to]: Range): Float64Array {
    if (packed) {
      const width = this.#load.sensors.length;
      return this.#module.call("read", [Math.floor(series / width), series % width, from, to, 1 << 17]).subarray(1);
    }
    let at = 0;
    const rows = this.ctx.storage.sql.exec("SELECT t, v FROM reading WHERE series = ?1 AND t BETWEEN ?2 AND ?3 ORDER BY t", series, from, to);
    for (const [t, v] of rows.raw<[number, number]>()) {
      this.#out[at] = t;
      this.#out[at + 1] = v;
      at += 2;
    }
    return this.#out.slice(0, at);
  }

  /** Asks for every range so many times, and says how much that gave. */
  ask(packed: boolean, ranges: Range[], times: number): number {
    let floats = 0;
    for (let i = 0; i < times; i += 1) for (const range of ranges) floats += this.#ask(packed, range).length;
    return floats;
  }

  /** Holds the answers of both against what was sent. */
  check(ranges: Range[]): number {
    let wrong = 0;
    for (const range of ranges) {
      const [series, from, to] = range;
      const all = this.#all[series]!;
      let first = 0;
      while (first < all.length && all[first]! < from) first += 2;
      let last = first;
      while (last < all.length && all[last]! <= to) last += 2;
      const right = all.subarray(first, last);
      for (const packed of [true, false]) {
        const out = this.#ask(packed, range);
        if (out.length !== right.length || out.some((n, i) => !Object.is(n, right[i]))) wrong += 1;
      }
    }
    return wrong;
  }
}

export default {
  async fetch(request, env) {
    const { name, call, args } = await request.json<{ name: string; call: "begin" | "day" | "ask" | "check"; args: never }>();
    const bench = env.BENCH.getByName(name) as unknown as Record<string, (...args: unknown[]) => Promise<unknown>>;
    return Response.json(await bench[call]!(...(args as unknown[])));
  },
} satisfies ExportedHandler<Env>;
