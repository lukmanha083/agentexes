import { policies } from "./gate";
import { events, typeDefs, type TypeDef } from "./ontology";
import { AT_LEAST, DISTINCT, patterns, sum, type Pattern, type Side, type Thing } from "./patterns";
import { nameOf, quoted, said } from "./profile";
import { END, Rejected, type Sql } from "./sql";

// Reads what the things of a type are like, for habits.ts and patterns.ts to
// count: their words, yes or no and links, and the same of what they lead to.
// For patterns also of what leads to them: what the orders of a customer hold.

/** What may be counted, as the ontology says: `habits` of a type. */
export type Countable = (type: string, predicate?: string) => boolean;
export const countable = (types: Record<string, TypeDef>): Countable => (type, predicate) => {
  const { habits: only, name, refuses } = types[type] ?? {};
  if (only === false) return false;
  if (predicate === undefined) return true;
  // What they are called is of one alone, and what a person refused is theirs.
  return (only === undefined || only.includes(predicate)) && predicate !== name && predicate !== refuses;
};

export interface Said {
  subject: string;
  predicate: string;
  value: string | boolean;
  /** Of a link: the type it leads to. */
  target: string | null;
  many: boolean;
  /** 1 if its values are the steps of a lifecycle. */
  steps: number;
  from: number;
  to: number;
  /** It is there, but too long, or leads to what may not be counted. */
  hidden: boolean;
}

/** The longest value, as JSON, that is counted. */
const LONGEST = 200;

/** What was said of some entities that may be counted, the earliest first. */
export function about(sql: Sql, ids: Iterable<string>, may: Countable, now: number): Said[] {
  return sql
    .all<{ subject: string; predicate: string; domain: string; value: string; cardinality: string; steps: number; target: string | null; valid_from: number; valid_to: number }>(
      `SELECT f.subject, f.predicate, p.domain, f.value, p.cardinality, f.valid_from, f.valid_to, p.name IN (SELECT predicate FROM transitions) AS steps,
         CASE p.kind WHEN 'ref' THEN (SELECT type FROM main.entities WHERE id = json_extract(f.value, '$') AND tx_to = ${END}) END AS target
       FROM json_each(?) j CROSS JOIN facts f ON f.subject = j.value JOIN predicates p ON p.name = f.predicate
       WHERE f.tx_to = ${END} AND f.valid_from <= ? AND p.kind IN ('string', 'boolean', 'ref')
       ORDER BY f.valid_from, f.row`,
      JSON.stringify([...new Set(ids)]), now,
    )
    .filter((r) => may(r.domain, r.predicate))
    .map((r) => ({
      subject: r.subject, predicate: r.predicate, value: JSON.parse(r.value) as string | boolean, target: r.target, many: r.cardinality === "many",
      steps: r.steps, from: r.valid_from, to: r.valid_to, hidden: r.value.length > LONGEST || (r.target !== null && !may(r.target)),
    }));
}

/** What is so of each by predicate: of one value the latest, of many all. */
export function latest(rows: Said[]): Map<string, Map<string, Said[]>> {
  const known = new Map<string, Map<string, Said[]>>();
  for (const r of rows) {
    const of = known.get(r.subject) ?? new Map<string, Said[]>();
    known.set(r.subject, of);
    const its = (r.many && of.get(r.predicate)) || [];
    if (!r.hidden) its.push(r);
    of.set(r.predicate, its);
  }
  return known;
}

export interface PatternsInput {
  /** The type of the things among which patterns are looked for. */
  type: string;
  /** What is to be explained, as "refunded", "customer/tier" or "<customer/item". It finds more than looking at all. */
  about?: string;
  /** Also what follows what within so many days. */
  within?: number;
  /** The most patterns told. Default: 20. */
  limit?: number;
}

