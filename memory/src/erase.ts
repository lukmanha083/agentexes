import type { ActInput } from "./memory";
import { touch } from "./facts";
import { idsOf } from "./ontology";
import { toIndex } from "./search";
import { canonical, END, Rejected, type Sql, type Tx } from "./sql";
import { CUT, GONE, Words } from "./words";

// Erasing what must not be kept, and not only be so no more. All tables are
// looked through by what the store says it has, so none can be forgotten.
// Where a link leads to the value it goes. Where only the same words stand a
// person says whether they mean it. What stays is that something was erased.

export interface ErasureInput {
  /** Who asks. */
  actor: string;
  /** The ids of facts. All that ever said the same of the same goes with them. */
  facts?: string[];
  /** The ids of claims. */
  claims?: string[];
  /** Words to look for, beside the values of these. */
  words?: string;
}

export interface EraseInput extends ErasureInput {
  /** What `erasure` gave: nothing goes that was not shown. */
  plan: string;
  /** Why. It is kept, so it must not hold what is erased. */
  reason: string;
  /** Of `perhaps`, the ids of the places where the words go too. */
  also?: string[];
}

export interface PlaceHeld {
  /** To be named in `also`. */
  id: string;
  /** The table. */
  in: string;
  /** What it is there. */
  of: string;
  /** The text round the value. */
  text: string;
}

export interface Preview {
  plan: string;
  /** A link leads there: it goes. */
  sure: PlaceHeld[];
  /** Only the same words: it goes if it is named in `also`. */
  perhaps: PlaceHeld[];
  /** What this cannot erase, by table and column, with the first of each. */
  stays: { in: string; count: number; text: string }[];
  notes: string[];
}

/** What is kept of an erasure. */
export interface Erasure {
  id: string;
  at: number;
  by: string;
  reason: string;
  actionId: string;
  /** What was said of what, without the value. */
  about: { subject: string; predicate: string }[];
  facts: string[];
  claims: string[];
  /** How many of each table. */
  places: Record<string, number>;
}

/** What is erased: a value of a subject, by all ids the two went by. */
interface Triple {
  subjects: string[];
  predicate: string;
  values: string[];
  /** The entity it leads to, as it is known now, if it is a link. */
  ref: string | null;
}

const MOST = 1000;
/** The columns in which words are replaced. All others are only told of. */
const FREE: Record<string, string[]> = {
  messages: ["text"],
  sessions: ["summary"],
  runs: ["goal", "reason", "judged_reason"],
  steps: ["input", "output", "error", "ref"],
  skills: ["use_when", "how", "avoid", "review_reason"],
  claims: ["value", "evidence", "mentions"],
  unclear: ["message", "claim", "fields", "same"],
  actions: ["params", "reason", "error"],
  waiting: ["request", "plan", "reason"],
  approvals: ["request"],
  jobs: ["payload", "error"],
  merged: ["names"],
  given_up: ["names"],
  erased: ["reason"],
  // These only if they are of the past: a rule of now is defined anew.
  policies: ["conditions", "grants"],
  events: ["def"],
  definitions: ["def"],
  base: ["body"],
};
const RULES = ["policies", "events", "definitions"];
const JSONS = new Set(["value", "mentions", "claim", "fields", "params", "request", "payload", "names", "conditions", "grants", "def"]);
/** What is copied from elsewhere, and goes with that. */
const COPIES = new Set(["outbox", "embed_tries", "answers"]);
const OF: Record<string, string> = {
  messages: "(SELECT s.actor || ' / ' || s.id FROM sessions s WHERE s.row = messages.session) || ', message ' || n",
  sessions: "actor || ' / ' || id",
  runs: "'r' || row",
  steps: "'r' || run || ', step ' || n",
  skills: "name || ', version ' || version",
  claims: "subject || ' ' || predicate || ', ' || id",
};

const holes = (list: unknown[]) => list.map(() => "?").join(", ");
/** In parts, as a query has 100 values at most. */
function each<T>(sql: Sql, ids: string[], query: (holes: string) => string): T[] {
  const found: T[] = [];
  for (let i = 0; i < ids.length; i += 50) {
    const part = ids.slice(i, i + 50);
    found.push(...sql.all<T>(query(holes(part)), ...part));
  }
  return found;
}

