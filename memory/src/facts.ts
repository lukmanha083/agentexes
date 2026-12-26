import { checkValue, hasLifecycle, idsOf, lifetime, predicate, setLifetime, transitions, type Lifetime, type Predicate } from "./ontology";
import { toIndex } from "./search";
import { canonical, END, Rejected, type Sql, type SqlValue, type Tx } from "./sql";

export interface FactInput {
  subject: string;
  predicate: string;
  value: unknown;
  /** When the fact begins to hold. Default: the time of the transaction. */
  validFrom?: number;
  /** When it ceases to hold. Default: it holds on. */
  validTo?: number | null;
}

export interface RetractInput {
  subject: string;
  predicate: string;
  /** Without a value, every value of the predicate is retracted. */
  value?: unknown;
  /** Default: from the time of the transaction on, not from the beginning. */
  validFrom?: number;
  validTo?: number | null;
}

export interface Fact {
  factId: string;
  subject: string;
  predicate: string;
  value: unknown;
  validFrom: number;
  validTo: number | null;
  txFrom: number;
  txTo: number | null;
  source: string | null;
}

export interface Query {
  subject?: string;
  predicate?: string;
  value?: unknown;
  /** The valid time asked about. Default: now. */
  validAt?: number;
  /** What was believed as of this transaction. Default: the latest. */
  asOfTx?: number;
  /** The most rows to return. Default: 1000. */
  limit?: number;
}

export interface Row {
  row: number;
  fact_id: string;
  subject: string;
  predicate: string;
  value: string;
  valid_from: number;
  valid_to: number;
  tx_from: number;
  tx_to: number;
  source: string | null;
}

export const COLUMNS = "row, fact_id, subject, predicate, value, valid_from, valid_to, tx_from, tx_to, source";

export function toFact(r: Row): Fact {
  return {
    factId: r.fact_id,
    subject: r.subject,
    predicate: r.predicate,
    value: JSON.parse(r.value),
    validFrom: r.valid_from,
    validTo: r.valid_to === END ? null : r.valid_to,
    txFrom: r.tx_from,
    txTo: r.tx_to === END ? null : r.tx_to,
    source: r.source,
  };
}

function interval(tx: Tx, from: number | undefined, to: number | null | undefined): [number, number] {
  const validFrom = from ?? tx.at;
  const validTo = to ?? END;
  if (validFrom >= validTo) {
    throw new Rejected("request", "validFrom and validTo are whole milliseconds, validFrom the earlier");
  }
  return [validFrom, validTo];
}

function insert(sql: Sql, r: Omit<Row, "row">): void {
  sql.run(
    `INSERT INTO facts (fact_id, subject, predicate, value, valid_from, valid_to, tx_from, tx_to, source)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`,
    r.fact_id,
    r.subject,
    r.predicate,
    r.value,
    r.valid_from,
    r.valid_to,
    r.tx_from,
    r.tx_to,
    r.source,
  );
}

// `tx_to = ${END}` is written into the queries, not bound, so that SQLite
// can take the index over what is believed now of one value.
const NOW = `tx_to = ${END}`;

/** The rows believed now for a subject and predicate, by valid time. */
function believed(sql: Sql, subject: string, predicateName: string): Row[] {
  return sql.all<Row>(
    `SELECT ${COLUMNS} FROM facts WHERE subject = ? AND predicate = ? AND ${NOW} ORDER BY valid_from`,
    subject,
    predicateName,
  );
}

/**
 * The rows believed now that overlap [from, to), of one value or of any.
 *
 * `disjoint` says the rows asked about never overlap each other: those of a
 * predicate of cardinality one, or of one value. Then the rows that overlap
 * are those that begin inside the interval and the one that began last
 * before it, which the index finds without reading the history.
 */
function overlapping(
  sql: Sql,
  subject: string,
  predicateName: string,
  from: number,
  to: number,
  value: string | null,
  disjoint: boolean,
): Row[] {
  // Asked of one value, SQLite must be told the index: left to itself it
  // walks every value of the predicate.
  const facts = value === null ? "facts" : "facts INDEXED BY facts_now_value";
  const where = `subject = ? AND predicate = ? AND ${NOW}${value === null ? "" : " AND value = ?"}`;
  const args: SqlValue[] = value === null ? [subject, predicateName] : [subject, predicateName, value];
  if (!disjoint) {
    return sql.all<Row>(
      `SELECT ${COLUMNS} FROM ${facts} WHERE ${where} AND valid_from < ? AND valid_to > ? ORDER BY valid_from`,
      ...args,
      to,
      from,
    );
  }
  const before = sql.all<Row>(
    `SELECT ${COLUMNS} FROM ${facts} WHERE ${where} AND valid_from < ? ORDER BY valid_from DESC LIMIT 1`,
    ...args,
    from,
  );
  const inside = sql.all<Row>(
    `SELECT ${COLUMNS} FROM ${facts} WHERE ${where} AND valid_from >= ? AND valid_from < ? ORDER BY valid_from`,
    ...args,
    from,
    to,
  );
  return [...before.filter((r) => r.valid_to > from), ...inside];
}