export interface Patterns {
  /** The surest first. */
  patterns: (Pattern & { where: Named; goes: Named; through: Named[] })[];
  /** How many more there are. */
  omitted: number;
  /** How many things, and how many pairs of what they are like, were looked at. */
  things: number;
  pairs: number;
  /** What was not looked at, and why. */
  notes: string[];
  /** All this as text for a model. */
  text: string;
}
export type Named = Side & { name?: string };

const THINGS = 5_000;
const BACK = 20_000;
const LIMIT = 20;
/** The most kinds of values, and of what follows what, that are looked at: a store does one thing at a time. */
const KINDS = 1_000;
const FOLLOWS = 2_500;

export function patternsOf(sql: Sql, { type, about: wanted, within, limit = LIMIT }: PatternsInput, now: number): Patterns {
  const types = typeDefs(sql);
  const may = countable(types);
  if (sql.all("SELECT 1 FROM types WHERE name = ?", type).length === 0) throw new Rejected("request", `unknown type "${type}"`);
  if (!may(type)) throw new Rejected("request", `the ontology lets nobody count a ${type}`);
  const notes: string[] = [];
  const found = sql.all<{ id: string; valid_from: number }>(`SELECT id, valid_from FROM entities WHERE type = ? AND tx_to = ${END} AND valid_from <= ? ORDER BY row DESC LIMIT ${THINGS + 1}`, type, now);
  if (found.length > THINGS) notes.push(`only the ${THINGS} written last were looked at`);
  const things = new Map<string, Thing>(found.slice(0, THINGS).map((e) => [e.id, { id: e.id, born: e.valid_from, values: Object.create(null), changes: [], groups: Object.create(null), sizes: Object.create(null) }]));

  const links = new Set<string>();
  const person = (v: Said) => v.target !== null && types[v.target]?.refuses !== undefined;
  /** One more that something is read from, on this path. */
  const grow = (t: Thing, path: string) => { t.sizes![path] = (t.sizes![path] ?? 0) + 1; };
  const put = (t: Thing, what: string, v: Said) => {
    // Of a person there are habits, and no pattern of many: they are one voice, and nothing more.
    if (person(v)) return;
    if (v.target !== null) links.add(what);
    const values = (t.values[what] ??= []);
    const value = String(v.value);
    // Of more than so many the predicate is left out.
    if (values.length <= DISTINCT && !values.includes(value)) values.push(value);
  };
  // What is over is so no more, though it was never replaced.
  const current = (rows: Said[]) => latest(rows.filter((r) => r.to > now));
  const own = about(sql, things.keys(), may, now);
  const ledTo = (rows: Said[]) => current(about(sql, rows.filter((r) => r.to > now && r.target !== null && !r.hidden).map((r) => r.value as string), may, now).filter((r) => r.steps === 0));
  const far = ledTo(own);
  const further = (v: Said) => (v.target === null ? [] : [...(far.get(v.value as string)?.values() ?? [])].flat());

  const began = new Map<string, number>();
  for (const r of own) if (r.from > 0) began.set(r.subject, Math.min(r.from, began.get(r.subject) ?? Infinity));
  for (const t of things.values()) if (t.born === 0) t.born = began.get(t.id) ?? 0;
  for (const r of own) {
    const t = things.get(r.subject)!;
    if (r.to <= now) (t.over ??= new Set()).add(r.predicate);
    if (r.from > t.born && !r.hidden && !person(r)) t.changes.push({ what: r.predicate, value: String(r.value), at: r.from });
  }
  for (const [id, of] of current(own)) {
    const t = things.get(id)!;
    const groups = new Map<string, Set<string>>();
    const join = (what: string, v: Said) => groups.set(what, (groups.get(what) ?? new Set()).add(v.value as string));
    for (const [what, its] of of) {
      for (const v of its) {
        put(t, what, v);
        if (v.target === null) continue;
        grow(t, what);
        join(what, v);
        for (const one of further(v)) {
          put(t, `${what}/${one.predicate}`, one);
          if (one.target !== null) join(`${what}/${one.predicate}`, one);
        }
      }
    }
    for (const [what, its] of groups) t.groups[what] = [...its];
  }

  // What leads to them: of a customer, what their orders are like.
  const led = sql
    .all<{ id: string; type: string; link: string; to: string }>(
      `SELECT DISTINCT f.subject AS id, p.domain AS type, p.name AS link, json_extract(f.value, '$') AS "to" FROM predicates p JOIN facts f ON f.predicate = p.name
       WHERE p.kind = 'ref' AND p.range = ? AND f.tx_to = ${END} AND f.valid_from <= ? AND f.valid_to > ? ORDER BY f.row DESC LIMIT ${BACK + 1}`, type, now, now,
    );
  const back = led.slice(0, BACK).filter((b) => may(b.type) && things.has(b.to));
  if (led.length > BACK) notes.push(`of what leads to them, only the ${BACK} written last were looked at`);
  const theirs = about(sql, back.map((b) => b.id), may, now).filter((r) => r.steps === 0);
  for (const [id, of] of ledTo(theirs)) far.set(id, of);
  const behind = current(theirs);
  for (const b of back) {
    const t = things.get(b.to)!;
    grow(t, `<${b.link}`);
    for (const [what, its] of behind.get(b.id) ?? []) {
      if (what === b.link) continue;
      for (const v of its) {
        const path = `<${b.link}/${what}`;
        put(t, path, v);
        if (v.target === null) continue;
        grow(t, path);
        for (const one of further(v)) put(t, `${path}/${one.predicate}`, one);
      }
    }
  }

  const all = [...things.values()];
  const known = new Map<string, Set<string>>();
  for (const t of all) for (const [what, values] of Object.entries(t.values)) for (const v of values) known.set(what, (known.get(what) ?? new Set()).add(v));
  // What is over is so of none now, and yet it may have come after something.
  const was = within !== undefined && all.some((t) => t.changes.some((c) => c.what === wanted));
  if (wanted !== undefined && !known.has(wanted) && !was) throw new Rejected("request", `nothing to count is known of "${wanted}"; there is ${[...known.keys()].sort().join(", ") || "nothing"}`);
  const wide = [...known].filter(([, values]) => values.size > DISTINCT).map(([what]) => what).sort();
  if (wide.length > 0) notes.push(`left out, as they have more than ${DISTINCT} different values: ${wide.join(", ")}`);

  const narrow = [...known].filter(([, { size }]) => size <= DISTINCT);
  let kinds = sum(narrow.map(([, { size }]) => size));
  const tooMany: string[] = [];
  for (const [what, { size }] of narrow.filter(([what]) => what !== wanted).sort((a, b) => b[1].size - a[1].size)) {
    if (kinds <= KINDS) break;
    kinds -= size;
    tooMany.push(what);
  }
  if (tooMany.length > 0) {
    notes.push(`left out, as there is too much to look at: ${tooMany.sort().join(", ")}`);
    for (const t of all) {
      for (const what of tooMany) delete t.values[what];
      t.changes = t.changes.filter((c) => !tooMany.includes(c.what));
    }
  }
  const became = new Map<string, Map<string, number>>();
  for (const { what, value } of all.flatMap((t) => t.changes)) {
    const times = became.get(what) ?? new Map<string, number>();
    became.set(what, times.set(value, (times.get(value) ?? 0) + 1));
  }
  const kindsOf = (times?: Map<string, number>) => (times === undefined || times.size > DISTINCT ? 0 : [...times.values()].filter((n) => n >= AT_LEAST).length);
  const firsts = sum([...became.values()].map(kindsOf));
  const follows = firsts * (wanted === undefined ? firsts : kindsOf(became.get(wanted))) <= FOLLOWS;
  if (within !== undefined && !follows) notes.push(`what follows what was not looked at, as there is too much of it${wanted === undefined ? ': name one in "about"' : ""}`);

  const { patterns: told, pairs } = patterns(all, { about: wanted, within: follows ? within : undefined, made: madeSo(sql), now });
  const named = (s: Side): Named => ({ ...s, ...(links.has(s.what) && nameOf(sql, s.value, now)) });
  const shown = told.slice(0, limit).map((p) => ({ ...p, where: named(p.where), goes: named(p.goes), through: p.through.map(named) }));
  const omitted = told.length - shown.length;
  return {
    patterns: shown, omitted, things: all.length, pairs, notes,
    text: [
      shown.length === 0
        ? `No pattern among ${all.length} of type ${quoted(type)}: ${pairs} pairs were looked at, and none is surely more than chance.`
        : `What goes together among ${all.length} of type ${quoted(type)}. Counted: it does not say why, and nothing sure of any one of them.`,
      ...shown.map((p) => tell(p, within)),
      ...(omitted === 0 ? [] : [`  and ${omitted} more, not told here`]),
      ...notes.map((n) => `  (${n})`),
    ].join("\n"),
  };
}

