import type { Condition } from "./gate";
import { canonical, END, Rejected, type Sql, type Tx } from "./sql";

export type Kind = "string" | "number" | "boolean" | "ref" | "json";
export type Cardinality = "one" | "many";

export interface PredicateDef {
  /** The type of entity the predicate is said of. */
  domain: string;
  kind: Kind;
  /** For a `ref`: the type of entity it must point to. */
  range?: string;
  cardinality?: Cardinality;
  /** Of a string: its text is found by keyword and vector search. */
  search?: boolean;
}

/** What a type of entity is. It may be defined again, as events and paths may. */
export interface TypeDef {
  /** For the model that reads messages: what is one, and what only sounds like one. */
  description?: string;
  /** What the ids of these entities begin with, to find "order-1001" from "#1001" in a message. */
  prefix?: string;
  /** The predicate, a string, that says what they are called. Without one, the id is the name. */
  name?: string;
  /** The predicates that habits are counted from, or false for nothing of this type: see habits.ts. Default: all. */
  habits?: string[] | false;
  /** The predicate, a string of cardinality many, that names the habits they do not want to be told. */
  refuses?: string;
}

/** A step from an entity to those a ref points to; with `back`, to those whose ref points to it. */
export interface Step {
  predicate: string;
  back?: boolean;
  /** What must be so of an entity reached. */
  where?: Omit<Condition, "subject">[];
  /** Only the entity whose link began last. */
  latest?: boolean;
}

/** A way from one entity to another that messages take: "the person who handles my last order". */
export interface PathDef {
  /** For the model that reads messages. */
  description: string;
  /** The type of entity it begins at. */
  from: string;
  /** One to three. */
  steps: Step[];
}

export interface OntologyDef {
  types?: string[];
  /** Types with what is to be known of them. */
  entities?: Record<string, TypeDef>;
  paths?: Record<string, PathDef>;
  predicates?: Record<string, PredicateDef>;
  /** For a predicate, the transitions its value may make; `null` is "no value yet". */
  lifecycles?: Record<string, [from: string | null, to: string][]>;
  /** The events that make facts: see events.ts. An event may be defined again; the new definition holds from then on. */
  events?: Record<string, EventDef>;
}

export interface FieldDef {
  kind: "string" | "number" | "boolean" | "ref";
  /** Of a ref: the type of entity. */
  type?: string;
  /** Of a ref: the entity is made with the event, if there is none yet. */
  creates?: boolean;
  optional?: boolean;
  /** Of a string: the values it may have. */
  oneOf?: string[];
  /** Of a number. */
  min?: number;
  max?: number;
  /** For the model that reads messages. */
  description?: string;
}

/** Who decides a claim of an event: a check in the code of the release, by its name; a person; or nobody, as nothing rests on it. */
export type Confirm = { check: string } | "review" | "none";

export interface EventDef {
  /** What it is, for the model that reads messages: what counts as one, and what does not. */
  description: string;
  fields: Record<string, FieldDef>;
  /** The field, a ref, that says what the event is about. */
  about: string;
  /** The facts it makes. `subject` and `value` may be "$<field>"; a fact whose field is not given is not made. */
  facts: { subject: string; predicate: string; value: unknown }[];
  /** What must be so when it happens. `subject` and `value` may be "$<field>". */
  when?: Condition[];
  /** Default: "review". */
  confirm?: Confirm;
}

export interface Predicate {
  name: string;
  domain: string;
  kind: Kind;
  range: string | null;
  cardinality: Cardinality;
  /** 1 if the text of its facts is searched. */
  search: number;
}

const SELECT_PREDICATE = "SELECT name, domain, kind, range, cardinality, search FROM predicates WHERE name = ?";

function hasType(sql: Sql, type: string): boolean {
  return sql.all("SELECT 1 FROM types WHERE name = ?", type).length > 0;
}

export function predicate(sql: Sql, predicateName: string): Predicate {
  const rows = sql.all<Predicate>(SELECT_PREDICATE, predicateName);
  if (rows.length === 0) throw new Rejected("ontology", `unknown predicate "${predicateName}"`);
  return rows[0];
}

export function isPredicate(sql: Sql, name: string): boolean {
  return sql.all(SELECT_PREDICATE, name).length > 0;
}

function definitions<T>(sql: Sql, kind: "type" | "path"): Record<string, T> {
  const rows = sql.all<{ name: string; def: string }>(`SELECT name, def FROM definitions WHERE kind = ? AND tx_to = ${END} ORDER BY name`, kind);
  return Object.fromEntries(rows.map((r) => [r.name, JSON.parse(r.def) as T]));
}

