import { predicate, type Kind } from "./ontology";
import { canonical, Rejected, type Sql, type SqlValue } from "./sql";

// Numbers over the rows of several systems, asked for by name: "revenue by
// city". The ontology says what the rows mean: which column is which
// predicate, and which records of two systems are one thing. The rows are no
// facts, and are kept in a store of their own. See research.md §23.
//
// A row of which something asked cannot be told is not counted as if it were
// told, nor passed over: the answer says how many there are, and why.

export interface ColumnDef {
  /** The column as the system calls it. */
  from: string;
  /** Of a number: the text is a time, as ISO 8601. It is kept in ms. */
  time?: true;
  /** Of a number: what it is multiplied by, as 100 for cents. */
  times?: number;
  /** What its codes mean. A row with another is refused. */
  as?: Record<string, string | number | boolean>;
}

/** A table is called `<system>.<table>`. A system has one table of a type. */
export interface TableDef {
  /** The type of entity a row is of. */
  of: string;
  /** The column with the id the system gives it. */
  id: string;
  /** By predicate. A predicate is read from one table only. Of a ref the column has the id in the same system. */
  columns: Record<string, string | ColumnDef>;
}

export interface Where {
  /** A dimension; in the definition of a measure, a path of predicates, as `customer/city`. */
  what: string;
  op: "eq" | "ne" | "in" | "gt" | "gte" | "lt" | "lte";
  value: unknown;
}

export interface CountDef {
  /** For the model that asks: what it is, and what it leaves out. */
  description: string;
  unit?: string;
  /** The table whose rows are counted. */
  of: string;
  /** The path to a number to add up, or to take the mean of. Without either, the rows are counted. */
  sum?: string;
  mean?: string;
  where?: Where[];
  /** The path to its time. Without one, it cannot be asked by time. */
  at?: string;
  /** What it may be told apart by: a name, and the path. */
  by?: Record<string, string>;
}
/** One measure for each of another. */
export interface RatioDef {
  description: string;
  unit?: string;
  ratio: [string, string];
}
export type MeasureDef = CountDef | RatioDef;

export interface Model {
  tables: Record<string, TableDef>;
  measures: Record<string, MeasureDef>;
}

/** A model that was held against the ontology, with what it says of the predicates. */
export interface Meaning extends Model {
  predicates: Record<string, { table: string; kind: Kind; range: string | null }>;
}

export interface Question {
  measure: string;
  /** Up to three dimensions. */
  by?: string[];
  per?: "day" | "month" | "year";
  where?: Where[];
  /** From this time, and before that: ms, or ISO 8601. Days begin and end in UTC. */
  from?: number | string;
  to?: number | string;
  /** The smallest first. */
  least?: boolean;
  limit?: number;
}

/** Why a row is not counted: its record is not linked to the other system, or only proposed to be; nothing is written there; or the records there do not agree. */
export type Why = "unlinked" | "proposed" | "missing" | "differs";

export interface Answer {
  measure: string;
  unit: string | null;
  groups: { by: Record<string, string | number | boolean>; value: number | null; rows: number }[];
  /** Of all groups, also those left out by `limit`. */
  total: { value: number | null; rows: number };
  omitted: number;
  /** The rows that may belong here and are in no group and in no total. `value`: what they come to, if it can be added up. */
  leftOut: { measure: string; rows: number; value: number | null; why: Partial<Record<Why, number>> }[];
  /** Of the tables it read, when the one was last written to that has waited longest: ms. */
  asOf: number;
  /** All this for a model. */
  text: string;
}

const MOST_GROUPS = 10_000;
const LIMIT = 100;
/** Conditions: SQLite in a Durable Object takes 100 levels in a query, and 100 values. */
const MOST_WHERE = 10;
/** The years 1 to 9999. */
const TIMES = [-62_135_596_800_000, 253_402_300_799_999];
const PER = { day: "%Y-%m-%d", month: "%Y-%m", year: "%Y" };
const COMPARE = { gt: ">", gte: ">=", lt: "<", lte: "<=" };
const WHY: Record<Why, string> = {
  unlinked: "of a record not linked to the other system",
  proposed: "of a link that is only proposed",
  missing: "with nothing written",
  differs: "of records that do not agree",
};

