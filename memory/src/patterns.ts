// What goes together among many things of a type, counted: "of 100 orders that
// came late, 60 were refunded; of the others, 20 in 100". Functions alone, over
// what was read from a store. Most of what is here keeps chance out: see
// research.md §17.

/** One thing of the type looked at, as an order. */
export interface Thing {
  id: string;
  /** When it began. */
  born: number;
  /** What it is like, by predicate. What is not known is left out. */
  values: Record<string, string[]>;
  /** What became so of it, and when. */
  changes: { what: string; value: string; at: number }[];
  /** What it belongs to, by the predicate that says so: the customer of an order. Things of one group are alike, and are no proof apart. */
  groups: Record<string, string | string[]>;
  /** From how many things `values` were read, by path: how many orders a customer has, under "<customer". */
  sizes?: Record<string, number>;
  /** The predicates of which something was said that is over: it is not in `values`, but was no less known. */
  over?: Set<string>;
}

export interface Side {
  what: string;
  value: string;
}

export interface Pattern {
  shape: "with" | "then";
  /** Where this is so, `goes` is so more often. */
  where: Side;
  goes: Side;
  /** Of `among` where it is so, and of `others` where it is not, how many have `goes`. */
  holds: number;
  among: number;
  othersHold: number;
  others: number;
  /** How likely chance alone does this, for one pair. */
  p: number;
  /** What goes with both, and without which this would not be told. */
  through: Side[];
  /** Some it holds for, and some for which `where` is so and `goes` is not. */
  ids: string[];
  but: string[];
}

export interface Found {
  patterns: Pattern[];
  /** How many pairs were looked at. */
  pairs: number;
}

export interface Look {
  /** Only what goes with this predicate. */
  about?: string;
  /** The days in which one follows the other. Without it, nothing is asked of time. */
  within?: number;
  /** Pairs of predicates that the ontology makes go together: these are no discovery. */
  made?: (a: string, b: string) => boolean;
  now: number;
}

const DAY = 24 * 60 * 60 * 1000;
const CHANCE = 0.01;
export const AT_LEAST = 10;
const TIMES = 1.5;
/** Of more values than this, a predicate is left out. */
export const DISTINCT = 50;
/** How far one looks for another of the same age, before and after, in the order in which they began. */
const NEAR = 200;
const EXAMPLES = 5;
/** Of so many groups by one predicate a thing is taken to be, as a meeting has members. */
const RANKS = 4;
/** How many things that began one after another are compared with each other. */
const BAND = 10;

interface Feature extends Side {
  has: Uint32Array;
  known: Uint32Array;
  /** Its predicate has no other value, and so nothing says "no": where it is missing it may be that nobody wrote it. */
  mark: boolean;
  /** A thing may have more than one of them, as an order has items. */
  many: boolean;
}