function redefine(sql: Sql, tx: Tx, kind: "type" | "path", name: string, def: unknown): void {
  sql.run(`UPDATE definitions SET tx_to = ? WHERE kind = ? AND name = ? AND tx_to = ${END}`, tx.id, kind, name);
  sql.run("INSERT INTO definitions (kind, name, def, tx_from, tx_to) VALUES (?, ?, ?, ?, ?)", kind, name, JSON.stringify(def), tx.id, END);
}

/** The types that something is said of, by name. */
export const typeDefs = (sql: Sql) => definitions<TypeDef>(sql, "type");

export function typeDef(sql: Sql, type: string): TypeDef | undefined {
  const row = sql.all<{ def: string }>(`SELECT def FROM definitions WHERE kind = 'type' AND name = ? AND tx_to = ${END}`, type)[0];
  return row === undefined ? undefined : (JSON.parse(row.def) as TypeDef);
}

/** The paths, each with the type it leads to. */
export const paths = (sql: Sql) => definitions<PathDef & { to: string }>(sql, "path");

export function path(sql: Sql, name: string): PathDef & { to: string } {
  const all = paths(sql);
  if (!Object.hasOwn(all, name)) throw new Rejected("request", `unknown path "${name}"`);
  return all[name];
}

function definePath(sql: Sql, tx: Tx, name: string, p: PathDef): void {
  const wrong = (message: string) => new Rejected("ontology", `path "${name}": ${message}`);
  if (!hasType(sql, p.from)) throw wrong(`unknown type "${p.from}"`);
  let to = p.from;
  for (const step of p.steps) {
    const { kind, domain, range } = predicate(sql, step.predicate);
    if (kind !== "ref" || range === null) throw wrong(`"${step.predicate}" is not a ref with a range`);
    const [begin, end] = step.back === true ? [range, domain] : [domain, range];
    if (begin !== to) throw wrong(`"${step.predicate}" does not lead on from a ${to}`);
    for (const c of step.where ?? []) {
      if (predicate(sql, c.predicate).domain !== end) throw wrong(`"${c.predicate}" is not said of a ${end}`);
    }
    to = end;
  }
  redefine(sql, tx, "path", name, { ...p, to });
}

/** The events defined now, by name. */
export function events(sql: Sql): Record<string, EventDef> {
  const rows = sql.all<{ name: string; def: string }>(`SELECT name, def FROM events WHERE tx_to = ${END} ORDER BY name`);
  return Object.fromEntries(rows.map((r) => [r.name, JSON.parse(r.def) as EventDef]));
}

export function event(sql: Sql, name: string): EventDef | null {
  const row = sql.all<{ def: string }>(`SELECT def FROM events WHERE name = ? AND tx_to = ${END}`, name)[0];
  return row === undefined ? null : (JSON.parse(row.def) as EventDef);
}

/** What is wrong with the value of a field, if something is. That a ref exists is not asked: an event may make it. */
export function checkField(sql: Sql, f: FieldDef, value: unknown): string | null {
  if (typeof value !== (f.kind === "ref" ? "string" : f.kind) || value === "") return `takes a ${f.kind}, not ${JSON.stringify(value)}`;
  if (f.oneOf !== undefined && !f.oneOf.includes(value as string)) return `is one of ${f.oneOf.join(", ")}`;
  if (f.min !== undefined && (value as number) < f.min) return `is ${f.min} at least`;
  if (f.max !== undefined && (value as number) > f.max) return `is ${f.max} at most`;
  if (f.kind !== "ref") return null;
  const type = lifetime(sql, value as string)?.type ?? f.type;
  return type === f.type ? null : `is a ${f.type}; "${value}" is a ${type}`;
}

function defineEvent(sql: Sql, tx: Tx, name: string, e: EventDef): void {
  const wrong = (message: string) => new Rejected("ontology", `event "${name}": ${message}`);
  if (isPredicate(sql, name)) throw wrong("a predicate has this name");
  const field = (operand: unknown): FieldDef | null => {
    if (typeof operand !== "string" || !operand.startsWith("$")) return null;
    if (!Object.hasOwn(e.fields, operand.slice(1))) throw wrong(`it has no field "${operand.slice(1)}"`);
    return e.fields[operand.slice(1)];
  };
  for (const [fieldName, f] of Object.entries(e.fields)) {
    if (f.kind === "ref" && !hasType(sql, f.type!)) throw wrong(`"${fieldName}": unknown type "${f.type}"`);
  }
  const about = field(`$${e.about}`)!;
  if (about.kind !== "ref" || about.optional === true) throw wrong(`"${e.about}", which it is about, is a ref and not optional`);
  for (const t of e.facts) {
    const p = predicate(sql, t.predicate);
    const subject = field(t.subject);
    if (subject !== null && subject.type !== p.domain) throw wrong(`"${p.name}" is said of a ${p.domain}, not of "${t.subject}"`);
    const value = field(t.value);
    if (value !== null && p.kind !== "json" && (value.kind !== p.kind || (p.range !== null && value.type !== p.range))) {
      throw wrong(`"${p.name}" does not take "${t.value}"`);
    }
  }
  for (const c of e.when ?? []) {
    predicate(sql, c.predicate);
    field(c.subject);
    field(c.value);
  }
  sql.run(`UPDATE events SET tx_to = ? WHERE name = ? AND tx_to = ${END}`, tx.id, name);
  sql.run("INSERT INTO events (name, def, tx_from, tx_to) VALUES (?, ?, ?, ?)", name, JSON.stringify(e), tx.id, END);
}