const bad = (message: string) => new Rejected("request", message);
const quoted = (name: string) => `"${name.replaceAll('"', '""')}"`;
/** The column of a predicate: never the one of the id. */
const columnOf = (name: string) => quoted(`p:${name}`);
/** The predicate a path ends with. */
const lastOf = (path: string) => path.slice(path.lastIndexOf("/") + 1);
const systemOf = (table: string) => table.slice(0, table.indexOf("."));
const own = <T>(of: Record<string, T> | undefined, name: string): T | undefined => (of !== undefined && Object.hasOwn(of, name) ? of[name] : undefined);
const isRatio = (m: MeasureDef): m is RatioDef => "ratio" in m;

/** Holds a model against the ontology. It throws at what does not fit. */
export function meaningOf(sql: Sql, model: Model): Meaning {
  const wrong = (message: string) => new Rejected("ontology", message);
  const predicates: Meaning["predicates"] = Object.create(null);
  const places = new Set<string>();
  for (const [table, def] of Object.entries(model.tables)) {
    if (!/^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$/.test(table)) throw wrong(`"${table}": a table is called <system>.<table>, in small letters`);
    if (sql.all("SELECT 1 FROM types WHERE name = ?", def.of).length === 0) throw wrong(`"${table}": unknown type "${def.of}"`);
    const place = JSON.stringify([systemOf(table), def.of]);
    if (places.has(place)) throw wrong(`"${systemOf(table)}" has more than one table of a ${def.of}`);
    places.add(place);
    const names = Object.keys(def.columns);
    // SQLite takes two names for one if they differ in case only.
    if (new Set(names.map((n) => n.toLowerCase())).size < names.length) throw wrong(`"${table}": two predicates differ in case only`);
    for (const name of names) {
      const p = predicate(sql, name);
      const { time, times } = columnDef(def, name);
      if (p.domain !== def.of) throw wrong(`"${name}" is said of a ${p.domain}, and "${table}" is of a ${def.of}`);
      if (p.kind === "json" || (p.kind === "ref" && p.range === null)) throw wrong(`"${name}" is ${p.kind === "json" ? "of several parts" : "a ref to no type"}, and cannot be counted by`);
      if (p.cardinality === "many") throw wrong(`"${name}" may have many values, and a column has one`);
      if ((time !== undefined || times !== undefined) && p.kind !== "number") throw wrong(`"${name}" is no number, and so no time and nothing to multiply`);
      if (times !== undefined && !(Number.isFinite(times) && times > 0)) throw wrong(`"${name}": times is a number above 0`);
      if (name in predicates) throw wrong(`"${name}" is read from "${predicates[name].table}" and "${table}": one of them is to be asked`);
      predicates[name] = { table, kind: p.kind, range: p.range };
    }
  }
  const meaning: Meaning = { tables: model.tables, measures: model.measures, predicates };
  for (const [name, m] of Object.entries(model.measures)) {
    const fails = (message: string) => wrong(`measure "${name}": ${message}`);
    if (typeof m.description !== "string" || m.description.trim() === "") throw fails("say what it is");
    if (isRatio(m)) {
      for (const part of m.ratio) {
        const of = own(model.measures, part);
        if (of === undefined || isRatio(of)) throw fails(`"${part}" is no measure that counts`);
      }
      const [a, b] = m.ratio.map((part) => (model.measures[part] as CountDef).by);
      for (const [d, path] of Object.entries(a ?? {})) {
        const one = predicates[lastOf(path)];
        const other = predicates[lastOf(own(b, d) ?? "")];
        if (one !== undefined && other !== undefined && (one.kind !== other.kind || one.range !== other.range)) throw fails(`"${d}" is not the same in "${m.ratio[0]}" and "${m.ratio[1]}"`);
      }
      continue;
    }
    const table = own(model.tables, m.of);
    if (table === undefined) throw fails(`unknown table "${m.of}"`);
    if (m.sum !== undefined && m.mean !== undefined) throw fails("it is a sum or a mean");
    const kindOf = (path: string): Kind => {
      let type: string | null = table.of;
      let kind: Kind = "ref";
      for (const step of path.split("/")) {
        if (type === null) throw fails(`"${path}" goes on after a ${kind}`);
        if (!(step in predicates)) throw fails(`"${step}" is in no table`);
        const { domain }: { domain: string } = predicate(sql, step);
        if (domain !== type) throw fails(`"${step}" of "${path}" is said of a ${domain}, not of a ${type}`);
        ({ kind, range: type } = predicates[step]);
      }
      return kind;
    };
    for (const path of [m.sum, m.mean, m.at]) if (path !== undefined && kindOf(path) !== "number") throw fails(`"${path}" is no number`);
    if ((m.where ?? []).length > MOST_WHERE) throw fails(`${MOST_WHERE} conditions at most`);
    for (const w of m.where ?? []) checkWhere(w, kindOf(w.what));
    for (const [dimension, path] of Object.entries(m.by ?? {})) {
      if (Object.hasOwn(PER, dimension)) throw fails(`"${dimension}" is asked for with "per"`);
      kindOf(path);
    }
  }
  return meaning;
}

