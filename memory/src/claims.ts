import { checkEvent, recordEvent } from "./events";
import { assertFact, changedSince, checkFact, type FactInput } from "./facts";
import { event, idsOf } from "./ontology";
import type { Match } from "./resolve";
import { canonical, END, Rejected, type Sql, type SqlValue, type Tx } from "./sql";

// A claim is what someone said and nobody vouched for: a customer's word, or
// what a model read in a chat. It has the shape of a fact and is kept apart
// from the facts, so nothing that reads facts can take it for one: not the
// gate, not a query, not a context. It displaces nothing. When it is
// confirmed it is written as a fact, with every check a fact has.

export interface ClaimInput extends FactInput {
  /** What it rests on, for whoever decides: the words said, or where they stand. */
  evidence?: string;
  /** By field, how the entities it names were found. For whoever decides; a claim is not refused for it. */
  mentions?: Record<string, Mention>;
}

/** The words that point to an entity, and how they were taken. */
export interface Mention {
  words: string;
  /** `chosen`: a person said which, as it could not be told. */
  how: "named" | "sender" | "chosen";
  /** The name that was looked up. */
  name: string;
  path?: string;
  /** The entities the path went through. */
  through?: string[][];
  match: Match;
  /** If `linked`: the entities that spoke for this one, and the others that fit the name. */
  by?: string[];
  others?: string[];
}

export type ClaimState = "pending" | "confirmed" | "rejected";
/** Who is to decide a claim: the check of its event, a person, or nobody, as nothing rests on it. */
export type WaitsFor = "check" | "review" | "none";

export interface Claim {
  id: string;
  subject: string;
  /** The predicate; or the name of an event, and then the value is its fields. */
  predicate: string;
  value: unknown;
  validFrom: number;
  validTo: number | null;
  evidence: string | null;
  mentions: Record<string, Mention> | null;
  state: ClaimState;
  waitsFor: WaitsFor;
  /** The transaction and the action it was claimed in. */
  tx: number;
  source: string | null;
  /** The transaction it was decided in, and the action, or the job of its check. */
  decidedTx: number | null;
  decidedBy: string | null;
  /** Of a confirmed claim: the facts that say it. */
  factIds: string[];
}

export interface ClaimQuery {
  subject?: string;
  predicate?: string;
  /** Default: pending. */
  state?: ClaimState;
  waitsFor?: WaitsFor;
  limit?: number;
}

interface Row {
  id: string;
  subject: string;
  predicate: string;
  value: string;
  valid_from: number;
  valid_to: number;
  evidence: string | null;
  mentions: string | null;
  state: ClaimState;
  waits_for: WaitsFor;
  tx: number;
  source: string | null;
  decided_tx: number | null;
  decided_by: string | null;
  fact_ids: string | null;
}

function toClaim(r: Row): Claim {
  return {
    id: r.id,
    subject: r.subject,
    predicate: r.predicate,
    value: JSON.parse(r.value),
    validFrom: r.valid_from,
    validTo: r.valid_to === END ? null : r.valid_to,
    evidence: r.evidence,
    mentions: r.mentions === null ? null : (JSON.parse(r.mentions) as Record<string, Mention>),
    state: r.state,
    waitsFor: r.waits_for,
    tx: r.tx,
    source: r.source,
    decidedTx: r.decided_tx,
    decidedBy: r.decided_by,
    factIds: r.fact_ids === null ? [] : (JSON.parse(r.fact_ids) as string[]),
  };
}

/**
 * Records a claim that the ontology would let be a fact, or an event. What
 * rests on other facts, a lifecycle or the needs of an event, is checked when
 * it is confirmed. An event claimed again, as when a message is read twice,
 * is the claim it was. `check` says that a check is to be left for it.
 */