/** When an entity exists, as believed now. */
export interface Lifetime {
  row: number;
  id: string;
  type: string;
  valid_from: number;
  valid_to: number;
}

/** The id something goes by now, or went by as of a transaction: that of the entity it was merged into, or its own. See merge.ts. */
export function nowKnownAs(sql: Sql, id: string, asOf?: number, from = asOf): string {
  if (asOf === undefined) return sql.all<{ into_id: string }>("SELECT into_id FROM merged WHERE id = ?", id)[0]?.into_id ?? id;
  const step = sql.all<{ into_id: string }>("SELECT into_id FROM merge_steps WHERE id = ? AND tx <= ? AND until > ?", id, asOf, from!)[0];
  // An id that a shared entity has taken since still leads on whoever comes to it by a merge.
  return step === undefined ? id : nowKnownAs(sql, step.into_id, asOf, 0);
}

/** The id something goes by now, and those it went by. */
export function idsOf(sql: Sql, id: string): string[] {
  const now = nowKnownAs(sql, id);
  return [now, ...sql.all<{ id: string }>("SELECT id FROM merged WHERE into_id = ?", now).map((r) => r.id)];
}

export function lifetime(sql: Sql, id: string): Lifetime | null {
  return (
    sql.all<Lifetime>(
      "SELECT row, id, type, valid_from, valid_to FROM entities WHERE id = ? AND tx_to = ?",
      id,
      END,
    )[0] ?? null
  );
}

/** Replaces the believed lifetime of an entity by [from, to). */
export function setLifetime(sql: Sql, tx: Tx, e: Lifetime, from: number, to: number): void {
  sql.run("UPDATE entities SET tx_to = ? WHERE row = ?", tx.id, e.row);
  sql.run(
    "INSERT INTO entities (id, type, valid_from, valid_to, tx_from, tx_to) VALUES (?, ?, ?, ?, ?, ?)",
    e.id,
    e.type,
    from,
    to,
    tx.id,
    END,
  );
}

export function hasLifecycle(sql: Sql, predicateName: string): boolean {
  return sql.all("SELECT 1 FROM transitions WHERE predicate = ? LIMIT 1", predicateName).length > 0;
}

/** The transitions of a lifecycle, each as `from` and `to` in JSON, a newline between. */
export function transitions(sql: Sql, predicateName: string): Set<string> {
  return new Set(
    sql
      .all<{ from_state: string; to_state: string }>(
        "SELECT from_state, to_state FROM transitions WHERE predicate = ?",
        predicateName,
      )
      .map((t) => `${t.from_state}\n${t.to_state}`),
  );
}