function columnDef(t: TableDef, name: string): ColumnDef {
  const c = t.columns[name];
  return typeof c === "string" ? { from: c } : c;
}

function checkWhere({ what, op, value }: Where, kind: Kind): void {
  const fits = (v: unknown) => (kind === "number" ? Number.isFinite(v) : typeof v === (kind === "ref" ? "string" : kind));
  if (!["eq", "ne", "in"].includes(op) && !(Object.hasOwn(COMPARE, op) && kind === "number")) throw bad(`"${what}" is a ${kind}, and is not asked by "${op}"`);
  if (op === "in" ? !Array.isArray(value) || value.length === 0 || !value.every(fits) : !fits(value)) {
    throw bad(`"${what}" is compared with ${op === "in" ? "a list, each " : ""}a ${kind === "ref" ? "id" : kind}, not ${JSON.stringify(value)}`);
  }
}

/** A time in ms. What names no zone could be any, and is refused, but for a day. */
function timeOf(v: unknown): number | null {
  if (typeof v === "number") return v >= TIMES[0] && v <= TIMES[1] ? v : null;
  if (typeof v !== "string") return null;
  const m = /^(\d{4})-(\d\d)-(\d\d)(T\d\d:\d\d(:\d\d(\.\d+)?)?(Z|[+-]\d\d:\d\d))?$/.exec(v);
  // JavaScript takes the 30th of February for the 2nd of March.
  if (m === null || new Date(new Date(0).setUTCFullYear(+m[1], +m[2] - 1, +m[3])).toISOString().slice(0, 10) !== v.slice(0, 10)) return null;
  const at = Date.parse(v);
  return at >= TIMES[0] && at <= TIMES[1] ? at : null;
}

// The rows.

/** Makes the tables. One whose definition changed is made anew, and is to be written again. */
export function makeTables(sql: Sql, { tables, predicates }: Meaning): void {
  sql.run("CREATE TABLE IF NOT EXISTS row_tables (name TEXT PRIMARY KEY, def TEXT NOT NULL, written_at INTEGER)");
  sql.run("CREATE TABLE IF NOT EXISTS ids (system TEXT NOT NULL, type TEXT NOT NULL, id TEXT NOT NULL, entity TEXT NOT NULL, known INTEGER NOT NULL, PRIMARY KEY (system, type, id)) WITHOUT ROWID");
  sql.run("CREATE INDEX IF NOT EXISTS ids_entity ON ids (system, type, entity)");
  // Linked before there was a system of this name: "desk:u9" would be two customers, and one could see the other's rows.
  for (const system of new Set(Object.keys(tables).map(systemOf))) {
    const taken = sql.all<{ entity: string }>("SELECT entity FROM ids WHERE substr(entity, 1, ?) = ? LIMIT 1", system.length + 1, `${system}:`)[0];
    if (taken !== undefined) throw bad(`a link names the entity "${taken.entity}", which cannot be told from a record of "${system}": link it anew under another id`);
  }
  const had = new Map(sql.all<{ name: string; def: string }>("SELECT name, def FROM row_tables").map((r) => [r.name, r.def]));
  for (const [name, t] of Object.entries(tables)) {
    const def = canonical([t, Object.keys(t.columns).sort().map((c) => predicates[c].kind)]);
    if (had.get(name) !== def) {
      sql.run(`DROP TABLE IF EXISTS ${quoted(name)}`);
      sql.run(`CREATE TABLE ${quoted(name)} (${["id TEXT PRIMARY KEY", ...Object.keys(t.columns).map(columnOf)].join(", ")}) WITHOUT ROWID`);
      sql.run("INSERT OR REPLACE INTO row_tables (name, def, written_at) VALUES (?, ?, NULL)", name, def);
    }
    had.delete(name);
  }
  for (const name of had.keys()) {
    sql.run(`DROP TABLE IF EXISTS ${quoted(name)}`);
    sql.run("DELETE FROM row_tables WHERE name = ?", name);
  }
}

