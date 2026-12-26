import { revokeMerged, waiting } from "./approvals";
import { wantedOf, type Condition, type Policy } from "./gate";
import type { ActInput, Operation } from "./memory";
import { event, hasLifecycle, isPredicate, lifetime, nowKnownAs, predicate, setLifetime, typeDef, type EventDef, type PathDef } from "./ontology";
import { fits, named, words } from "./resolve";
import { isShared } from "./spaces";
import { canonical, END, Rejected, type Sql, type Tx } from "./sql";

// One thing that is there twice. Code says which two may be one, and a person
// says that they are. What is known of the one is then known of the other,
// and its id goes on to work, as the software outside still sends it. Nothing
// is deleted: `asOfTx` shows the two as they were.

export interface MergeInput {
  /** Who says so. */
  actor: string;
  /** The id that is one too many. */
  from: string;
  /** The one that stays. */
  into: string;
  /** Predicates of one value where the two differ: those for which that of `from` is right. */
  take?: string[];
  /** And those for which that of `into` is. Each on which they differ is named in one of the two, but for the name, which is that of `into`. */
  keep?: string[];
  /** false: they are two, and are not to be named as one again. */
  same?: boolean;
  reason?: string;
}

/** Where the two differed on what has one value only. */
export interface Differed {
  predicate: string;
  kept: unknown;
  left: unknown;
}

export interface Duplicate {
  a: string;
  b: string;
  names: [string, string];
  /** What speaks for it: "the same email", "the same name", "a name like it". The more the surer. */
  why: string[];
}

interface FactRow {
  subject: string;
  predicate: string;
  value: string;
  valid_from: number;
  valid_to: number;
}

const pair = (a: string, b: string): [string, string] => (a < b ? [a, b] : [b, a]);

/** An operation with the ids of now, so that software that knows an old one writes to the right entity. */
export function renamed<O extends Operation>(sql: Sql, o: O): O {
  if (sql.all("SELECT 1 FROM merged LIMIT 1").length === 0) return o;
  const now = (id: string) => nowKnownAs(sql, id);
  if (o.op === "entity" || o.op === "retire") return { ...o, id: now(o.id) };
  if (o.op === "confirm" || o.op === "reject") return o;
  const { value } = o as { value?: unknown };
  return { ...o, subject: now(o.subject), ...(value !== undefined && { value: valueNow(sql, o.predicate, value) }) };
}

/** The ids of now wherever an old one stands, at any depth. */
function deep(sql: Sql, v: unknown): unknown {
  if (typeof v === "string") return nowKnownAs(sql, v);
  if (Array.isArray(v)) return v.map((x) => deep(sql, x));
  if (v !== null && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, deep(sql, x)]));
  return v;
}

/** What a job is to do, with the ids of now. */
const nowPayload = (sql: Sql, kind: string, payload: unknown): unknown =>
  kind === "transact" ? { ...(payload as object), ops: (payload as { ops: Operation[] }).ops.map((o) => renamed(sql, o)) } : deep(sql, payload);

/** An action with the ids of now. `whole`: also in its params and in what any job is given, to compare it with another; it is recorded, and its job left, as it was said. */
export function nowRequest(sql: Sql, a: ActInput, whole = false): ActInput {
  if (sql.all("SELECT 1 FROM merged LIMIT 1").length === 0) return a;
  const { job } = a;
  return {
    ...a,
    ...(a.target != null && { target: nowKnownAs(sql, a.target) }),
    ...(whole && a.params !== undefined && { params: deep(sql, a.params) as Record<string, unknown> }),
    ...(a.effects !== undefined && { effects: a.effects.map((o) => renamed(sql, o)) }),
    ...(job !== undefined && (whole || job.kind === "transact") && { job: { ...job, payload: nowPayload(sql, job.kind, job.payload) } }),
  };
}

/** A condition with the ids of now, but for what stands for a part of a request. */
function nowCondition<C extends Omit<Condition, "subject"> & { subject?: string }>(sql: Sql, c: C): C {
  return {
    ...c,
    ...(c.subject !== undefined && { subject: nowKnownAs(sql, c.subject) }),
    ...(c.value !== undefined && isPredicate(sql, c.predicate) && { value: wantedOf(sql, c, c.value) }),
  };
}