/** Adds to the ontology. What is there already may be repeated, not changed. */
export function define(sql: Sql, tx: Tx, def: OntologyDef): void {
  for (const type of [...(def.types ?? []), ...Object.keys(def.entities ?? {})]) {
    sql.run("INSERT OR IGNORE INTO types (name, tx) VALUES (?, ?)", type, tx.id);
  }

  for (const [predicateName, p] of Object.entries(def.predicates ?? {})) {
    const cardinality = p.cardinality ?? "one";
    if (!hasType(sql, p.domain)) throw new Rejected("ontology", `"${predicateName}": unknown type "${p.domain}"`);
    const range = p.range ?? null;
    if (range !== null && p.kind !== "ref") {
      throw new Rejected("request", `"${predicateName}": only a ref has a range`);
    }
    if (range !== null && !hasType(sql, range)) {
      throw new Rejected("ontology", `"${predicateName}": unknown type "${range}"`);
    }

    const search = p.search === true ? 1 : 0;
    if (search === 1 && p.kind !== "string") {
      throw new Rejected("request", `"${predicateName}": only a string is searched`);
    }

    if (event(sql, predicateName) !== null) throw new Rejected("ontology", `"${predicateName}" is an event already`);
    const before = sql.all<Predicate>(SELECT_PREDICATE, predicateName)[0];
    if (before === undefined) {
      sql.run(
        "INSERT INTO predicates (name, domain, kind, range, cardinality, search, tx) VALUES (?, ?, ?, ?, ?, ?, ?)",
        predicateName,
        p.domain,
        p.kind,
        range,
        cardinality,
        search,
        tx.id,
      );
    } else if (
      before.domain !== p.domain ||
      before.kind !== p.kind ||
      before.range !== range ||
      before.cardinality !== cardinality ||
      before.search !== search
    ) {
      throw new Rejected("ontology", `predicate "${predicateName}" is defined otherwise already`);
    }
  }

  for (const [predicateName, transitions] of Object.entries(def.lifecycles ?? {})) {
    const p = predicate(sql, predicateName);
    if (p.kind !== "string" || p.cardinality !== "one") {
      throw new Rejected("ontology", `"${predicateName}": a lifecycle needs a string predicate of cardinality one`);
    }
    for (const [from, to] of transitions) {
      sql.run(
        "INSERT OR IGNORE INTO transitions (predicate, from_state, to_state) VALUES (?, ?, ?)",
        predicateName,
        JSON.stringify(from),
        JSON.stringify(to),
      );
    }
  }

  for (const [type, t] of Object.entries(def.entities ?? {})) {
    if (t.name !== undefined) {
      const p = predicate(sql, t.name);
      if (p.domain !== type || p.kind !== "string" || p.cardinality !== "one") {
        throw new Rejected("ontology", `"${t.name}" cannot name a ${type}: that takes a string of it, of cardinality one`);
      }
    }
    if (t.refuses !== undefined) {
      const p = predicate(sql, t.refuses);
      if (p.domain !== type || p.kind !== "string" || p.cardinality !== "many") {
        throw new Rejected("ontology", `"${t.refuses}" cannot refuse the habits of a ${type}: that takes a string of it, of cardinality many`);
      }
    }
    for (const name of t.habits || []) {
      if (predicate(sql, name).domain !== type) throw new Rejected("ontology", `"${name}" is not said of a ${type}`);
    }
    redefine(sql, tx, "type", type, t);
  }
  for (const [name, p] of Object.entries(def.paths ?? {})) definePath(sql, tx, name, p);
  for (const [name, e] of Object.entries(def.events ?? {})) defineEvent(sql, tx, name, e);
}

/**
 * Makes an entity that exists from `validFrom` on; if no time is given, it
 * has always existed. Said again of one that exists, it writes nothing, or
 * moves its beginning earlier.
 */
export function createEntity(sql: Sql, tx: Tx, id: string, type: string, from = 0): void {
  if (!hasType(sql, type)) throw new Rejected("ontology", `unknown type "${type}"`);

  const before = lifetime(sql, id);
  if (before === null) {
    sql.run(
      "INSERT INTO entities (id, type, valid_from, valid_to, tx_from, tx_to) VALUES (?, ?, ?, ?, ?, ?)",
      id,
      type,
      from,
      END,
      tx.id,
      END,
    );
  } else if (before.type !== type) {
    throw new Rejected("ontology", `entity "${id}" is a ${before.type}, not a ${type}`);
  } else if (from >= before.valid_to) {
    throw new Rejected("ontology", `entity "${id}" was retired at ${before.valid_to}`);
  } else if (from < before.valid_from) {
    setLifetime(sql, tx, before, from, before.valid_to);
  }
}

/** The checks of a value against its predicate. Returns the value as stored. */
export function checkValue(sql: Sql, p: Predicate, value: unknown): string {
  const wrong = (expected: string) =>
    new Rejected("ontology", `"${p.name}" takes ${expected}, not ${JSON.stringify(value) ?? "nothing"}`);

  switch (p.kind) {
    case "string":
      if (typeof value !== "string") throw wrong("a string");
      break;
    case "number":
      if (typeof value !== "number" || !Number.isFinite(value)) throw wrong("a number");
      break;
    case "boolean":
      if (typeof value !== "boolean") throw wrong("a boolean");
      break;
    case "ref": {
      if (typeof value !== "string") throw wrong("the id of an entity");
      const target = lifetime(sql, value);
      if (target === null) throw new Rejected("ontology", `"${p.name}" points to "${value}", which does not exist`);
      if (p.range !== null && target.type !== p.range) {
        throw new Rejected("ontology", `"${p.name}" must point to a ${p.range}; "${value}" is a ${target.type}`);
      }
      break;
    }
  }
  return canonical(value);
}