const isId = (v: unknown): v is string | number => (typeof v === "string" && v !== "") || Number.isSafeInteger(v);

function stored(v: unknown, kind: Kind, c: ColumnDef): SqlValue {
  if (v === null) return null;
  if (c.as !== undefined) {
    const meant = own(c.as, String(v));
    if (meant === undefined) throw new Error(`the code ${JSON.stringify(v)} is not among those of the model`);
    v = meant;
  }
  if (kind === "ref" && isId(v)) return String(v);
  if (kind === "string" && (typeof v === "string" || typeof v === "number")) return String(v);
  if (kind === "boolean" && typeof v === "boolean") return Number(v);
  if (kind === "number") {
    const n = c.time ? timeOf(v) : typeof v === "string" && /^-?\d+(\.\d+)?$/.test(v) ? Number(v) : v;
    const out = typeof n === "number" ? n * (c.times ?? 1) : NaN;
    if (Number.isFinite(out)) {
      if (c.times === undefined) return out;
      // 19.99 times 100 is 1998.9999999999998, and 15 digits are sure. Of larger ones the whole is kept.
      return Math.abs(out) >= 1e15 ? Math.round(out) : Number(out.toPrecision(15));
    }
  }
  throw new Error(`${JSON.stringify(v)} is no ${c.time ? "time with a zone" : kind === "ref" ? "id" : kind}`);
}

/** Writes rows as the system gives them, all or none. One with an id that is there takes its place. */
export function putRows(sql: Sql, { tables, predicates }: Meaning, table: string, rows: Record<string, unknown>[], now: number): void {
  const t = own(tables, table);
  if (t === undefined) throw bad(`unknown table "${table}"`);
  const names = Object.keys(t.columns);
  const ids = new Set<string>();
  const read = rows.map((row, i) => {
    const id = own(row, t.id);
    if (!isId(id)) throw bad(`"${table}", row ${i + 1}: "${t.id}" is no id`);
    // Lines of an order by the number of the order: all but the last would be lost.
    if (ids.has(String(id))) throw bad(`"${table}", row ${i + 1}: a row before it has the id ${JSON.stringify(id)}`);
    ids.add(String(id));
    return [String(id), ...names.map((name) => {
      const c = columnDef(t, name);
      const v = own(row, c.from);
      try {
        if (v === undefined) throw new Error("the column is not there; null says that nothing is known");
        return stored(v, predicates[name].kind, c);
      } catch (e) {
        throw bad(`"${table}" ${JSON.stringify(id)}, "${c.from}": ${(e as Error).message}`);
      }
    })];
  });
  const query = `INSERT OR REPLACE INTO ${quoted(table)} (${["id", ...names.map(columnOf)].join(", ")}) VALUES (${["?", ...names.map(() => "?")].join(", ")})`;
  for (const values of read) sql.run(query, ...values);
  sql.run("UPDATE row_tables SET written_at = ? WHERE name = ?", now, table);
}

export function dropRows(sql: Sql, { tables }: Meaning, table: string, ids: (string | number)[]): void {
  if (own(tables, table) === undefined) throw bad(`unknown table "${table}"`);
  sql.run(`DELETE FROM ${quoted(table)} WHERE id IN (SELECT value FROM json_each(?))`, JSON.stringify(ids.map(String)));
}

/** Which entity a record of a system is. */
export interface Link {
  system: string;
  type: string;
  id: string | number;
  /** The id in TeslaDB; null takes the link away. */
  entity: string | null;
  /** False: only proposed, and not counted by. */
  known: boolean;
}