export function patterns(things: Thing[], { about, within, made = () => false, now }: Look): Found {
  const features = featuresOf(things);
  const groups = groupsOf(things);
  const alone = Int32Array.from(things.keys());
  const order = [...things.keys()].sort((a, b) => things[a].born - things[b].born);
  const byAge = bandsOf(order);
  // By how many things it was read from, for each path of which one has more than another.
  const bySize = new Map<string, number[][]>();
  for (const path of new Set(things.flatMap((t) => Object.keys(t.sizes ?? {})))) {
    const size = things.map((t) => t.sizes?.[path] ?? 0);
    if (new Set(size.filter((n) => n > 0)).size > 1) bySize.set(path, bandsOf(order, size));
  }
  const seen = new Map<string, ReturnType<typeof countsOf>>();
  const manyOf = (what: string) => {
    if (!seen.has(what)) seen.set(what, countsOf(things, order, what));
    return seen.get(what)!;
  };
  const found: (Omit<Pattern, "ids" | "but" | "through"> & { again: (limit: number) => number; some: (so: 0 | 1) => number[]; x?: Feature; y?: Feature })[] = [];
  let pairs = 0;

  for (const [i, x] of features.entries()) {
    for (const y of features.slice(i + 1)) {
      if ((x.what === y.what && !x.many) || (x.mark && y.mark) || made(x.what, y.what) || (about !== undefined && x.what !== about && y.what !== about)) continue;
      const t = table(x, y);
      // Whether a pair is looked at must not depend on how often the two meet.
      if (Math.min(t.x, t.y) < AT_LEAST || t.x === t.all || t.y === t.all) continue;
      pairs++;
      if (t.both < AT_LEAST) continue;
      const [where, goes] = y.what === about || (x.what !== about && t.both / t.x >= t.both / t.y) ? [x, y] : [y, x];
      const s = where === x ? t : { ...t, x: t.y, y: t.x };
      if (ratio(s) < TIMES) continue;
      const again = (limit: number) => {
        // Who has many of something has more of each: they are compared with those who have as many. Nor are the
        // values enough: of 15 orders one is late sooner than of two.
        const alike: Alike[] = [{ bands: byAge }];
        for (const what of new Set([x, y].filter((f) => f.many).map((f) => f.what))) {
          const { bands, owed } = manyOf(what);
          if (x.what === y.what) alike.push({ bands, owed: owed(x.value, y.value) });
          else if (features.filter((f) => f.what === what).length > 2) alike.push({ bands });
        }
        for (const [path, bands] of bySize) if ([x, y].some((f) => f.what.startsWith(`${path}/`))) alike.push({ bands });
        const over = (of: Groups["of"]) => worst(alike, ({ bands, owed }) => apart(of, bands, x, y, owed), limit);
        // It must hold over the groups, each one voice, or else within them.
        return Math.max(over(alone), worst(besides(groups, x, y), (g) => 2 * Math.min(over(g.of), apart(alone, g.each, x, y)), limit));
      };
      const some = (so: 0 | 1) => [...things.keys()].filter((i) => has(where.has, i) && has(goes.known, i) && has(goes.has, i) === so);
      found.push({ shape: "with", where: side(where), goes: side(goes), holds: s.both, among: s.x, othersHold: s.y - s.both, others: s.all - s.x, p: fisher(s), again, some, x, y });
    }
  }
  if (within !== undefined) {
    const events = eventsOf(things);
    const span = within * DAY;
    for (const a of events) {
      if (a.what === about) continue;
      const matched = match(things, order, a.at, span, now);
      for (const b of events) {
        if (a.what === b.what || (a.mark && b.mark) || made(a.what, b.what) || (about !== undefined && b.what !== about)) continue;
        const known = (i: number) => [a, b].every((e) => e.mark || things[i].values[e.what] !== undefined || things[i].over?.has(e.what));
        const came = (thing: number, age: number) => (b.at[thing] <= age + span ? 1 : 0);
        const compared = (matched: Match[]) => matched
          .filter(({ of, as, age }) => [of, as].every((i) => !(b.at[i] <= age) && known(i)))
          .map(({ of, as, age }) => ({ of, as, here: came(of, age), there: came(as, age) }));
        const each = compared(matched);
        if (each.length < AT_LEAST) continue;
        pairs++;
        const holds = sum(each.map((e) => e.here));
        const othersHold = sum(each.map((e) => e.there));
        if (holds < AT_LEAST || holds < TIMES * othersHold) continue;
        const again = (limit: number) => worst(besides(groups, a, b), (g) => {
          const over = Math.max(...(["of", "as"] as const).map((one) => clustered(summed(g.of, each, one))));
          const inside = compared(match(things, order, a.at, span, now, g.of));
          return 2 * Math.min(over, signs(inside));
        }, limit);
        const some = (so: 0 | 1) => each.filter((e) => e.here === so).map((e) => e.of);
        found.push({ shape: "then", where: side(a), goes: side(b), holds, among: each.length, othersHold, others: each.length, p: signs(each), again, some });
      }
    }
  }

  // What is dear to work out is asked only of what stands so far.
  const stands = (f: { p: number }) => f.p <= CHANCE / pairs;
  const sure = found.filter(stands).map((f) => ({ ...f, p: Math.max(f.p, f.again(CHANCE / pairs)) })).filter(stands).sort((a, b) => a.p - b.p);
  const told = sure.filter((f, i) => !sure.some((g, j) => mirrors(f, g) && (times(g) > times(f) || (times(g) === times(f) && j < i))));
  const examples = (of: number[]) => of.slice(0, EXAMPLES).map((i) => things[i].id);
  return {
    patterns: told.map(({ x, y, again: _a, some, ...f }) => ({
      ...f, ids: examples(some(1)), but: examples(some(0)),
      through: x === undefined || y === undefined ? [] : features.filter((z) => z.what !== x.what && z.what !== y.what && explains(z, x, y)).map(side),
    })),
    pairs,
  };
}

