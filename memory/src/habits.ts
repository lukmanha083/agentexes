import { idsOf, lifetime, predicate, typeDefs } from "./ontology";
import { nameOf, quoted, said } from "./profile";
import { subjectText } from "./search";
import { canonical, END, Rejected, type Sql } from "./sql";
import { about, countable, latest, type Said } from "./things";

// What someone usually does, counted from what happened to refer to them: the
// orders of a customer, the meetings of a person. Counted at each call, with
// no model, and kept nowhere. It is a guess of what comes next: no policy
// reads it, and what the person said goes before it.

export interface HabitsInput {
  id: string;
  /** Where they live, as "Europe/Paris". Without it neither the day of the week nor the part of the day is told. */
  zone?: string;
  /** A predicate, a number, that says when a thing of its type happened, in milliseconds. Default: when it began to refer to them. */
  when?: string;
  /** What happened before is not counted. Default: two years ago. */
  since?: number;
  /** The most habits told. Default: 10. */
  limit?: number;
}

export interface Habit {
  /** Names it, to refuse it: "customer/item/category=coffee". */
  key: string;
  /** The type of what happened, and the predicate by which it refers to them. */
  type: string;
  link: string;
  /** What it was like: a predicate, or two, or "weekday" or "part of the day". Left out if this is of all that happened. */
  what?: string;
  value?: string | boolean;
  /** Of an entity: what it is called. */
  name?: string;
  /** How often it was so, among the latest 200. */
  times: number;
  /** It was so in `count` of the latest `of`. */
  usual?: { count: number; of: number };
  /** The days from one to the next, if they are regular, and when the next is due. */
  every?: number;
  next?: number;
  last: number;
  /** The latest it was so of, the last first. */
  ids: string[];
}

export interface Habits {
  id: string;
  type: string;
  habits: Habit[];
  /** How many more there are. */
  omitted: number;
  /** All this as text for a model. */
  text: string;
}

const DAY = 24 * 60 * 60 * 1000;
const SINCE = 2 * 365 * DAY;
const LIMIT = 10;
/** How many of what happened are looked at, by each link, and how many of the latest say what is usual now. */
const LOOKED_AT = 200;
const LATEST = 10;
const AT_LEAST = 4;
const USUAL = 0.75;
/** A rhythm: so many of the gaps differ from the middle one by no more than this part of it, or a day. */
const REGULAR = 0.8;
const SLACK = 0.25;

interface Happening {
  id: string;
  type: string;
  link: string;
  at: number;
}
type Value = Pick<Said, "value" | "target">;