/** Whose a row is: an id that was given up to another is, in what was written before, of the one it was merged into. */
const ownerOf = (sql: Sql, id: string, tx: number): string =>
  sql.all<{ into_id: string }>("SELECT into_id FROM merged WHERE id = ?1 UNION ALL SELECT into_id FROM given_up WHERE id = ?1 AND tx > ?2 LIMIT 1", id, tx)[0]?.into_id ?? id;
/** Every id that something was ever written under. */
const everIds = (sql: Sql, now: string): string[] => [...idsOf(sql, now), ...sql.all<{ id: string }>("SELECT id FROM given_up WHERE into_id = ?", now).map((r) => r.id)];

const around = (text: string, at: number) => {
  const from = Math.max(0, at - 80);
  return `${from > 0 ? "…" : ""}${text.slice(from, at + 160)}${text.length > at + 160 ? "…" : ""}`;
};

/** The words within a value of several parts. */
function leaves(v: unknown): string[] {
  if (typeof v === "string") return v.trim().length >= 3 ? [v] : [];
  return v !== null && typeof v === "object" ? Object.values(v).flatMap(leaves) : [];
}

type Json = Record<string, unknown>;
const isObject = (v: unknown): v is Json => v !== null && typeof v === "object" && !Array.isArray(v);

/**
 * What a text or a value of JSON is without what is erased. `linked`: a link
 * leads there. Then what is the value itself goes too, and what an operation
 * says of another thing is left, as it is not what was named. Else a person
 * chose it, and all that has the words goes, but of nobody else than was named.
 */
class Eraser {
  constructor(private triples: Triple[], private words: Words, private linked: boolean) {}

  private itself(v: unknown): boolean {
    return this.linked && this.triples.some((t) => t.values.includes(canonical(v)));
  }
  text(v: string): string {
    return this.itself(v) ? GONE : this.words.out(v, this.linked);
  }
  /** `truth`: also yes and no, which elsewhere may be of anything. */
  free(v: unknown, truth = false): unknown {
    if (v === null) return v;
    if ((typeof v !== "boolean" || truth) && this.itself(v)) return GONE;
    if (typeof v === "string") return this.text(v);
    if (typeof v === "number") return this.words.is(v) ? GONE : v;
    if (Array.isArray(v)) return v.map((x) => this.free(x, truth));
    if (typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [this.words.out(k, this.linked), this.free(x, truth)]));
    return v;
  }
  /** Whether an operation says what is erased. */
  says(o: Json): boolean {
    return o.value !== undefined && this.triples.some((t) => o.predicate === t.predicate && t.subjects.includes(o.subject as string) && t.values.includes(canonical(o.value)));
  }
  mayTouch(subject: unknown): boolean {
    // Of what is unclear the subject is not known yet.
    return this.triples.length === 0 || subject === undefined || subject === "" || this.triples[0].subjects.includes(subject as string);
  }
  private operation(o: Json): Json {
    const { value, evidence, mentions, ...rest } = o;
    if (this.says(o)) return { ...rest, value: GONE, ...(evidence !== undefined && { evidence: GONE }) };
    if (!this.mayTouch(o.subject) || (this.linked && !isObject(value))) return o;
    return { ...rest, ...(value !== undefined && { value: this.free(value, true) }), ...(evidence !== undefined && { evidence: this.free(evidence) }), ...(mentions !== undefined && { mentions: this.free(mentions) }) };
  }
  private payload(v: unknown): unknown {
    if (!isObject(v) || !Array.isArray(v.ops)) return this.free(v);
    const { ops, ...rest } = v;
    return { ...(this.free(rest) as Json), ops: (ops as Json[]).map((o) => this.operation(o)) };
  }
  /** `ofErasure`: a record of an erasure, which holds ids, and one text. */
  private params(v: Json, ofErasure: boolean): unknown {
    return ofErasure ? { ...v, ...(v.reason !== undefined && { reason: this.free(v.reason) }) } : this.free(v);
  }
  json(column: string, v: unknown, ofErasure: boolean): unknown {
    if (column === "params") return this.params(v as Json, ofErasure);
    if (column === "payload") return this.payload(v);
    if (column === "claim") return this.operation(v as Json);
    if (column !== "request") return this.free(v, column === "value");
    const { params, effects, job, plan } = v as { params?: Json; effects?: Json[]; job?: Json; plan?: string };
    return {
      ...(v as Json),
      ...(params !== undefined && { params: this.params(params, ofErasure) }),
      ...(effects !== undefined && { effects: effects.map((o) => this.operation(o)) }),
      ...(job !== undefined && { job: { ...job, payload: this.payload(job.payload ?? null) } }),
      ...(plan !== undefined && { plan: this.text(plan) }),
    };
  }
}