/** The worst of what must all hold, or the first that is too bad: the rest does not matter then. */
function worst<T>(list: T[], p: (one: T) => number, limit: number): number {
  let most = 0;
  for (const one of list) if ((most = Math.max(most, p(one))) > limit) break;
  return most;
}

/** How many times as often. */
const times = (f: Pick<Pattern, "holds" | "among" | "others" | "othersHold">) => (f.holds / f.among) * (f.others / Math.max(f.othersHold, 0.5));

/** Whether the two say one thing, the one of what is so and the other of what is not: that the late are refunded, and the punctual not. The one that says more is told. */
const mirrors = (f: { x?: Feature; y?: Feature }, g: typeof f) =>
  f.x !== undefined && g.x !== undefined && f.x.what === g.x.what && f.y!.what === g.y!.what &&
  f.x.known.every((known, w) => {
    const both = known & f.y!.known[w];
    return ((f.x!.has[w] ^ g.x!.has[w]) & both) === both && ((f.y!.has[w] ^ g.y!.has[w]) & both) === both;
  });

const side = ({ what, value }: Side): Side => ({ what, value });
export const sum = (list: number[]) => list.reduce((a, b) => a + b, 0);

// Sets of things, a bit for each.
const bits = (n: number) => new Uint32Array((n + 31) >> 5);
const add = (set: Uint32Array, i: number) => { set[i >> 5] |= 1 << (i & 31); };
const has = (set: Uint32Array, i: number) => (set[i >> 5] >>> (i & 31)) & 1;
function count(word: number): number {
  word -= (word >>> 1) & 0x55555555;
  word = (word & 0x33333333) + ((word >>> 2) & 0x33333333);
  return (((word + (word >>> 4)) & 0x0f0f0f0f) * 0x01010101) >>> 24;
}

function featuresOf(things: Thing[]): Feature[] {
  const by = new Map<string, Map<string, Uint32Array>>();
  const known = new Map<string, Uint32Array>();
  const many = new Set<string>();
  for (const [i, t] of things.entries()) {
    for (const [what, values] of Object.entries(t.values)) {
      const of = by.get(what) ?? new Map<string, Uint32Array>();
      by.set(what, of);
      if (!known.has(what)) known.set(what, bits(things.length));
      add(known.get(what)!, i);
      if (values.length > 1) many.add(what);
      for (const value of values) {
        if (!of.has(value)) of.set(value, bits(things.length));
        add(of.get(value)!, i);
      }
    }
  }
  return [...by].flatMap(([what, of]) => {
    if (of.size > DISTINCT) return [];
    // Of a mark, one that is missing is taken as not so, against what is known of the other.
    const all = of.size === 1 ? bits(things.length).fill(~0) : known.get(what)!;
    if (of.size === 1 && things.length & 31) all[all.length - 1] = (1 << (things.length & 31)) - 1;
    return [...of].map(([value, set]) => ({ what, value, has: set, known: all, mark: of.size === 1, many: many.has(what) }));
  });
}

interface Table {
  both: number;
  x: number;
  y: number;
  all: number;
}