export function habits(sql: Sql, { id, zone, when, since, limit = LIMIT }: HabitsInput, now: number): Habits | null {
  const e = lifetime(sql, id);
  if (e === null) return null;
  const types = typeDefs(sql);
  const may = countable(types);
  const timed = when === undefined ? undefined : predicate(sql, when);
  if (timed !== undefined && timed.kind !== "number") throw new Rejected("request", `"${when}" is not a number, and so no time`);

  // What is over counts as well: a meeting that was is one that happened.
  const happened = sql.all<Happening>(
    `SELECT id, type, link, at FROM (
       SELECT id, type, link, at, row_number() OVER (PARTITION BY link ORDER BY at DESC, id) AS nth FROM (
         SELECT f.subject AS id, p.domain AS type, p.name AS link,
           CASE WHEN p.domain = ? THEN (SELECT json_extract(w.value, '$') FROM facts w
             WHERE w.subject = f.subject AND w.predicate = ? AND w.tx_to = ${END} AND w.valid_from <= ? ORDER BY w.valid_from DESC, w.row DESC LIMIT 1)
           ELSE min(f.valid_from) END AS at
         FROM predicates p JOIN facts f ON f.predicate = p.name
         WHERE p.kind = 'ref' AND f.value = ? AND f.tx_to = ${END} AND f.valid_from <= ? GROUP BY p.name, f.subject)
       WHERE at BETWEEN ? AND ?)
     WHERE nth <= ${LOOKED_AT} ORDER BY link, nth`,
    timed?.domain ?? null, when ?? null, now, canonical(id), now, since ?? now - SINCE, now,
  ).filter((h) => may(h.type));

  // What is of the person alone, and what an entity comes to by its lifecycle, is no habit.
  const like = (ids: string[]) => latest(about(sql, ids, may, now).filter((r) => r.steps === 0).map((r) => ({ ...r, hidden: r.hidden || r.value === id })));
  const near = like(happened.map((h) => h.id));
  const refs = [...near.values()].flatMap((of) => [...of.values()].flat()).filter((v) => v.target !== null);
  const far = like(refs.map((v) => v.value as string));

  const clock = calendar(zone);
  /** All that a thing that happened was like, by what is asked of it. */
  const was = (h: Happening): Map<string, Value[]> => {
    const all = new Map<string, Value[]>(near.get(h.id));
    for (const [name, values] of near.get(h.id) ?? []) {
      for (const v of values.filter((v) => v.target !== null)) {
        for (const [further, its] of far.get(v.value as string) ?? []) {
          const path = `${name}/${further}`;
          all.set(path, [...(all.get(path) ?? []), ...its]);
        }
      }
    }
    if (zone !== undefined) {
      const { weekday, part } = clock(h.at);
      all.set("@weekday", [{ value: weekday, target: null }]).set("@part", [{ value: part, target: null }]);
    }
    return all;
  };

  const found: Habit[] = [];
  /** Adds a habit, if those it was so of make one. `of`: all of which it is known whether it was so, or none if that says nothing. */
  const consider = (key: string, those: Happening[], of: Happening[], more: Partial<Habit>) => {
    if (those.length < AT_LEAST) return;
    const recent = of.slice(0, LATEST);
    const count = recent.filter((h) => those.includes(h)).length;
    const usual = count >= AT_LEAST && count >= USUAL * recent.length;
    const every = rhythm(those.map((h) => clock(h.at).day), clock(now).day);
    if (!usual && every === null) return;
    const [{ type, link, at: last }] = those;
    found.push({
      key, type, link, ...more, times: those.length,
      ...(usual && { usual: { count, of: recent.length } }),
      ...(every !== null && { every, next: last + every * DAY }),
      last, ids: those.slice(0, LATEST).map((h) => h.id),
    });
  };
  for (const [link, all] of grouped(happened, (h) => [h.link])) {
    consider(link, all, [], {});
    const known = new Map(all.map((h) => [h, was(h)]));
    for (const [what, of] of grouped(all, (h) => known.get(h)!.keys())) {
      const name = what === "@weekday" ? "weekday" : what === "@part" ? "part of the day" : what.replace("/", " ");
      const valuesOf = (h: Happening) => known.get(h)!.get(what)!;
      for (const [text, those] of grouped(of, (h) => new Set(valuesOf(h).map((v) => String(v.value))))) {
        const { value, target } = valuesOf(those[0]).find((v) => String(v.value) === text)!;
        consider(`${link}/${what}=${text}`, those, of, { what: name, value, ...(target !== null && nameOf(sql, value as string, now)) });
      }
    }
  }

  const refused = refusals(sql, id, types[e.type]?.refuses, now);
  const told = found
    .filter((h) => !refused(h))
    .sort((a, b) => b.times - a.times || b.last - a.last || (a.key < b.key ? -1 : 1));
  const shown = told.slice(0, limit);
  const omitted = told.length - shown.length;
  return {
    id, type: e.type, habits: shown, omitted,
    text: shown.length === 0 ? "" : [
      `${subjectText(id)} (${e.type}), what they usually do. Counted, not said by them: what is known of them goes before it, and it permits nothing.`,
      ...shown.map((h) => tell(h, (ms) => clock(ms).date)),
      ...(omitted === 0 ? [] : [`  and ${omitted} more, not told here`]),
    ].join("\n"),
  };
}