/** A policy with the ids of now. */
export function nowPolicy(sql: Sql, p: Policy): Policy {
  const all = (list: Condition[]) => list.map((c) => nowCondition(sql, c));
  const rules = <R extends { subject: string }>(list: R[]) => list.map((e) => ({ ...e, subject: nowKnownAs(sql, e.subject) }));
  return {
    ...p,
    ...(p.when !== undefined && { when: all(p.when) }),
    ...(p.by !== undefined && { by: all(p.by) }),
    ...(p.effects !== undefined && { effects: rules(p.effects) }),
    ...(p.reads !== undefined && { reads: rules(p.reads) }),
  };
}

export const nowEvent = (sql: Sql, e: EventDef): EventDef => ({
  ...e,
  facts: e.facts.map((f) => ({ ...f, subject: nowKnownAs(sql, f.subject), value: valueNow(sql, f.predicate, f.value) })),
  ...(e.when !== undefined && { when: e.when.map((c) => nowCondition(sql, c)) }),
});

export const nowPath = (sql: Sql, p: PathDef): PathDef => ({
  ...p,
  steps: p.steps.map((s) => ({ ...s, ...(s.where !== undefined && { where: s.where.map((c) => nowCondition(sql, c)) }) })),
});

function valueNow(sql: Sql, name: string, value: unknown): unknown {
  if (isPredicate(sql, name)) return typeof value === "string" && predicate(sql, name).kind === "ref" ? nowKnownAs(sql, value) : value;
  const fields = event(sql, name)?.fields;
  if (fields === undefined || value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.entries(value).map(([f, v]) => [f, typeof v === "string" && fields[f]?.kind === "ref" ? nowKnownAs(sql, v) : v]));
}

/** Whether an entity ever did something here, or decided it, or was given a token to. */
const acts = (sql: Sql, id: string): boolean =>
  [["actions", "actor"], ["runs", "actor"], ["sessions", "actor"], ["skills", "actor"], ["unclear", "actor"], ["tokens", "actor"], ["waiting", "decided_by"], ["approvals", "given_by"]].some(
    ([table, column]) => sql.all(`SELECT 1 FROM ${table} WHERE ${column} = ? LIMIT 1`, id).length > 0,
  );

/** Refuses what cannot be one. */
export function mergeable(sql: Sql, m: MergeInput): void {
  const no = (why: string) => new Rejected("request", why);
  if (m.from === m.into) throw no("an entity is merged with another, not with itself");
  const existing = (id: string) => {
    const e = lifetime(sql, id);
    if (e === null) throw no(`entity "${id}" does not exist`);
    return e;
  };
  const [from, into] = [existing(m.from), existing(m.into)];
  if (from.type !== into.type) throw no(`"${m.from}" is a ${from.type}, and "${m.into}" a ${into.type}`);
  if (m.same === false) return;
  const { take = [], keep = [] } = m;
  for (const name of [...take, ...keep]) {
    if (!isPredicate(sql, name) || predicate(sql, name).domain !== into.type) throw no(`"${name}" is no predicate of a ${into.type}`);
    if (predicate(sql, name).cardinality !== "one") throw no(`"${name}" has many values, and all are kept`);
    if (take.includes(name) && keep.includes(name)) throw no(`"${name}" is both to take and to keep`);
  }
  if (from.valid_to > into.valid_to) throw no(`"${m.into}" ends before "${m.from}" does: merge it into that one`);
  // Rights go by who acts, and by the facts about them: one who acts would have those of the other.
  for (const id of [m.from, m.into]) {
    // It may act in any space, and none would hear of the merge.
    if (isShared(sql, id)) throw no(`"${id}" is shared with all spaces, and is not made one with another`);
    if (id === m.actor || acts(sql, id)) throw no(`"${id}" acts here, and who acts is not made one with another`);
  }
  const waits = sql.all<{ id: string }>("SELECT id FROM claims WHERE state = 'pending' AND (subject = ? OR instr(value, ?) > 0) LIMIT 1", m.from, JSON.stringify(m.from))[0];
  if (waits !== undefined) throw no(`the claim "${waits.id}" about "${m.from}" waits: decide it first`);
}