/** Counts two features where both are known, and in `only`, or outside of it. */
function table(x: Feature, y: Feature, only?: Uint32Array, outside = false): Table {
  const t = { both: 0, x: 0, y: 0, all: 0 };
  for (let w = 0; w < x.has.length; w++) {
    let known = x.known[w] & y.known[w];
    if (only !== undefined) known &= outside ? ~only[w] : only[w];
    t.all += count(known);
    t.x += count(known & x.has[w]);
    t.y += count(known & y.has[w]);
    t.both += count(known & x.has[w] & y.has[w]);
  }
  return t;
}

/** How many times as often y is so where x is, as where it is not. */
const ratio = (t: Table) => t.both / t.x / ((t.y - t.both) / (t.all - t.x) || Number.MIN_VALUE);

/** If things are told apart by z, whether x and y go together no more, or too little to be told. By Mantel and Haenszel. */
function explains(z: Feature, x: Feature, y: Feature): boolean {
  let here = 0;
  let there = 0;
  for (const outside of [false, true]) {
    const t = table(x, y, z.has, outside);
    if (t.all === 0) continue;
    here += (t.both * (t.all - t.x)) / t.all;
    there += ((t.y - t.both) * t.x) / t.all;
  }
  // Also if z and x are the same things: then there is nothing left to compare.
  return here <= TIMES * there;
}

const logs: number[] = [0];
/** The logarithm of n! */
function lf(n: number): number {
  for (let i = logs.length; i <= n; i++) logs.push(logs[i - 1] + Math.log(i));
  return logs[n];
}
const choose = (n: number, k: number) => lf(n) - lf(k) - lf(n - k);

/** Fisher's exact test: how likely the two meet as often as this, or more, if they have nothing to do with each other. */
export function fisher(t: Table): number {
  let p = 0;
  for (let k = t.both; k <= Math.min(t.x, t.y); k++) if (t.y - k <= t.all - t.x) p += Math.exp(choose(t.x, k) + choose(t.all - t.x, t.y - k) - choose(t.all, t.y));
  return Math.min(1, p);
}

/** A sign test: how likely it came to as many more here than there. */
function signs(each: { here: number; there: number }[]): number {
  const k = each.filter((e) => e.here > e.there).length;
  const n = k + each.filter((e) => e.here < e.there).length;
  let p = 0;
  for (let i = k; i <= n; i++) p += Math.exp(choose(n, i) - n * Math.LN2);
  return Math.min(1, p);
}

interface Groups {
  what: string;
  /** The number of the group of each thing. One that is in none is alone. */
  of: Int32Array;
  /** The things of each. */
  each: number[][];
}

/** The groups in which more than one thing is. Who is in many by one predicate is in the most common first, and by each of them is asked apart. */
function groupsOf(things: Thing[]): Groups[] {
  return [...new Set(things.flatMap((t) => Object.keys(t.groups)))]
    .flatMap((what) => {
      const all = things.map((t) => [t.groups[what] ?? []].flat());
      const often = new Map<string, number>();
      for (const group of all.flat()) often.set(group, (often.get(group) ?? 0) + 1);
      for (const its of all) its.sort((a, b) => often.get(b)! - often.get(a)! || (a < b ? -1 : 1));
      return Array.from({ length: RANKS }, (_, rank) => {
        const numbers = new Map<string | number, number>();
        const each: number[][] = [];
        const of = Int32Array.from(all, (its, i) => {
          const group = its[rank] ?? i;
          const n = numbers.get(group) ?? each.push([]) - 1;
          numbers.set(group, n);
          each[n].push(i);
          return n;
        });
        return { what, of, each };
      });
    })
    .filter(({ each, of }) => each.length < of.length);
}

/** The groups that are not themselves what is looked at. */
const besides = (groups: Groups[], ...sides: Side[]) => groups.filter((g) => !sides.some(({ what }) => g.what === what || g.what.startsWith(`${what}/`)));