export function putLinks(sql: Sql, { tables, predicates }: Meaning, links: Link[]): void {
  // Those of the store: `tables` may be of a model from before.
  const systems = new Set(sql.all<{ name: string }>("SELECT name FROM row_tables").map((r) => systemOf(r.name)));
  // A system may name customers in its orders and have no table of them.
  const spokenOf = new Set(Object.entries(tables).flatMap(([name, t]) => {
    const types = [t.of, ...Object.keys(t.columns).map((c) => predicates[c].range)];
    return types.map((type) => JSON.stringify([systemOf(name), type]));
  }));
  for (const l of links) {
    if (!systems.has(l.system)) throw bad(`unknown system "${l.system}"`);
    if (!spokenOf.has(JSON.stringify([l.system, l.type]))) throw bad(`"${l.system}" speaks of no ${l.type}`);
    // A record that is not linked goes by "shop:17".
    if (l.entity === "" || (l.entity !== null && systems.has(l.entity.split(":")[0]) && l.entity.includes(":"))) throw bad(`"${l.entity}" cannot be told from a record of a system`);
  }
  for (const { system, type, id, entity, known } of links) {
    if (entity === null) sql.run("DELETE FROM ids WHERE system = ? AND type = ? AND id = ?", system, type, String(id));
    else sql.run("INSERT OR REPLACE INTO ids (system, type, id, entity, known) VALUES (?, ?, ?, ?, ?)", system, type, String(id), entity, Number(known));
  }
}

// The question.

/** A value as SQL, and why it is not there if it is null. */
interface Term {
  kind: Kind;
  v: string;
  why: string;
  /** Of a ref: the alias of its row in `ids`, and what it goes by in its system. */
  link?: string;
  local?: string;
}

/** Writes the query of one measure. Each join finds one row at most, so that no row is counted twice. */
class Writer {
  joins: string[] = [];
  args: SqlValue[] = [];
  tables = new Set<string>();
  private made = new Map<string, string>();
  constructor(private meaning: Meaning, private table: string) {
    this.tables.add(table);
  }

  bind(v: SqlValue): string {
    this.args.push(v);
    return `?${this.args.length}`;
  }
  private join(key: unknown[], make: (alias: string) => string): string {
    const name = JSON.stringify(key);
    const had = this.made.get(name);
    if (had !== undefined) return had;
    const alias = `j${this.made.size}`;
    this.made.set(name, alias);
    this.joins.push(`LEFT JOIN ${make(alias)}`);
    return alias;
  }
  private linkOf(system: string, type: string, id: string): string {
    return this.join(["ids", system, type, id], (a) => `ids ${a} ON ${a}.system = ${this.bind(system)} AND ${a}.type = ${this.bind(type)} AND ${a}.id = ${id}`);
  }

  term(path: string): Term {
    const { predicates, tables } = this.meaning;
    let at = { system: systemOf(this.table), type: tables[this.table].of, id: "b.id", row: "b" as string | null };
    let why = "NULL";
    let v = "";
    let kind: Kind = "ref";
    for (const step of path.split("/")) {
      const p = predicates[step];
      const system = systemOf(p.table);
      this.tables.add(p.table);
      let here: string;
      if (system === at.system) {
        const row = at.row ?? this.join(["row", p.table, at.id], (a) => `${quoted(p.table)} ${a} ON ${a}.id = ${at.id}`);
        v = `${row}.${columnOf(step)}`;
        here = `CASE WHEN ${v} IS NULL THEN 'missing' END`;
      } else {
        // By way of the entity. It may have more than one record there: they count as one if they agree.
        const link = this.linkOf(at.system, at.type, at.id);
        const its = this.join(["entity", step, link], (a) =>
          `(SELECT l.entity, min(CASE WHEN l.known THEN t.${columnOf(step)} END) AS v, count(DISTINCT CASE WHEN l.known THEN t.${columnOf(step)} END) AS n, min(l.known OR t.${columnOf(step)} IS NULL) AS known FROM ids l JOIN ${quoted(p.table)} t ON t.id = l.id
            WHERE l.system = ${this.bind(system)} AND l.type = ${this.bind(at.type)} GROUP BY l.entity) ${a} ON ${a}.entity = ${link}.entity AND ${link}.known = 1`);
        v = `CASE WHEN ${its}.n = 1 THEN ${its}.v END`;
        here = `CASE WHEN ${link}.entity IS NULL THEN 'unlinked' WHEN ${link}.known = 0 THEN 'proposed' WHEN ${its}.n > 1 THEN 'differs' WHEN ${its}.n = 1 THEN NULL WHEN ${its}.known = 0 THEN 'proposed' ELSE 'missing' END`;
      }
      why = `coalesce(${why}, ${here})`;
      kind = p.kind;
      if (kind === "ref") at = { system, type: p.range!, id: v, row: null };
    }
    if (kind !== "ref") return { kind, v, why };
    const link = this.linkOf(at.system, at.type, at.id);
    // The name of a system has nothing to quote, and a value bound for what is not asked would be refused.
    const local = `'${at.system}:' || ${v}`;
    return { kind, v: `CASE WHEN ${link}.known = 1 THEN ${link}.entity ELSE ${local} END`, why, link, local };
  }