const believed = (sql: Sql, where: string, ...args: string[]) =>
  sql.all<FactRow>(`SELECT subject, predicate, value, valid_from, valid_to FROM facts WHERE ${where} AND tx_to = ${END} ORDER BY valid_from`, ...args);

/** What of an interval no row of a list covers. */
function gaps(from: number, to: number, rows: FactRow[]): [number, number][] {
  const free: [number, number][] = [];
  let at = from;
  for (const r of rows) {
    if (r.valid_to <= at || r.valid_from >= to) continue;
    if (r.valid_from > at) free.push([at, r.valid_from]);
    at = Math.max(at, r.valid_to);
  }
  if (at < to) free.push([at, to]);
  return free;
}

/** Makes one of two. Returns what it could not keep of both. */
export function merge(sql: Sql, tx: Tx, m: MergeInput, write: (ops: Operation[]) => void): Differed[] {
  const [from, into] = [lifetime(sql, m.from)!, lifetime(sql, m.into)!];
  const waits = waiting(sql, tx.at).map((w) => ({ ...w, before: canonical(nowRequest(sql, w.request, true)) }));
  const itself = canonical(m.from);
  const own = believed(sql, "subject = ?", m.from);
  const pointing = believed(sql, "value = ? AND subject <> ? AND predicate IN (SELECT name FROM predicates WHERE kind = 'ref')", itself, m.from);
  const name = typeDef(sql, from.type)?.name;
  const called = [...own, ...believed(sql, "subject = ?", m.into)].filter((r) => r.predicate === name).map((r) => JSON.parse(r.value) as string);

  // The one that stays has been there as long as either was.
  if (from.valid_from < into.valid_from) setLifetime(sql, tx, into, from.valid_from, into.valid_to);
  const ops: Operation[] = [];
  const differed: Differed[] = [];
  const assert = (r: FactRow, subject: string, value: unknown, [begins, ends]: [number, number]) => {
    // In a space a ref may outlast what it points to, if that was shared and is retired.
    const to = predicate(sql, r.predicate).kind === "ref" ? lifetime(sql, value as string)! : { valid_from: begins, valid_to: ends };
    const [validFrom, validTo] = [Math.max(begins, to.valid_from), Math.min(ends, to.valid_to)];
    if (validFrom < validTo) ops.push({ op: "assert", subject, predicate: r.predicate, value, validFrom, validTo: validTo === END ? null : validTo });
  };

  for (const r of pointing) {
    ops.push({ op: "retract", subject: r.subject, predicate: r.predicate, value: m.from, validFrom: r.valid_from, validTo: r.valid_to === END ? null : r.valid_to });
    if (r.subject !== m.into) assert(r, r.subject, m.into, [r.valid_from, r.valid_to]);
  }
  const undecided: Differed[] = [];
  for (const predicateName of new Set(own.map((r) => r.predicate))) {
    const p = predicate(sql, predicateName);
    const isRef = p.kind === "ref";
    const read = (r: FactRow): unknown => (isRef && r.value === itself ? m.into : JSON.parse(r.value));
    // "Handled by" the other of the two says nothing of the one.
    const its = own.filter((r) => r.predicate === predicateName && !(isRef && read(r) === m.into));
    const there = believed(sql, "subject = ? AND predicate = ?", m.into, predicateName).filter((r) => !(isRef && r.value === itself));
    if (p.cardinality === "many") {
      for (const r of its) assert(r, m.into, read(r), [r.valid_from, r.valid_to]);
      continue;
    }
    // A state has a way it came by, and holds as long as its entity: it is taken whole, or not.
    const whole = hasLifecycle(sql, predicateName) && (there.length > 0 || its.at(-1)!.valid_to < into.valid_to);
    const other = its.findLast((r) =>
      whole ? gaps(r.valid_from, r.valid_to, there.filter((t) => t.value === r.value)).length > 0
      : there.some((t) => t.value !== r.value && t.valid_from < r.valid_to && t.valid_to > r.valid_from));
    const takes = m.take?.includes(predicateName) === true;
    if (other !== undefined) {
      const stays = there.findLast((t) => t.value !== other.value && t.valid_from < other.valid_to && t.valid_to > other.valid_from) ?? there.at(-1);
      const [a, b] = [read(other), stays === undefined ? null : read(stays)];
      const d = { predicate: predicateName, kept: takes ? a : b, left: takes ? b : a };
      differed.push(d);
      if (!takes && predicateName !== name && m.keep?.includes(predicateName) !== true) undecided.push(d);
    }
    if (whole) {
      if (!takes) continue;
      // What the one that stays had, and the other had not at that time, goes.
      const gone = there.findLast((t) => gaps(t.valid_from, t.valid_to, its.filter((r) => r.value === t.value)).length > 0);
      if (other === undefined && gone !== undefined) differed.push({ predicate: predicateName, kept: read(its.at(-1)!), left: read(gone) });
      ops.push({ op: "retract", subject: m.into, predicate: predicateName, validFrom: 0 });
    }
    for (const r of its) {
      for (const time of gaps(r.valid_from, r.valid_to, takes ? [] : there)) assert(r, m.into, read(r), time);
    }
  }
  // Rights may rest on any of them, so none is chosen unsaid.
  if (undecided.length > 0) {
    // Not the values: who merges may not be one who may read them.
    const each = undecided.map((d) => `"${d.predicate}"`);
    throw new Rejected("request", `"${m.from}" and "${m.into}" differ on ${each.join(", ")}: name each in take or in keep`);
  }
  write(ops);
  sql.run(`UPDATE facts SET tx_to = ? WHERE subject = ? AND tx_to = ${END}`, tx.id, m.from);
  sql.run("UPDATE entities SET tx_to = ? WHERE row = ?", tx.id, from.row);
  sql.run("UPDATE sessions SET other = ? WHERE other = ?", m.into, m.from);
  // Those merged into it before are now known as what it is.
  for (const table of ["merged", "given_up"]) sql.run(`UPDATE ${table} SET into_id = ? WHERE into_id = ?`, m.into, m.from);
  sql.run("INSERT INTO merge_steps (id, into_id, tx) VALUES (?, ?, ?)", m.from, m.into, tx.id);
  // They are two from the rest still, whatever the id.
  for (const { a, b } of sql.all<{ a: string; b: string }>("DELETE FROM apart WHERE a = ?1 OR b = ?1 RETURNING a, b", m.from)) {
    const rest = a === m.from ? b : a;
    if (rest !== m.into) sql.run("INSERT OR IGNORE INTO apart (a, b) VALUES (?, ?)", ...pair(rest, m.into));
  }
  sql.run("INSERT INTO merged (id, into_id, names, tx) VALUES (?, ?, ?, ?)", m.from, m.into, JSON.stringify([...new Set(called)]), tx.id);
  // A person says yes to what they see, and that is not to change under them.
  const open = waits.find((w) => canonical(nowRequest(sql, w.request, true)) !== w.before);
  if (open !== undefined) throw new Rejected("request", `the action "${open.id}", which names "${m.from}", waits: decide it first`);
  revokeMerged(sql, tx.at);
  return differed;
}