/** The things that began one after another, some at a time, or by another measure and then so. `order`: all, the oldest first. */
function bandsOf(order: number[], by?: number[]): number[][] {
  const sorted: number[][] = [];
  for (const i of order) (sorted[by?.[i] ?? 0] ??= []).push(i);
  const all = sorted.flat();
  return Array.from({ length: Math.ceil(all.length / BAND) }, (_, b) => all.slice(b * BAND, (b + 1) * BAND));
}

/** Things that are compared with each other, and what those of each band are owed. */
interface Alike {
  bands: number[][];
  owed?: number[];
}

/**
 * The things by how many values of a predicate they have. Among those that have
 * as many, one value leaves less room for another: by chance alone two of them
 * meet less often than each does by itself. `owed` is how much less, in each
 * band, as what is in season changes (Hájek's approximation for draws of a
 * fixed number). It is nothing for a value that hardly ever meets some other,
 * as red and blue: they make room for each other, and not for a size.
 */
function countsOf(things: Thing[], order: number[], what: string) {
  const bands = bandsOf(order, things.map((t) => t.values[what]?.length ?? 0));
  const spreads = bands.map((band) => {
    const known = band.flatMap((i) => (things[i].values[what] === undefined ? [] : [things[i].values[what]]));
    const share = new Map<string, number>();
    for (const value of known.flat()) share.set(value, (share.get(value) ?? 0) + 1 / known.length);
    const of = new Map([...share].map(([value, p]) => [value, p * (1 - p)]));
    return { n: known.length, share, of, all: sum([...of.values()]) };
  });
  const less = ({ of, all }: (typeof spreads)[number], x: string, y: string) => (all < 1e-9 ? 0 : ((of.get(x) ?? 0) * (of.get(y) ?? 0)) / all);
  // How often two values meet, less how often they would by chance.
  const values = [...new Set(things.flatMap((t) => t.values[what] ?? []))];
  const number = new Map(values.map((v, k) => [v, k]));
  const [meet, would] = [0, 1].map(() => values.map(() => new Float64Array(values.length)));
  for (const t of things) {
    const its = (t.values[what] ?? []).map((v) => number.get(v)!);
    for (const a of its) for (const b of its) meet[a][b]++;
  }
  for (const s of spreads) for (const [x, p] of s.share) for (const [y, q] of s.share) would[number.get(x)!][number.get(y)!] += s.n * (p * q - less(s, x, y));
  const apart = new Set(values.filter((_, a) => values.some((_, b) => a !== b && would[a][b] >= 5 && meet[a][b] < would[a][b] / 2)));
  return { bands, owed: (x: string, y: string) => (apart.has(x) || apart.has(y) ? undefined : spreads.map((s) => less(s, x, y))) };
}

/**
 * As `fisher`, if the things of a group are taken as one voice, and each is
 * compared only with those that began about when it did: to an old order more
 * has happened than to a new one, and in December all is other than in May.
 */
function apart(of: Groups["of"], bands: number[][], x: Feature, y: Feature, owed?: number[]): number {
  const sums = new Float64Array(of.length);
  // So many voices have a say in it as there are groups with the rarer of the two.
  const [vx, vy] = [new Set<number>(), new Set<number>()];
  for (const [b, band] of bands.entries()) {
    let [n, nx, ny] = [0, 0, 0];
    for (const i of band) {
      if (!has(x.known, i) || !has(y.known, i)) continue;
      n++;
      if (has(x.has, i)) { nx++; vx.add(of[i]); }
      if (has(y.has, i)) { ny++; vy.add(of[i]); }
    }
    // One of them is so of all here, or of none.
    if (owed === undefined && (nx % n === 0 || ny % n === 0)) continue;
    for (const i of band) if (has(x.known, i) && has(y.known, i)) sums[of[i]] += (has(x.has, i) - nx / n) * (has(y.has, i) - ny / n) + (owed?.[b] ?? 0) * (1 - 1 / n);
  }
  return clustered(sums, Math.min(vx.size, vy.size));
}