interface Found {
  table: string;
  row: number;
  /** The columns with what is to stand there. */
  changes: Record<string, string | null>;
  place: PlaceHeld;
}

export interface Search {
  triples: Triple[];
  /** Whether a text tells of what is erased. */
  tells: (text: string) => boolean;
  /** The ids of the facts, of the claims, and of the actions that wrote them or would. */
  facts: string[];
  claims: string[];
  actions: string[];
  sure: Found[];
  perhaps: Found[];
  stays: Preview["stays"];
  notes: string[];
}

/** The tables of the store and their columns of text, whatever version it is. */
function columns(sql: Sql): { table: string; name: string }[] {
  const all = sql.all<{ name: string; sql: string | null }>("SELECT name, sql FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite%' AND name NOT LIKE '\\_cf%' ESCAPE '\\'");
  const virtual = all.filter((t) => t.sql?.startsWith("CREATE VIRTUAL")).map((t) => t.name);
  return all
    .filter((t) => !virtual.some((v) => t.name === v || t.name.startsWith(`${v}_`)) && !COPIES.has(t.name))
    .flatMap((t) => sql.all<{ name: string; type: string }>(`PRAGMA table_info("${t.name}")`).filter((c) => c.type === "TEXT").map((c) => ({ table: t.name, name: c.name })))
    // The rest of an erasure is ids and counts.
    .filter((c) => c.table !== "erased" || c.name === "reason");
}

const isRef = (sql: Sql, predicate: string) => sql.all("SELECT 1 FROM predicates WHERE name = ? AND kind = 'ref'", predicate).length > 0;

interface Said { id: string; subject: string; predicate: string; value: string; tx: number }

interface ClaimRow { rid: number; id: string; subject: string; predicate: string; value: string; tx: number; source: string | null; decided_by: string | null; fact_ids: string | null }

/** The facts and claims that are named, each of whom it is of now. */
const namedBy = (sql: Sql, e: ErasureInput): Said[] =>
  [
    ...each<Said>(sql, e.facts ?? [], (h) => `SELECT DISTINCT fact_id AS id, subject, predicate, value, tx_from AS tx FROM facts WHERE fact_id IN (${h})`),
    ...each<Said>(sql, e.claims ?? [], (h) => `SELECT id, subject, predicate, value, tx FROM claims WHERE id IN (${h})`),
  ].map((r) => ({ ...r, subject: ownerOf(sql, r.subject, r.tx) }));

/** What they say. They are of one entity, as the gate judges by whose it is. */
function triplesOf(sql: Sql, e: ErasureInput): Triple[] {
  const named = namedBy(sql, e);
  const unknown = [...(e.facts ?? []), ...(e.claims ?? [])].find((id) => !named.some((n) => n.id === id));
  if (unknown !== undefined) throw new Rejected("request", `no ${e.facts?.includes(unknown) ? "fact" : "claim"} "${unknown}"`);
  if (named.some((n) => n.subject !== named[0].subject)) throw new Rejected("request", "an erasure is of one entity: name those of another apart");
  const triples = new Map<string, Triple>();
  for (const { subject, predicate, value, tx } of named) {
    const said: unknown = JSON.parse(value);
    const ref = isRef(sql, predicate) && typeof said === "string" ? ownerOf(sql, said, tx) : null;
    const values = ref === null ? [value] : idsOf(sql, ref).map(canonical);
    triples.set(canonical([predicate, values[0]]), { subjects: idsOf(sql, subject), predicate, values, ref });
  }
  return [...triples.values()];
}