/** An old id is given up, as a shared entity takes it. What waits and names it is written with the id of now first. */
export function giveUp(sql: Sql, tx: Tx, id: string): void {
  const into = nowKnownAs(sql, id);
  if (into === id) return;
  for (const w of waiting(sql, tx.at)) sql.run("UPDATE waiting SET request = ? WHERE action_id = ?", JSON.stringify(nowRequest(sql, w.request, true)), w.id);
  for (const u of sql.all<{ id: string; claim: string }>("SELECT id, claim FROM unclear WHERE settled_at IS NULL")) {
    sql.run("UPDATE unclear SET claim = ? WHERE id = ?", JSON.stringify(renamed(sql, JSON.parse(u.claim) as Operation)), u.id);
  }
  for (const j of sql.all<{ id: string; kind: string; payload: string }>("SELECT id, kind, payload FROM jobs WHERE state = 'pending'")) {
    sql.run("UPDATE jobs SET payload = ? WHERE id = ?", JSON.stringify(nowPayload(sql, j.kind, JSON.parse(j.payload))), j.id);
  }
  const { names } = sql.all<{ names: string }>("DELETE FROM merged WHERE id = ? RETURNING names", id)[0];
  sql.run("UPDATE merge_steps SET until = ? WHERE id = ?", tx.id, id);
  sql.run("INSERT OR REPLACE INTO given_up (id, into_id, names, tx) VALUES (?, ?, ?, ?)", id, into, names, tx.id);
}