/** What came more often after than without, by the group of the one or the other. */
function summed(of: Groups["of"], each: { of: number; as: number; here: number; there: number }[], one: "of" | "as"): Float64Array {
  const sums = new Float64Array(of.length);
  for (const e of each) sums[of[e[one]]] += e.here - e.there;
  return sums;
}

/** How likely a sum is so far above zero, if each group is one voice: Student's t over the sums of the groups. */
function clustered(sums: Float64Array, voices = Infinity): number {
  let [total, squares, some] = [0, 0, 0];
  for (const n of sums) {
    if (n === 0) continue;
    total += n;
    squares += n * n;
    some++;
  }
  const free = Math.min(voices, some) - 1;
  return free < 1 ? 1 : student(total / Math.sqrt(squares), free);
}

/** The upper tail of Student's t, by Simpson's rule over the angle. */
export function student(t: number, free: number): number {
  if (t <= 0) return 1;
  const f = (a: number) => Math.cos(a) ** (free - 1);
  const area = (a: number, b: number, n: number) => {
    const h = (b - a) / n;
    let s = f(a) + f(b);
    for (let i = 1; i < n; i++) s += f(a + i * h) * (i % 2 === 1 ? 4 : 2);
    return (s * h) / 3;
  };
  const from = Math.atan(t / Math.sqrt(free));
  if (!halves.has(free)) halves.set(free, area(0, Math.PI / 2, 2000));
  // Further out than this there is nothing left of it.
  const to = Math.min(Math.PI / 2, from + 40 / ((free - 1) * Math.tan(from) || 1));
  return area(from, to, 200) / (2 * halves.get(free)!);
}
const halves = new Map<number, number>();

/** What became so, with the age at which it first did for each thing. */
function eventsOf(things: Thing[]): (Side & { at: number[]; mark: boolean })[] {
  const events = new Map<string, Side & { at: number[] }>();
  const kinds = new Map<string, Set<string>>();
  const seen = (what: string, value: string) => kinds.set(what, (kinds.get(what) ?? new Set()).add(value));
  for (const t of things) {
    for (const [what, values] of Object.entries(t.values)) for (const value of values) seen(what, value);
    for (const { what, value } of t.changes) seen(what, value);
  }
  for (const [i, t] of things.entries()) {
    for (const { what, value, at } of t.changes) {
      const key = JSON.stringify([what, value]);
      const e = events.get(key) ?? { what, value, at: [] };
      events.set(key, e);
      e.at[i] = Math.min(e.at[i] ?? Infinity, at - t.born);
    }
  }
  return [...events.values()].filter((e) => Object.keys(e.at).length >= AT_LEAST && kinds.get(e.what)!.size <= DISTINCT).map((e) => ({ ...e, mark: kinds.get(e.what)!.size === 1 }));
}

interface Match {
  of: number;
  as: number;
  age: number;
}

/**
 * For each thing that something happened to, another to which it had not at
 * the same age, the one that began nearest to it, each used once. As much
 * comes of itself with age, before and after are no fair comparison. Those
 * whose days are not over are left out. With `group`, the other is of the same.
 * `order`: all, the oldest first.
 */
function match(things: Thing[], order: number[], at: number[], span: number, now: number, group?: Groups["of"]): Match[] {
  const used = new Set<number>();
  const pairs: Match[] = [];
  for (const [place, of] of order.entries()) {
    const age = at[of];
    if (age === undefined || things[of].born + age + span > now) continue;
    const fits = (i: number | undefined) => i !== undefined && !used.has(i) && (group === undefined || group[i] === group[of]) && !(at[i] <= age) && things[i].born + age + span <= now;
    for (let d = 1; d <= NEAR; d++) {
      const as = [order[place - d], order[place + d]].find(fits);
      if (as === undefined) continue;
      used.add(as);
      pairs.push({ of, as, age });
      break;
    }
  }
  return pairs;
}