/**
 * Ends the belief in `rows` over [from, to). A row is not changed: it is
 * closed in transaction time, and what of it lies outside the interval is
 * written again as a row of this transaction.
 */
function supersede(sql: Sql, tx: Tx, rows: Row[], from: number, to: number): void {
  for (const r of rows) {
    sql.run("UPDATE facts SET tx_to = ? WHERE row = ?", tx.id, r.row);
    if (r.valid_from < from) insert(sql, { ...r, valid_to: from, tx_from: tx.id, tx_to: END });
    if (r.valid_to > to) insert(sql, { ...r, valid_from: to, tx_from: tx.id, tx_to: END });
  }
}

/** A fact lies within the lifetime of what it is about. */
function within(e: Lifetime, from: number, to: number): void {
  if (from < e.valid_from || to > e.valid_to) {
    const until = e.valid_to === END ? "on" : `until ${e.valid_to}`;
    throw new Rejected("ontology", `entity "${e.id}" exists from ${e.valid_from} ${until}; the fact lies outside that`);
  }
}

export function touch(sql: Sql, tx: Tx, subject: string, predicateName: string): void {
  if (hasLifecycle(sql, predicateName)) tx.touched.set(JSON.stringify([subject, predicateName]), { subject, predicate: predicateName });
}

/**
 * The check of the lifecycles a transaction wrote to, made when all of it
 * is written, so that a chain may be built by several operations.
 *
 * The states, read in valid time, must each follow the one before by a
 * transition, the first from none. An entity may be without a state before
 * its first; once it has one it is never without while it exists: a state
 * is left only by entering another. The past may be rewritten, if what
 * results passes this.
 */
export function checkLifecycles(sql: Sql, tx: Tx): void {
  for (const { subject, predicate: predicateName } of tx.touched.values()) {
    const entity = lifetime(sql, subject);
    if (entity === null) continue;
    const allowed = transitions(sql, predicateName);
    const gap = (from: number, until: string) =>
      new Rejected("ontology", `"${predicateName}" of "${subject}" would have no state from ${from} ${until}`);
    let state = "null";
    let end: number | null = null;
    for (const r of believed(sql, subject, predicateName)) {
      if (end !== null && r.valid_from !== end) throw gap(end, `until ${r.valid_from}`);
      if (r.value !== state && !allowed.has(`${state}\n${r.value}`)) {
        throw new Rejected("ontology", `"${predicateName}" of "${subject}" cannot go from ${state} to ${r.value}`);
      }
      state = r.value;
      end = r.valid_to;
    }
    if (end !== null && end < entity.valid_to) throw gap(end, "on");
  }
}

/** Marks every subject of a predicate for the check of its lifecycle. */
export function touchAll(sql: Sql, tx: Tx, predicateName: string): void {
  for (const { subject } of sql.all<{ subject: string }>(
    `SELECT DISTINCT subject FROM facts WHERE predicate = ? AND ${NOW}`,
    predicateName,
  )) {
    touch(sql, tx, subject, predicateName);
  }
}

/** The checks of the ontology on a fact by itself. Returns what is to be written. */
export function checkFact(sql: Sql, tx: Tx, f: FactInput): { p: Predicate; value: string; from: number; to: number } {
  const p = predicate(sql, f.predicate);
  const subject = lifetime(sql, f.subject);
  if (subject === null) throw new Rejected("ontology", `entity "${f.subject}" does not exist`);
  if (subject.type !== p.domain) {
    throw new Rejected("ontology", `"${p.name}" is said of a ${p.domain}; "${f.subject}" is a ${subject.type}`);
  }
  const value = checkValue(sql, p, f.value);
  const [from, to] = interval(tx, f.validFrom, f.validTo);
  within(subject, from, to);
  if (p.kind === "ref") within(lifetime(sql, f.value as string)!, from, to);
  return { p, value, from, to };
}

/**
 * Writes a fact, after the checks of the ontology. Returns the id of the fact.
 * `mark` writes it from its time on even where it holds already, so that a
 * change learned later, of a time before, ends where this begins.
 */