export function makeClaim(sql: Sql, tx: Tx, c: ClaimInput, source: string | null): { id: string; check: boolean } {
  const def = event(sql, c.predicate);
  let checked: { value: string; from: number; to: number };
  if (def === null) checked = checkFact(sql, tx, c);
  else {
    checked = { value: canonical(checkEvent(sql, def, c)), from: c.validFrom ?? tx.at, to: END };
    const before = sql.all<{ id: string }>(
      "SELECT id FROM claims WHERE subject = ? AND predicate = ? AND value = ? AND valid_from = ?",
      c.subject,
      c.predicate,
      checked.value,
      checked.from,
    )[0];
    if (before !== undefined) return { id: before.id, check: false };
  }
  const { value, from, to } = checked;
  const confirm = def?.confirm ?? "review";
  // A name that only nearly fits, or fits others too, is for a person to see, whoever else would decide.
  const unsure = Object.values(c.mentions ?? {}).some((m) => m.match === "partial" || m.match === "linked");
  const waitsFor: WaitsFor = unsure ? "review" : typeof confirm === "object" ? "check" : confirm;
  const id = `c${tx.id}.${tx.seq++}`;
  sql.run(
    `INSERT INTO claims (id, subject, predicate, value, valid_from, valid_to, evidence, mentions, state, waits_for, tx, source)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?, ?)`,
    id,
    c.subject,
    c.predicate,
    value,
    from,
    to,
    c.evidence ?? null,
    c.mentions === undefined ? null : JSON.stringify(c.mentions),
    waitsFor,
    tx.id,
    source,
  );
  return { id, check: waitsFor === "check" };
}

/** The check could not decide a claim: a person is to. */
export function toReview(sql: Sql, id: string): void {
  sql.run("UPDATE claims SET waits_for = 'review' WHERE id = ? AND state = 'pending'", id);
}

export function claim(sql: Sql, id: string): Claim {
  const row = sql.all<Row>("SELECT * FROM claims WHERE id = ?", id)[0];
  if (row === undefined) throw new Rejected("request", `no claim "${id}"`);
  return toClaim(row);
}

function decide(sql: Sql, tx: Tx, c: Claim, state: ClaimState, by: string | null, factIds: string[]): void {
  sql.run(
    "UPDATE claims SET state = ?, decided_tx = ?, decided_by = ?, fact_ids = ? WHERE id = ?",
    state,
    tx.id,
    by,
    JSON.stringify(factIds),
    c.id,
  );
}

function pending(sql: Sql, id: string): Claim {
  const c = claim(sql, id);
  if (c.state !== "pending") throw new Rejected("ontology", `claim "${id}" is ${c.state} already`);
  return c;
}

/**
 * Writes a claim as a fact. Not if what is known of the same thing changed
 * after the claim was made: an old claim must not undo a newer fact. An event
 * takes its place among the facts by its time, and undoes none after it.
 */
export function confirmClaim(sql: Sql, tx: Tx, id: string, source: string | null, by: string | null): string[] {
  const c = pending(sql, id);
  if (event(sql, c.predicate) !== null) {
    const factIds = recordEvent(sql, tx, c, source);
    decide(sql, tx, c, "confirmed", by, factIds);
    return factIds;
  }
  if (changedSince(sql, c, c.tx)) {
    throw new Rejected("ontology", `"${c.predicate}" of "${c.subject}" was changed after claim "${id}" was made`);
  }
  const factId = assertFact(sql, tx, c, source);
  decide(sql, tx, c, "confirmed", by, [factId]);
  return [factId];
}

export function rejectClaim(sql: Sql, tx: Tx, id: string, by: string | null): void {
  decide(sql, tx, pending(sql, id), "rejected", by, []);
}

export function claims(sql: Sql, q: ClaimQuery): Claim[] {
  let where = "state = ?";
  const args: SqlValue[] = [q.state ?? "pending"];
  if (q.subject !== undefined) {
    where += " AND subject IN (SELECT value FROM json_each(?))";
    args.push(JSON.stringify(idsOf(sql, q.subject)));
  }
  if (q.predicate !== undefined) {
    where += " AND predicate = ?";
    args.push(q.predicate);
  }
  if (q.waitsFor !== undefined) {
    where += " AND waits_for = ?";
    args.push(q.waitsFor);
  }
  return sql.all<Row>(`SELECT * FROM claims WHERE ${where} ORDER BY rowid LIMIT ?`, ...args, q.limit ?? 1000).map(toClaim);
}

/** How many wait for a person. */
export const countReview = (sql: Sql): number => sql.all<{ n: number }>("SELECT count(*) AS n FROM claims WHERE state = 'pending' AND waits_for = 'review'")[0].n;

/** The claims an action made, or decided. */
export function claimsOf(sql: Sql, source: string): Claim[] {
  return sql.all<Row>("SELECT * FROM claims WHERE source = ? OR decided_by = ? ORDER BY rowid", source, source).map(toClaim);
}