const is = (s: Named) => `${quoted(s.what)} ${s.value === "true" ? "yes" : s.value === "false" ? "no" : said(s.value, s.name)}`;

function tell(p: Patterns["patterns"][number], within?: number): string {
  const also = p.through.length === 0 ? "" : `. Both go with ${p.through.slice(0, 3).map(is).join("; ")}, and that may be all there is to it`;
  return p.shape === "with"
    ? `  of ${p.among} with ${is(p.where)}, ${p.holds} have ${is(p.goes)}; of the ${p.others} others ${p.othersHold}${also}`
    : `  of ${p.among} that came to ${is(p.where)}, ${p.holds} came to ${is(p.goes)} within ${within} days; of as many others of the same age ${p.othersHold}`;
}

/** Whether the ontology or the policies make two predicates go together, or one follows from the other: then it is no discovery. */
function madeSo(sql: Sql): (a: string, b: string) => boolean {
  const pairs = new Set<string>();
  const add = (a: string, b: string) => pairs.add(`${a}\n${b}`).add(`${b}\n${a}`);
  const fixed = (v: unknown) => typeof v !== "string" || !v.startsWith("$");
  const defs = events(sql);
  for (const e of Object.values(defs)) {
    const always = e.facts.filter((f) => fixed(f.value)).map((f) => f.predicate);
    for (const a of always) for (const b of [...always, ...(e.when ?? []).map((c) => c.predicate)]) if (a !== b) add(a, b);
  }
  // One action may be judged by several policies, and one that denies decides as much as one that allows.
  const all = policies(sql);
  for (const action of new Set(all.map((p) => p.action))) {
    const its = all.filter((p) => p.action === action || p.action === "*");
    const writes = its.flatMap((p) => (p.effects ?? []).flatMap(({ predicate: of }) => (of === undefined ? [] : Object.hasOwn(defs, of) ? defs[of].facts.map((f) => f.predicate) : [of])));
    for (const a of writes) for (const b of [...writes, ...its.flatMap((p) => (p.when ?? []).map((c) => c.predicate))]) if (a !== b) add(a, b);
  }
  const many = new Set(sql.all<{ name: string }>("SELECT name FROM predicates WHERE cardinality = 'many'").map((p) => p.name));
  return (a, b) => {
    const [x, y] = [a, b].map((what) => what.split("/"));
    const [lastX, lastY] = [x.at(-1)!, y.at(-1)!];
    // Two things that are so of one and the same item, and so of each order with it.
    const over = x.length > 1 && x.slice(0, -1).join("/") === y.slice(0, -1).join("/") && !(x.length === 2 && a.startsWith("<"));
    return (a === b ? over && many.has(lastX) : over || a.startsWith(`${b}/`) || b.startsWith(`${a}/`)) || pairs.has(`${lastX}\n${lastY}`);
  };
}