function look(sql: Sql, e: ErasureInput): Search {
  const triples = triplesOf(sql, e);
  const notes: string[] = [];
  const values = triples.map((t) => ({ value: JSON.parse(t.values[0]) as unknown, ref: isRef(sql, t.predicate) }));
  const said = values.filter(({ value, ref }) => !ref && (typeof value === "number" || (typeof value === "string" && value.trim().length >= 3))).map(({ value }) => value as string | number);
  if (said.length < values.length) notes.push("a value that is an entity, yes or no, of several parts, or shorter than 3 letters is looked for only where a link leads: name words of it to look for them");
  if (e.words !== undefined) said.push(e.words);
  const words = new Words(said);
  const parts = new Words(values.flatMap(({ value }) => (typeof value === "object" ? leaves(value) : [])));
  const shownAt = (text: string) => around(text, Math.max(0, words.at(text)));
  const byLink = new Eraser(triples, words, true);
  // What was written then may have ids that were given up since.
  const ever = triples.map((t) => ({ ...t, subjects: everIds(sql, t.subjects[0]), values: t.ref === null ? t.values : everIds(sql, t.ref).map(canonical) }));
  /** By the ids as they were at a transaction. */
  const byThen = (tx: number) => new Eraser(triples.map((t, i) => ({
    ...t, subjects: ever[i].subjects.filter((id) => ownerOf(sql, id, tx) === t.subjects[0]),
    values: t.ref === null ? t.values : ever[i].values.filter((v) => ownerOf(sql, JSON.parse(v) as string, tx) === t.ref),
  })), words, true);
  const says = (t: Triple, r: { subject: string; value: string }, tx: number) =>
    ownerOf(sql, r.subject, tx) === t.subjects[0] && (t.ref === null ? t.values.includes(r.value) : ownerOf(sql, JSON.parse(r.value) as string, tx) === t.ref);
  const byChoice = new Eraser(triples, words, false);

  const facts = triples.flatMap((t, i) => sql.all<{ row: number; fact_id: string; source: string | null; subject: string; predicate: string; value: string; tx_from: number }>(
    "SELECT row, fact_id, source, subject, predicate, value, tx_from FROM facts WHERE subject IN (SELECT value FROM json_each(?)) AND predicate = ? AND value IN (SELECT value FROM json_each(?))", JSON.stringify(ever[i].subjects), t.predicate, JSON.stringify(ever[i].values))
    .filter((f) => says(t, f, f.tx_from)));
  const factIds = new Set(facts.map((f) => f.fact_id));
  const made = (c: ClaimRow): string[] => (c.fact_ids === null ? [] : (JSON.parse(c.fact_ids) as string[]));
  const claims = new Map(
    triples.length === 0 ? [] : sql.all<ClaimRow>(
      `SELECT rowid AS rid, id, subject, predicate, value, tx, source, decided_by, fact_ids FROM claims
       WHERE (predicate IN (SELECT value FROM json_each(?1)) AND value IN (SELECT value FROM json_each(?2)))
          OR EXISTS (SELECT 1 FROM json_each(fact_ids) j WHERE j.value IN (SELECT value FROM json_each(?3)))`,
      JSON.stringify(triples.map((t) => t.predicate)), JSON.stringify(ever.flatMap((t) => t.values)), JSON.stringify([...factIds]))
      .filter((c) => triples.some((t) => c.predicate === t.predicate && says(t, c, c.tx)) || made(c).some((id) => factIds.has(id)))
      .map((c) => [c.id, c]),
  );
  const actions = new Set([...facts.map((f) => f.source), ...[...claims.values()].flatMap((c) => [c.source, c.decided_by])].filter((id) => id !== null));
  if ([...claims.values()].some((c) => triples.some((t) => c.predicate === t.predicate) && made(c).some((id) => !factIds.has(id)))) {
    notes.push("a claim that is named made facts: name those too");
  }

  const records = new Set(sql.all<{ id: string }>("SELECT 'actions:' || a.rowid AS id FROM actions a WHERE a.action = 'erase' UNION ALL SELECT 'waiting:' || w.rowid FROM waiting w JOIN actions a ON a.id = w.action_id WHERE a.action = 'erase'").map((r) => r.id));
  /** What of a column is looked through: of the record of an erasure only what a person wrote. */
  const shown = (id: string, name: string, text: string): string => {
    if (!records.has(id)) return text;
    if (name === "params") return String((JSON.parse(text) as Json).reason ?? "");
    if (name === "request") return String((JSON.parse(text) as { params: Json }).params.reason ?? "");
    return id.startsWith("waiting:") && name === "reason" ? text : "";
  };

  const sure = new Map<string, Found>();
  const perhaps = new Map<string, Found>();

  /** What a row would be without the value; null if nothing of it changes. */
  const find = (table: string, row: number, by: Eraser): Found | null => {
    const id = `${table}:${row}`;
    const first = sql.all<{ name: string }>(`PRAGMA table_info("${table}")`)[0].name;
    const got = { ...sql.all<Record<string, string | null>>(`SELECT ${OF[table] ?? `"${first}"`} AS "of ", * FROM "${table}" WHERE rowid = ?`, row)[0] };
    if (RULES.includes(table) && Number(got.tx_to) === END) return null;
    if (table === "base") {
      // Spaces are told all rules in their order, so one that a later one took the place of is not missed.
      const over = sql.all("SELECT 1 FROM base a JOIN base b ON b.kind = a.kind AND b.n > a.n AND json_extract(b.body, '$.id') = json_extract(a.body, '$.id') WHERE a.n = ? AND a.kind = 'policy' AND b.body <> '' LIMIT 1", row).length > 0;
      if (!over) return null;
      const body = got.body!;
      return { table, row, changes: { body: "" }, place: { id, in: table, of: `policy ${(JSON.parse(body) as Json).id}`, text: shownAt(body) } };
    }
    // What was said of another is erased by its own id.
    if (by === byChoice && table === "claims" && !by.mayTouch(ownerOf(sql, got.subject!, Number(got.tx)))) return null;
    if (by === byChoice) Object.assign(got, sure.get(id)?.changes);
    const changes: Found["changes"] = {};
    let text = "";
    for (const name of FREE[table]) {
      const old = got[name];
      if (old === null) continue;
      let now: string | null;
      if (JSONS.has(name)) {
        const before: unknown = JSON.parse(old);
        const after = by.json(name, before, records.has(id));
        now = canonical(after) === canonical(before) ? old : JSON.stringify(after);
      } else now = by.text(old);
      if (now === old) continue;
      changes[name] = now;
      text ||= shownAt(old);
    }
    if (by !== byChoice && table === "claims") {
      // What a claim rests on may say it in other words.
      for (const [name, now] of [["evidence", GONE], ["mentions", null]] as const) if (got[name] !== null && got[name] !== now) changes[name] = now;
      text ||= around(got.value!, 0);
    }
    if (Object.keys(changes).length === 0) return null;
    if (table === "unclear") changes.same = `${GONE} ${got.id}`;
    return { table, row, changes, place: { id, in: table, of: String(got["of "]), text } };
  };
  const writtenAt = (table: string, row: number) => sql.all<{ tx: number }>(
    table === "waiting" ? "SELECT a.tx FROM waiting w JOIN actions a ON a.id = w.action_id WHERE w.rowid = ?" : table === "approvals" ? "SELECT CAST(substr(id, 2) AS INTEGER) AS tx FROM approvals WHERE rowid = ?" : `SELECT tx FROM ${table} WHERE rowid = ?`, row)[0].tx;
  const link = (table: string, row: number) => {
    const found = find(table, row, byThen(writtenAt(table, row)));
    if (found !== null) sure.set(found.place.id, found);
  };

  for (const f of facts) {
    sure.set(`facts:${f.row}`, { table: "facts", row: f.row, changes: {}, place: { id: `facts:${f.row}`, in: "facts", of: `${f.subject} ${f.predicate}, ${f.fact_id}`, text: around(f.value, 0) } });
  }
  for (const c of claims.values()) link("claims", c.rid);
  // An action may have asked to write it, and never did.
  if (triples.length > 0) {
    const scalars = triples.every((t) => !/^[[{]/.test(t.values[0])) ? ever.flatMap((t) => t.values) : [""];
    const within = (v: unknown, by: Eraser): boolean => v !== null && typeof v === "object" && ((isObject(v) && by.says(v)) || Object.values(v).some((x) => within(x, by)));
    for (const [table, column, key] of [["waiting", "request", "action_id"], ["approvals", "request", "id"], ["jobs", "payload", "action_id"], ["base", "body", "n"]]) {
      // The parts of an object may stand in any order, so there each is read.
      for (const part of scalars) {
        for (const r of sql.all<{ rid: number; key: string; text: string }>(`SELECT rowid AS rid, ${key} AS key, ${column} AS text FROM ${table} WHERE ${column} <> ''${table === "base" ? " AND kind = 'share'" : ""} AND instr(${column}, ?) > 0`, part)) {
          const body: unknown = JSON.parse(r.text);
          if (!within(body, table === "base" ? byLink : byThen(writtenAt(table, r.rid)))) continue;
          if (table === "waiting" || table === "jobs") actions.add(r.key);
          if (table !== "base") {
            link(table, r.rid);
            continue;
          }
          const id = `base:${r.rid}`;
          const left = (body as Json[]).filter((o) => !byLink.says(o));
          sure.set(id, { table, row: r.rid, changes: { body: JSON.stringify(left) }, place: { id, in: table, of: `share ${r.rid}`, text: shownAt(r.text) } });
        }
      }
    }
  }
  for (const [table, key] of [["actions", "id"], ["waiting", "action_id"], ["jobs", "action_id"]]) {
    for (const { rid } of each<{ rid: number }>(sql, [...actions], (h) => `SELECT rowid AS rid FROM ${table} WHERE ${key} IN (${h})`)) link(table, rid);
  }

  const stays = new Map<string, Preview["stays"][number]>();
  let cut = false;
  for (const { table, name } of said.length === 0 ? [] : columns(sql)) {
    const seen = new Set<number>();
    // Of a text that was cut short a part of the value may be left.
    const short = { steps: ` OR instr("${name}", '${CUT}') > 0`, claims: ` OR length("${name}") > 2000` }[table] ?? "";
    for (const part of words.parts) {
      for (let after = -1; ; ) {
        const rows = sql.all<{ rid: number; text: string }>(`SELECT rowid AS rid, "${name}" AS text FROM "${table}" WHERE rowid > ? AND (instr(lower("${name}"), ?) > 0${short}) ORDER BY rowid LIMIT 200`, after, part);
        for (const { rid, text } of rows) {
          const id = `${table}:${rid}`;
          if (seen.has(rid) || (table === "facts" && sure.has(id))) continue;
          seen.add(rid);
          // Of what goes anyway, what is left of it.
          let left = shown(id, name, sure.get(id)?.changes[name] ?? text);
          if (words.at(left) < 0) continue;
          if (FREE[table]?.includes(name)) {
            const found = perhaps.get(id) ?? find(table, rid, byChoice);
            if (found !== null && !perhaps.has(id)) {
              if (perhaps.size < MOST) perhaps.set(id, found);
              else cut = true;
            }
            left = shown(id, name, found?.changes[name] ?? left);
          }
          const at = words.at(left);
          if (at < 0) continue;
          const column = `${table}.${name}`;
          const there = stays.get(column);
          if (there === undefined) stays.set(column, { in: column, count: 1, text: around(left, at) });
          else there.count++;
        }
        if (rows.length < 200) break;
        after = rows.at(-1)!.rid;
      }
    }
  }
  if (cut) notes.push(`there are more than ${MOST} places with the same words: erase these, and look again`);
  if (said.length > 0) notes.push("what says it in other words is not found, nor a few letters of it where a text was cut short");
  if ([...perhaps.values()].some((f) => ["messages", "unclear"].includes(f.table))) notes.push("a message that stays and is read again may bring it back");
  if (sql.all("SELECT 1 FROM spaces LIMIT 1").length > 0) notes.push("the spaces are not looked through: ask each");
  return {
    triples, tells: (text) => words.at(text) >= 0 || parts.at(text) >= 0,
    facts: [...factIds], claims: [...claims.keys()], actions: [...actions], sure: [...sure.values()], perhaps: [...perhaps.values()], stays: [...stays.values()], notes,
  };
}

/** Names what was shown: the places, what is left there, and who else is said to have it. The value is not in it. */
function planOf(s: Search): string {
  const others = s.stays.filter((x) => x.in === "facts.value" || x.in === "claims.value").map((x) => [x.in, x.count]);
  const shown = [s.sure, s.perhaps].map((list) => list.map((f) => [f.place.id, f.changes]).sort((x, y) => (x[0] < y[0] ? -1 : 1)));
  let [a, b] = [0xdeadbeef, 0x41c6ce57];
  for (const c of canonical([others, ...shown])) {
    a = Math.imul(a ^ c.charCodeAt(0), 2654435761);
    b = Math.imul(b ^ c.charCodeAt(0), 1597334677);
  }
  return `p${(a >>> 0).toString(16)}${(b >>> 0).toString(16)}`;
}

/** Of whom an erasure is, for the gate, which is asked before anything is told. Words are of nobody. */
export function erasedOf(sql: Sql, e: ErasureInput): (string | null)[] {
  return [...new Set(namedBy(sql, e).map((n) => n.subject)), ...(e.words === undefined ? [] : [null])];
}

/** What an erasure would do. It writes nothing. */
export function previewOf(sql: Sql, e: ErasureInput): Preview {
  const s = look(sql, e);
  return { plan: planOf(s), sure: s.sure.map((f) => f.place), perhaps: s.perhaps.map((f) => f.place), stays: s.stays, notes: s.notes };
}

/** What the gate says in an answer, which is no value. */
const GATES = new Set(["decision", "outcome", "policy"]);
/** Whether an answer tells of a value. Its numbers are mostly times and counts. */
const tellsIn = (v: unknown, tells: (text: string) => boolean, key = ""): boolean => {
  if (v !== null && typeof v === "object") return Object.entries(v).some(([k, x]) => !GATES.has(k) && tellsIn(x, tells, Array.isArray(v) ? key : k));
  if (key === "reason" && /^(allowed|denied|approved) by |^policy "/.test(String(v))) return false;
  return (typeof v === "string" || key === "value") && tells(String(v));
};

/** Refuses what was not shown, or what would be kept by saying why: `reasons` are of who erases and of who allows it. Gives what it found, for `erase`. */
export function erasable(sql: Sql, e: EraseInput, reasons = [e.reason]): Search {
  const s = look(sql, e);
  if (reasons.some(s.tells)) throw new Rejected("request", "the reason is kept, so it cannot hold what is erased");
  if (planOf(s) !== e.plan) throw new Rejected("request", "what would be erased is not what was shown: look again, by erasure");
  const other = (e.also ?? []).find((id) => !s.perhaps.some((f) => f.place.id === id));
  if (other !== undefined) throw new Rejected("request", `"${other}" is none of the places that were shown under perhaps`);
  if (s.sure.length === 0 && (e.also ?? []).length === 0) throw new Rejected("request", "nothing is named that would be erased");
  return s;
}

/** Erases what was shown, and of `perhaps` what is named. `s` is what `erasable` found, with nothing written since. */
export function erase(sql: Sql, tx: Tx, e: EraseInput, s: Search, actionId: string): Erasure {
  const chosen = [...s.sure, ...s.perhaps.filter((f) => e.also?.includes(f.place.id))];
  const places: Record<string, number> = {};
  const indexes = new Set<string>();
  const unindex = (id: string, text: string) => {
    sql.run("DELETE FROM outbox WHERE fact_id = ?", id);
    sql.run("DELETE FROM embed_tries WHERE id = ?", id);
    sql.run("DELETE FROM vectors WHERE fact_id = ?", id);
    // No text: the vector outside is taken out.
    toIndex(sql, id, text);
  };

  for (const id of new Set(chosen.map((f) => f.place.id))) {
    const table = id.slice(0, id.indexOf(":"));
    places[table] = (places[table] ?? 0) + 1;
  }
  // One of `perhaps` may be what is left of one that is sure, so it comes after.
  for (const f of chosen) {
    if (f.table === "facts" || f.changes.body === "") {
      sql.run(`DELETE FROM ${f.table} WHERE rowid = ?`, f.row);
      continue;
    }
    const names = Object.keys(f.changes);
    sql.run(`UPDATE ${f.table} SET ${names.map((n) => `${n} = ?`).join(", ")} WHERE rowid = ?`, ...Object.values(f.changes), f.row);
    // What waited to write it, or was to be decided, is over: it would write what stands there now.
    if (f.table === "claims") sql.run("UPDATE claims SET state = 'rejected', decided_tx = ?, decided_by = ?, fact_ids = '[]' WHERE rowid = ? AND state = 'pending'", tx.id, actionId, f.row);
    if (f.table === "unclear") sql.run("UPDATE unclear SET settled_at = ?, settled_by = ? WHERE rowid = ? AND settled_at IS NULL", tx.at, e.actor, f.row);
    if (f.table === "jobs") sql.run("UPDATE jobs SET state = 'failed', error = 'what it was to do was erased', done_tx = ? WHERE rowid = ? AND state = 'pending'", tx.id, f.row);
    if (f.table === "approvals") sql.run("UPDATE approvals SET revoked_at = ? WHERE rowid = ? AND revoked_at IS NULL", tx.at, f.row);
    if (f.table === "waiting") {
      sql.run("UPDATE actions SET outcome = 'refused' WHERE id = (SELECT action_id FROM waiting WHERE rowid = ? AND decided_at IS NULL)", f.row);
      sql.run("UPDATE waiting SET decided_at = ?, decided_by = ?, approved = 0, reason = 'what it was to do was erased' WHERE rowid = ? AND decided_at IS NULL", tx.at, e.actor, f.row);
    }
    // The words are found no more, nor by their meaning.
    const again = (index: string, id: string, text: string) => {
      sql.run(`UPDATE ${index} SET text = ? WHERE rowid = ?`, text, f.row);
      indexes.add(index);
      unindex(id, text);
    };
    if (f.table === "messages") again("message_text", `m${f.row}`, f.changes.text!);
    if (f.table === "runs" && f.changes.goal !== undefined) again("run_text", `r${f.row}`, f.changes.goal!);
    if (f.table === "skills" && f.changes.use_when !== undefined) {
      const [{ name }] = sql.all<{ name: string }>("SELECT name FROM skills WHERE row = ?", f.row);
      again("skill_text", `k${f.row}`, `${name.replace(/[_-]+/g, " ")}\n${f.changes.use_when}`);
    }
  }
  for (const id of s.facts) {
    sql.run("DELETE FROM fact_text WHERE fact_id = ?", id);
    unindex(id, "");
  }
  if (s.facts.length > 0) indexes.add("fact_text");
  // A word that is deleted stays in the index until its parts are made one.
  for (const index of indexes) sql.run(`INSERT INTO ${index} (${index}) VALUES ('optimize')`);

  // The key stays, or a late copy of a request would do its work again. Of a request whose answer names nothing of it a digest stays, for as long as answers are kept.
  const ids = [...s.facts, ...s.claims, ...s.actions].map((id) => JSON.stringify(id));
  for (const { key, answer } of sql.all<{ key: string; answer: string }>("SELECT key, answer FROM answers WHERE request <> ''")) {
    if (tellsIn(JSON.parse(answer), s.tells) || ids.some((id) => answer.includes(id))) sql.run("UPDATE answers SET request = '', answer = 'null' WHERE key = ?", key);
  }

  // The states of what is left must still follow each other.
  const about = s.triples.map(({ subjects, predicate }) => ({ subject: subjects[0], predicate }));
  for (const { subject, predicate } of about) {
    touch(sql, tx, subject, predicate);
  }
  const kept: Erasure = { id: `e${tx.id}`, at: tx.at, by: e.actor, reason: e.reason, actionId, about, facts: s.facts, claims: s.claims, places };
  sql.run("INSERT INTO erased (id, at, action_id, by, reason, about, facts, claims, sources, places) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    kept.id, kept.at, actionId, kept.by, kept.reason, JSON.stringify(about), JSON.stringify(s.facts), JSON.stringify(s.claims), JSON.stringify(s.actions), JSON.stringify(places));
  return kept;
}

interface ErasedRow { id: string; at: number; action_id: string; by: string; reason: string; about: string; facts: string; claims: string; places: string }

/** The erasures, the last first: of a subject, or all. `source`: only of what that action wrote. */
export function erasures(sql: Sql, q: { subject?: string; limit?: number }, source?: string): Erasure[] {
  let test = "1";
  const args: string[] = [];
  if (q.subject !== undefined) {
    test = "EXISTS (SELECT 1 FROM json_each(about) j WHERE json_extract(j.value, '$.subject') IN (SELECT value FROM json_each(?)))";
    args.push(JSON.stringify(idsOf(sql, q.subject)));
  } else if (source !== undefined) {
    test = "EXISTS (SELECT 1 FROM json_each(sources) j WHERE j.value = ?)";
    args.push(source);
  }
  return sql.all<ErasedRow>(`SELECT * FROM erased WHERE ${test} ORDER BY rowid DESC LIMIT ?`, ...args, q.limit ?? 100).map((r) => ({
    id: r.id, at: r.at, by: r.by, reason: r.reason, actionId: r.action_id, about: JSON.parse(r.about) as Erasure["about"],
    facts: JSON.parse(r.facts) as string[], claims: JSON.parse(r.claims) as string[], places: JSON.parse(r.places) as Record<string, number>,
  }));
}

/** An erasure as the gate records it and a person is asked for it: by ids, never by what they say. */
export const asAction = ({ actor, facts = [], claims = [], also = [], plan, reason }: EraseInput, target: string | null): ActInput => ({ actor, action: "erase", target, params: { facts, claims, also, plan, reason } });
export const fromAction = (a: ActInput): EraseInput => ({ ...(a.params as unknown as Omit<EraseInput, "actor">), actor: a.actor });