/** The days from one to the next, if they are regular and it was not given up since. */
export function rhythm(days: number[], today: number): number | null {
  const latest = [...new Set(days)].sort((a, b) => b - a).slice(0, LATEST);
  if (latest.length < AT_LEAST) return null;
  const gaps = latest.slice(1).map((d, i) => latest[i] - d);
  const sorted = [...gaps].sort((a, b) => a - b);
  const half = sorted.length >> 1;
  const middle = sorted.length % 2 === 1 ? sorted[half] : (sorted[half - 1] + sorted[half]) / 2;
  const regular = gaps.filter((g) => Math.abs(g - middle) <= Math.max(1, SLACK * middle)).length;
  return regular >= REGULAR * gaps.length && today <= latest[0] + 2 * middle ? Math.round(middle) : null;
}

/** Whether the person does not want to be told a habit. It is asked of all there is, as a reader need not see that it was refused to obey it. */
function refusals(sql: Sql, id: string, by: string | undefined, now: number): (h: Habit) => boolean {
  if (by === undefined) return () => false;
  const refused = sql.all<{ value: string }>(
    `SELECT value FROM main.facts WHERE subject = ? AND predicate = ? AND tx_to = ${END} AND valid_from <= ? AND valid_to > ?`, id, by, now, now,
  ).map((r) => JSON.parse(r.value) as string);
  return (h) => {
    // An entity may have been refused by an id it had before it was merged.
    const path = h.key.slice(0, h.key.length - String(h.value ?? "").length);
    const keys = typeof h.value === "string" ? idsOf(sql, h.value).map((v) => path + v) : [h.key];
    return refused.some((r) => r === "*" || keys.includes(r) || [`${r}/`, `${r}=`].some((start) => h.key.startsWith(start)));
  };
}

function tell(h: Habit, date: (ms: number) => string): string {
  const value = h.value === undefined ? "" : typeof h.value === "string" ? said(h.value, h.name) : h.value ? "yes" : "no";
  const parts = [
    h.usual ? `${h.usual.count} of the last ${h.usual.of}` : `${h.times} times`,
    ...(h.every === undefined ? [] : [`about every ${h.every === 1 ? "day" : `${h.every} days`}`]),
    `last ${date(h.last)}`,
    ...(h.next === undefined ? [] : [`next about ${date(h.next)}`]),
  ];
  return `  ${quoted(h.type)} by ${quoted(h.link)}${h.what === undefined ? "" : `, ${quoted(h.what)} ${value}`}: ${parts.join(", ")}`;
}

/** The day of a time where someone lives, or in UTC. */
function calendar(zone = "UTC") {
  const format = new Intl.DateTimeFormat("en-US", { timeZone: zone, hourCycle: "h23", weekday: "long", year: "numeric", month: "numeric", day: "numeric", hour: "numeric" });
  return (ms: number) => {
    const p = Object.fromEntries(format.formatToParts(ms).map(({ type, value }) => [type, value]));
    const midnight = Date.UTC(Number(p.year), Number(p.month) - 1, Number(p.day));
    const hour = Number(p.hour);
    return {
      day: midnight / DAY,
      date: new Date(midnight).toISOString().slice(0, 10),
      weekday: p.weekday,
      part: hour < 5 ? "night" : hour < 12 ? "morning" : hour < 18 ? "afternoon" : "evening",
    };
  };
}

function grouped<T>(items: T[], keys: (item: T) => Iterable<string>): Map<string, T[]> {
  const groups = new Map<string, T[]>();
  for (const item of items) {
    for (const key of keys(item)) {
      const group = groups.get(key);
      if (group === undefined) groups.set(key, [item]);
      else group.push(item);
    }
  }
  return groups;
}