export function setApart(sql: Sql, m: MergeInput): void {
  sql.run("INSERT OR IGNORE INTO apart (a, b) VALUES (?, ?)", ...pair(m.from, m.into));
}

/** More than this under one word or value, and it tells nobody apart: "Ltd", a phone of the front desk. */
const COMMONPLACE = 20;

/** Those of a type that may be one: by a value both have, or by their names. A guess, the likeliest first. */
export function duplicates(sql: Sql, type: string, limit: number, now: number): Duplicate[] {
  const all = new Map<string, string>();
  for (const e of named(sql, type, now)) if (!all.has(e.id)) all.set(e.id, e.name);
  const found = new Map<string, Duplicate & { weight: number }>();
  const add = (x: string, y: string, why: string, weight: number) => {
    const [a, b] = pair(x, y);
    const key = JSON.stringify([a, b]);
    const d = found.get(key) ?? { a, b, names: [all.get(a)!, all.get(b)!], why: [], weight: 0 };
    d.why.push(why);
    d.weight += weight;
    found.set(key, d);
  };
  const pairs = (ids: string[], each: (a: string, b: string) => void) => {
    if (ids.length > COMMONPLACE) return;
    ids.forEach((a, i) => ids.slice(i + 1).forEach((b) => each(a, b)));
  };

  const name = typeDef(sql, type)?.name ?? "";
  // One value each has of its own, as an email or a phone: without case and marks, as people write it.
  const held = new Map<string, Set<string>>();
  for (const r of sql.all<{ subject: string; predicate: string; value: string }>(
    `SELECT f.subject, f.predicate, f.value FROM facts f JOIN predicates p ON p.name = f.predicate
     WHERE p.domain = ? AND p.kind = 'string' AND p.cardinality = 'one' AND p.name <> ? AND f.tx_to = ${END} AND f.valid_from <= ? AND f.valid_to > ?`,
    type, name, now, now,
  )) {
    const value = (JSON.parse(r.value) as string).toLowerCase().replace(/[\s()/-]+/g, "");
    // A plan, a colour, a state: too short to be anyone's own.
    if (value.length < 7) continue;
    const key = JSON.stringify([r.predicate, value]);
    held.set(key, (held.get(key) ?? new Set()).add(r.subject));
  }
  for (const [key, ids] of held) pairs([...ids].filter((id) => all.has(id)), (a, b) => add(a, b, `the same ${(JSON.parse(key) as string[])[0]}`, 4));

  const byWord = new Map<string, Set<string>>();
  const split = new Map([...all].map(([id, n]) => [id, words(n)]));
  for (const [id, ws] of split) for (const w of ws) byWord.set(w, (byWord.get(w) ?? new Set()).add(id));
  const seen = new Set<string>();
  for (const ids of byWord.values()) {
    pairs([...ids], (a, b) => {
      const key = JSON.stringify(pair(a, b));
      if (seen.has(key)) return;
      seen.add(key);
      const [x, y] = [split.get(a)!, split.get(b)!];
      const covers = (short: string[], long: string[]) => short.length > 1 && short.every((w) => long.some((l) => fits(w, l)));
      if ([...x].sort().join(" ") === [...y].sort().join(" ")) add(a, b, "the same name", 3);
      else if (covers(x, y) || covers(y, x)) add(a, b, "a name like it", 1);
    });
  }
  const apart = new Set(sql.all<{ a: string; b: string }>("SELECT a, b FROM apart").map((r) => JSON.stringify([r.a, r.b])));
  return [...found]
    .filter(([key]) => !apart.has(key))
    .map(([, d]) => d)
    .sort((a, b) => b.weight - a.weight || (a.a < b.a ? -1 : 1))
    .slice(0, limit)
    .map(({ weight: _, ...d }) => d);
}
