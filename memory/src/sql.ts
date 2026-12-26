// The store of a shard, as the prototype sees it: SQL, and a transaction that
// is all written or not at all. On Cloudflare this is the SQLite of a Durable
// Object; on RAVM it would be the stored tables of a shard, and a turn.

export type SqlValue = string | number | null | ArrayBuffer;

export interface Sql {
  /** It shows what one actor may read, not all there is: see view.ts. */
  limited?: true;
  all<T>(query: string, ...args: SqlValue[]): T[];
  run(query: string, ...args: SqlValue[]): void;
}

/** A transaction of the shard. `id` is the count that takes the place of a clock. */
export interface Tx {
  id: number;
  at: number;
  seq: number;
  /** The lifecycles it wrote to, checked when all of it is written. */
  touched: Map<string, { subject: string; predicate: string }>;
}

/** The end of an interval that is still open, in valid time or in transaction time. */
export const END = Number.MAX_SAFE_INTEGER;

/** A request that breaks a rule. Its transaction is rolled back whole. */
export class Rejected extends Error {
  constructor(
    public code: "ontology" | "request",
    message: string,
  ) {
    super(`${code}: ${message}`);
  }
}

export function isTime(v: unknown): v is number {
  return Number.isSafeInteger(v) && (v as number) >= 0;
}

/** A value as stored and compared: JSON with the keys of objects in order. */
export function canonical(value: unknown): string {
  return JSON.stringify(value, (_, v: unknown) =>
    v !== null && typeof v === "object" && !Array.isArray(v)
      ? Object.fromEntries(Object.entries(v).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)))
      : v,
  );
}

export function head(sql: Sql): number {
  return sql.all<{ tx: number }>("SELECT ifnull(max(tx), 0) AS tx FROM txs")[0].tx;
}

export function begin(sql: Sql, kind: string, at: number): Tx {
  const tx: Tx = { id: head(sql) + 1, at, seq: 0, touched: new Map() };
  sql.run("INSERT INTO txs (tx, at, kind) VALUES (?, ?, ?)", tx.id, at, kind);
  return tx;
}