  /** Whether it is so; null if that cannot be told. */
  holds({ op, value }: Where, t: Term): { is: string; why: string } {
    const plain = (x: unknown) => (typeof x === "boolean" ? Number(x) : (x as string | number));
    if (Object.hasOwn(COMPARE, op)) return { is: `(${t.v} ${COMPARE[op as keyof typeof COMPARE]} ${this.bind(plain(value))})`, why: t.why };
    const list = `(SELECT value FROM json_each(${this.bind(JSON.stringify((op === "in" ? (value as unknown[]) : [value]).map(plain)))}))`;
    const not = op === "ne" ? "NOT " : "";
    if (t.link === undefined) return { is: `(${not}${t.v} IN ${list})`, why: t.why };
    // A record that is not linked may be the one asked for.
    return {
      is: `(${not}CASE WHEN ${t.link}.known = 1 THEN ${t.link}.entity IN ${list} WHEN ${t.local} IN ${list} THEN 1 END)`,
      why: `coalesce(${t.why}, CASE WHEN ${t.link}.known = 0 THEN 'proposed' ELSE 'unlinked' END)`,
    };
  }
}

interface Sum {
  sum: number;
  rows: number;
}
interface Counted {
  groups: Map<string, Sum & { by: (string | number)[] }>;
  leftOut: Answer["leftOut"][number];
  tables: Set<string>;
}

/** `apart`: the dimensions of which only a record that is linked is told, as another system calls it otherwise. */
function count(sql: Sql, meaning: Meaning, name: string, q: Question, scope: Record<string, string>, apart: string[]): Counted {
  const m = meaning.measures[name] as CountDef;
  const w = new Writer(meaning, m.of);
  const pathOf = (dimension: string): string => {
    const path = own(m.by, dimension);
    if (path === undefined) throw bad(`"${name}" is not told apart by "${dimension}"; there is ${Object.keys(m.by ?? {}).join(", ") || "nothing to tell it apart by"}`);
    return path;
  };
  const tests = (m.where ?? []).map((c) => w.holds(c, w.term(c.what)));
  for (const c of q.where ?? []) {
    const term = w.term(pathOf(c.what));
    checkWhere(c, term.kind);
    tests.push(w.holds(c, term));
  }
  const needed: { v: string; why: string }[] = [];
  if (q.from !== undefined || q.to !== undefined || q.per !== undefined) {
    if (m.at === undefined) throw bad(`"${name}" has no time`);
    const at = w.term(m.at);
    for (const [op, given] of [["gte", q.from], ["lt", q.to]] as const) {
      if (given === undefined) continue;
      const value = timeOf(given);
      if (value === null) throw bad(`${JSON.stringify(given)} is no time: give a day as 2026-01-31, or a time with its zone`);
      tests.push(w.holds({ what: m.at, op, value }, at));
    }
    if (q.per !== undefined) needed.push({ v: `strftime('${PER[q.per]}', ${at.v} / 1000, 'unixepoch')`, why: at.why });
  }
  for (const d of q.by ?? []) {
    const term = w.term(pathOf(d));
    const { link, why } = term;
    if (link === undefined || !apart.includes(d)) needed.push(term);
    else needed.push({ v: `CASE WHEN ${link}.known = 1 THEN ${link}.entity END`, why: `coalesce(${why}, CASE WHEN ${link}.known = 0 THEN 'proposed' ELSE 'unlinked' END)` });
  }
  // What is not surely within the scope is not spoken of.
  const within = Object.entries(scope).map(([dimension, value]) => {
    const term = w.term(pathOf(dimension));
    const c: Where = { what: dimension, op: "eq", value };
    checkWhere(c, term.kind);
    return `${w.holds(c, term).is} IS TRUE`;
  });
  const amount = m.sum ?? m.mean;
  const number = amount === undefined ? { v: "1", why: "NULL" } : w.term(amount);
  const known = [...needed, number];
  const groups = needed.map((_, i) => `g${i}`);
  const all = tests.length === 0 ? "1" : tests.map((t) => t.is).join(" AND ");
  const reasons = [...tests.map((t) => `CASE WHEN ${t.is} IS NULL THEN ${t.why} END`), ...known.map((n) => `CASE WHEN ${n.v} IS NULL THEN ${n.why} END`), "'missing'"];
  if (w.args.length > 100) throw bad("too much is asked at once: ask with fewer conditions or dimensions");
  const rows = sql.all<Record<string, string | number | null> & { told: number; why: Why | null; sum: number | null; numbers: number; rows: number }>(
    `SELECT told, why, ${groups.map((g) => `${g}, `).join("")}sum(m) AS sum, count(m) AS numbers, count(*) AS rows FROM (
       SELECT told, m, CASE WHEN told THEN NULL ELSE why END AS why${groups.map((g) => `, CASE WHEN told THEN ${g} END AS ${g}`).join("")} FROM (
         SELECT ${number.v} AS m, ${needed.map((n, i) => `${n.v} AS g${i}, `).join("")}(${[`(${all}) IS TRUE`, ...known.map((n) => `${n.v} IS NOT NULL`)].join(" AND ")}) AS told, coalesce(${reasons.join(", ")}) AS why
         FROM ${quoted(m.of)} b ${w.joins.join("\n")}
         WHERE ${[`(${all}) IS NOT FALSE`, ...within].join(" AND ")}))
     GROUP BY told, why${groups.map((g) => `, ${g}`).join("")} LIMIT ${MOST_GROUPS + 10}`,
    ...w.args,
  );
  if (rows.length > MOST_GROUPS) throw bad(`more than ${MOST_GROUPS} groups: ask for less, or by something else`);
  const out: Counted = { groups: new Map(), leftOut: { measure: name, rows: 0, value: m.mean === undefined ? 0 : null, why: {} }, tables: w.tables };
  for (const r of rows) {
    if (r.told) {
      const by = groups.map((g) => r[g]!);
      out.groups.set(JSON.stringify(by), { by, sum: r.sum!, rows: r.rows });
      continue;
    }
    out.leftOut.rows += r.rows;
    out.leftOut.why[r.why!] = r.rows;
    // Where the number itself is not known, nor is what they come to.
    out.leftOut.value = out.leftOut.value === null || r.numbers < r.rows ? null : out.leftOut.value + r.sum!;
  }
  return out;
}