export function assertFact(sql: Sql, tx: Tx, f: FactInput, source: string | null, mark = false): string {
  const { p, value, from, to } = checkFact(sql, tx, f);

  // A predicate of cardinality one has one value at a time, so a new value
  // displaces any other. Of cardinality many, only the same value again.
  const rivals = overlapping(sql, f.subject, p.name, from, to, p.cardinality === "one" ? null : value, true);

  // Said already: nothing to write.
  const same = rivals.find((r) => r.value === value && r.valid_from <= from && r.valid_to >= to);
  if (same !== undefined && (!mark || p.cardinality === "many" || same.valid_from === from)) return same.fact_id;

  supersede(sql, tx, rivals, from, to);
  const factId = `f${tx.id}.${tx.seq++}`;
  insert(sql, {
    fact_id: factId,
    subject: f.subject,
    predicate: p.name,
    value,
    valid_from: from,
    valid_to: to,
    tx_from: tx.id,
    tx_to: END,
    source,
  });
  touch(sql, tx, f.subject, p.name);
  if (p.search === 1) {
    // The keyword index is written with the fact. The vector index is
    // outside the shard and is told later, from the outbox.
    sql.run("INSERT INTO fact_text (text, fact_id) VALUES (?, ?)", f.value as string, factId);
    toIndex(sql, factId, f.value as string);
  }
  return factId;
}

/**
 * Whether what was believed of a fact, over its interval, was changed after a
 * transaction: another value written, or this one retracted. Of a predicate
 * of cardinality many only the same value counts. A fact that is believed
 * now as it is said was not changed.
 */
export function changedSince(sql: Sql, f: FactInput & { validFrom: number }, tx: number): boolean {
  const { cardinality } = predicate(sql, f.predicate);
  const value = canonical(f.value);
  const to = f.validTo ?? END;
  const rows = sql.all<Row>(
    `SELECT ${COLUMNS} FROM facts WHERE subject = ? AND predicate = ? AND valid_from < ? AND valid_to > ?`,
    f.subject,
    f.predicate,
    to,
    f.validFrom,
  );
  if (rows.some((r) => r.value === value && r.tx_to === END && r.valid_from <= f.validFrom && r.valid_to >= to)) return false;
  return rows.some(
    (r) => (cardinality === "one" || r.value === value) && (r.tx_from > tx || (r.tx_to > tx && r.tx_to < END)),
  );
}

/** Ends the belief in a fact over an interval. Returns how many rows it touched. */
export function retractFact(sql: Sql, tx: Tx, f: RetractInput): number {
  const p = predicate(sql, f.predicate);
  const [from, to] = interval(tx, f.validFrom, f.validTo);
  const value = f.value === undefined ? null : canonical(f.value);
  const rows = overlapping(sql, f.subject, p.name, from, to, value, p.cardinality === "one" || value !== null);
  supersede(sql, tx, rows, from, to);
  touch(sql, tx, f.subject, p.name);
  return rows.length;
}

/**
 * Ends an entity at a valid time. Its own facts end with it. It is not
 * retired while another entity still refers to it after that time. Nothing
 * is deleted: what was believed before can still be read as of then.
 * `referred`: also if another does, as when it is retired for all spaces.
 */
export function retireEntity(sql: Sql, tx: Tx, id: string, at: number | undefined, referred = false): void {
  const e = lifetime(sql, id);
  if (e === null) throw new Rejected("ontology", `entity "${id}" does not exist`);
  const when = at ?? tx.at;
  if (when <= e.valid_from) {
    throw new Rejected("ontology", `entity "${id}" exists only from ${e.valid_from}; it cannot be retired at ${when}`);
  }
  if (when >= e.valid_to) return; // retired already

  const referrer = referred ? undefined : sql.all<{ subject: string; predicate: string }>(
    `SELECT f.subject, f.predicate FROM facts f JOIN predicates p ON p.name = f.predicate
     WHERE p.kind = 'ref' AND f.value = ? AND f.subject <> ? AND f.${NOW} AND f.valid_to > ? LIMIT 1`,
    canonical(id),
    id,
    when,
  )[0];
  if (referrer !== undefined) {
    throw new Rejected(
      "ontology",
      `entity "${id}" is still referred to after ${when}, by "${referrer.predicate}" of "${referrer.subject}"`,
    );
  }

  const own = sql.all<Row>(`SELECT ${COLUMNS} FROM facts WHERE subject = ? AND ${NOW} AND valid_to > ?`, id, when);
  supersede(sql, tx, own, when, END);
  setLifetime(sql, tx, e, e.valid_from, when);
}

/** Whether a value is believed now of a subject at a valid time. */
export function believedAt(sql: Sql, subject: string, predicateName: string, value: string, at: number): boolean {
  return overlapping(sql, subject, predicateName, at, at + 1, value, true).length > 0;
}

/** When a predicate of cardinality one next changes after a time, as believed now. */
export function nextChange(sql: Sql, subject: string, predicateName: string, after: number): number | null {
  if (predicate(sql, predicateName).cardinality === "many") return null;
  return sql.all<{ at: number | null }>(
    `SELECT min(valid_from) AS at FROM facts WHERE subject = ? AND predicate = ? AND ${NOW} AND valid_from > ?`,
    subject,
    predicateName,
    after,
  )[0].at;
}