/**
 * Answers a question. `scope`, by dimension, is what the one who asks may see,
 * and is not theirs to say: a measure that cannot be held to it is refused.
 */
export function measure(sql: Sql, meaning: Meaning, q: Question, scope: Record<string, string> = {}): Answer {
  const m = own(meaning.measures, q.measure);
  if (m === undefined) throw bad(`unknown measure "${q.measure}"; there is ${Object.keys(meaning.measures).join(", ") || "none"}`);
  const by = q.by ?? [];
  if (by.length > 3 || new Set(by).size < by.length) throw bad("by: three dimensions at most, each once");
  if (q.per !== undefined && !Object.hasOwn(PER, q.per)) throw bad("per is day, month or year");
  if ((q.where ?? []).length > MOST_WHERE) throw bad(`where: ${MOST_WHERE} conditions at most`);
  const limit = q.limit ?? LIMIT;
  if (!Number.isInteger(limit) || limit < 1 || limit > 1000) throw bad("limit is 1 to 1000");

  const counted = isRatio(m) ? m.ratio : [q.measure];
  const defs = counted.map((name) => meaning.measures[name] as CountDef);
  // Who is "shop:20" in one system may be "desk:u9" in the other: of neither is a ratio known.
  const apart = by.filter((d) => {
    const systems = defs.map((def) => systemOf(meaning.predicates[lastOf(own(def.by, d) ?? "")]?.table ?? ""));
    return new Set(systems).size > 1;
  });
  const parts = counted.map((name) => count(sql, meaning, name, q, scope, apart));
  /** Of a group, or of all: `sums` has one for each of `defs`. */
  const valueOf = (sums: (Sum | undefined)[]): number | null => {
    const [first, second] = defs.map((def, i) => {
      const { sum, rows } = sums[i] ?? { sum: 0, rows: 0 };
      if (def.mean === undefined) return sum;
      return rows === 0 ? null : sum / rows;
    });
    if (!isRatio(m)) return first;
    return first === null || second === null || second === 0 ? null : first / second;
  };

  const names: string[] = [...(q.per === undefined ? [] : [q.per]), ...by];
  const isYesNo = names.map((n) => {
    const path = own(defs[0].by, n);
    return path !== undefined && meaning.predicates[lastOf(path)].kind === "boolean";
  });
  const keys = names.length === 0 ? [] : [...new Set(parts.flatMap((p) => [...p.groups.keys()]))];
  const groups = keys.map((key) => {
    const sums = parts.map((p) => p.groups.get(key));
    const said = sums.find((g) => g !== undefined)!.by;
    // The rows of a ratio are those of the second.
    return { key, by: Object.fromEntries(names.map((n, i) => [n, isYesNo[i] ? said[i] === 1 : said[i]])), value: valueOf(sums), rows: sums.at(-1)?.rows ?? 0 };
  });
  const sign = q.least === true ? 1 : -1;
  const when = (g: (typeof groups)[number]) => (q.per === undefined ? "" : String(g.by[q.per]));
  // By time, then by value, with what is not known last.
  groups.sort((x, y) => {
    if (when(x) !== when(y)) return when(x) < when(y) ? -1 : 1;
    return Number(x.value === null) - Number(y.value === null) || sign * ((x.value ?? 0) - (y.value ?? 0)) || (x.key < y.key ? -1 : 1);
  });

  const used = [...new Set(parts.flatMap((p) => [...p.tables]))];
  const written = used.map((t) => sql.all<{ at: number | null }>("SELECT written_at AS at FROM row_tables WHERE name = ?", t)[0]?.at ?? null);
  const never = used[written.indexOf(null)];
  if (never !== undefined) throw bad(`the rows of "${never}" were never written`);

  const all = parts.map((p) => [...p.groups.values()].reduce<Sum>((t, g) => ({ sum: t.sum + g.sum, rows: t.rows + g.rows }), { sum: 0, rows: 0 }));
  const answer: Omit<Answer, "text"> = {
    measure: q.measure,
    unit: m.unit ?? null,
    groups: groups.slice(0, limit).map(({ key: _, ...g }) => g),
    total: { value: valueOf(all), rows: all.at(-1)!.rows },
    omitted: Math.max(0, groups.length - limit),
    leftOut: parts.map((p) => p.leftOut).filter((l) => l.rows > 0),
    asOf: Math.min(...(written as number[])),
  };
  return { ...answer, text: textOf(answer, !isRatio(m) && m.mean !== undefined) };
}