/** What held at a valid time, as believed as of a transaction. */
export function recall(sql: Sql, q: Query, headTx: number, now: number): Fact[] {
  if (q.subject === undefined && q.predicate === undefined) {
    throw new Rejected("request", "a query names a subject or a predicate");
  }
  const asOf = q.asOfTx ?? headTx;
  const validAt = q.validAt ?? now;

  // The value of a predicate of cardinality one, as believed now: the row
  // that began last before the time asked. The gate asks this of every condition.
  if (q.subject !== undefined && q.predicate !== undefined && q.value === undefined && asOf >= headTx) {
    const one = sql.all("SELECT 1 FROM predicates WHERE name = ? AND cardinality = 'one'", q.predicate).length > 0;
    if (one) {
      return sql
        .all<Row>(
          `SELECT ${COLUMNS} FROM facts WHERE subject = ? AND predicate = ? AND ${NOW} AND valid_from <= ?
           ORDER BY valid_from DESC LIMIT 1`,
          q.subject,
          q.predicate,
          validAt,
        )
        .filter((r) => r.valid_to > validAt)
        .map(toFact);
    }
  }

  let where = "tx_from <= ? AND tx_to > ? AND valid_from <= ? AND valid_to > ?";
  const args: SqlValue[] = [asOf, asOf, validAt, validAt];
  if (q.subject !== undefined) {
    where += " AND subject = ?";
    args.push(q.subject);
  }
  if (q.predicate !== undefined) {
    where += " AND predicate = ?";
    args.push(q.predicate);
  }
  if (q.value !== undefined) {
    where += " AND value = ?";
    args.push(canonical(q.value));
  }
  return sql
    .all<Row>(
      `SELECT ${COLUMNS} FROM facts WHERE ${where} ORDER BY subject, predicate, valid_from, row LIMIT ?`,
      ...args,
      q.limit ?? 1000,
    )
    .map(toFact);
}

/** The rows ever written for a subject and predicate, in the order written, also under an id it had before. */
export function history(sql: Sql, subject: string, predicateName: string, limit = 1000): Fact[] {
  return sql
    .all<Row>(
      `SELECT ${COLUMNS} FROM facts WHERE subject IN (SELECT value FROM json_each(?)) AND predicate = ? ORDER BY tx_from, valid_from, row LIMIT ?`,
      JSON.stringify(idsOf(sql, subject)),
      predicateName,
      limit,
    )
    .map(toFact);
}

/** The facts a source wrote, each as first written: not what later corrections left of them. */
export function factsOf(sql: Sql, source: string): Fact[] {
  return sql
    .all<Row>(
      `SELECT ${COLUMNS} FROM facts WHERE source = ?
       AND row IN (SELECT min(row) FROM facts WHERE source = ? GROUP BY fact_id) ORDER BY row`,
      source,
      source,
    )
    .map(toFact);
}

/**
 * Of the facts named, those that hold at a valid time as believed as of a
 * transaction. This is the check of what a search returns: an index may
 * name a fact that was corrected since, or one it should not know.
 */
export function factsById(sql: Sql, ids: string[], asOf: number, validAt: number): Fact[] {
  const found: Fact[] = [];
  for (let i = 0; i < ids.length; i += 50) {
    const chunk = ids.slice(i, i + 50);
    found.push(
      ...sql
        .all<Row>(
          `SELECT ${COLUMNS} FROM facts WHERE fact_id IN (${chunk.map(() => "?").join(", ")})
           AND tx_from <= ? AND tx_to > ? AND valid_from <= ? AND valid_to > ?`,
          ...chunk,
          asOf,
          asOf,
          validAt,
          validAt,
        )
        .map(toFact),
    );
  }
  return found;
}

/** The entities one hop from an entity: those it refers to, and those that refer to it. */
export function neighbours(sql: Sql, id: string, asOf: number, validAt: number, limit: number): string[] {
  const held = "f.tx_from <= ? AND f.tx_to > ? AND f.valid_from <= ? AND f.valid_to > ?";
  const out = sql.all<{ id: string }>(
    `SELECT f.value AS id FROM facts f JOIN predicates p ON p.name = f.predicate
     WHERE p.kind = 'ref' AND f.subject = ? AND ${held} LIMIT ?`,
    id,
    asOf,
    asOf,
    validAt,
    validAt,
    limit,
  );
  const back = sql.all<{ id: string }>(
    `SELECT f.subject AS id FROM predicates p JOIN facts f ON f.predicate = p.name
     WHERE p.kind = 'ref' AND f.value = ? AND ${held} LIMIT ?`,
    canonical(id),
    asOf,
    asOf,
    validAt,
    validAt,
    limit,
  );
  return [...new Set([...out.map((r) => JSON.parse(r.id) as string), ...back.map((r) => r.id)])].slice(0, limit);
}