const shown = (v: number | null, unit: string | null) => (v === null ? "not known" : `${Number.isInteger(v) ? v : Number(v.toPrecision(15))}${unit === null ? "" : ` ${unit}`}`);

function textOf(a: Omit<Answer, "text">, mean: boolean): string {
  const lines = [`${a.measure}, as of ${new Date(a.asOf).toISOString().slice(0, 16).replace("T", " ")} UTC`];
  for (const g of a.groups) lines.push(`  ${Object.entries(g.by).map(([k, v]) => `${k} ${String(v).replace(/\s+/g, " ")}`).join(", ")}: ${shown(g.value, a.unit)} (${g.rows} rows)`);
  if (a.omitted > 0) lines.push(`  and ${a.omitted} more groups`);
  lines.push(`${mean ? "mean of all" : "total"}: ${shown(a.total.value, a.unit)} (${a.total.rows} rows)`);
  for (const l of a.leftOut) {
    const why = Object.entries(l.why).map(([k, n]) => `${n} ${WHY[k as Why]}`).join(", ");
    lines.push(`NOT COUNTED above: ${l.rows} rows of ${l.measure}${l.value === null ? "" : `, ${shown(l.value, null)} in all`}: ${why}`);
  }
  return lines.join("\n");
}

/** What may be asked, for a model: it needs to know no table, column or id. */
export function catalog({ measures, predicates }: Meaning): { measure: string; description: string; unit: string | null; by: Record<string, Kind>; time: boolean }[] {
  return Object.entries(measures).map(([measure, m]) => {
    const parts = (isRatio(m) ? m.ratio.map((r) => measures[r]) : [m]) as CountDef[];
    const by = Object.entries(parts[0].by ?? {}).filter(([d]) => parts.every((p) => own(p.by, d) !== undefined));
    return {
      measure, description: m.description, unit: m.unit ?? null,
      by: Object.fromEntries(by.map(([d, path]) => [d, predicates[lastOf(path)].kind])),
      time: parts.every((p) => p.at !== undefined),
    };
  });
}
