/** The tables, by the numbers the module gives them (`Table` of
 *  `timeseries-core`). */
const TABLES = ["t_block", "t_open", "t_summary", "t_meta"];

/** A key is 63 bits, more than a number holds, and a bound number is a
 *  float: so it is put together in the statement, from two halves. */
const key = (high: number, low: number) => `(CAST(?${high} AS INTEGER) << 32 | CAST(?${low} AS INTEGER))`;
const BETWEEN = `key BETWEEN ${key(1, 2)} AND ${key(3, 4)}`;

const each = (statement: (table: string) => string) => TABLES.map(statement);
const PUT = each((t) => `INSERT INTO ${t} VALUES (${key(1, 2)}, ?3) ON CONFLICT (key) DO UPDATE SET value = excluded.value`);
const DELETE = each((t) => `DELETE FROM ${t} WHERE ${BETWEEN}`);
const SCAN = each((t) => `SELECT key >> 32, key & 4294967295, value FROM ${t} WHERE ${BETWEEN} ORDER BY key`);

type Row = [high: number, low: number, value: ArrayBuffer];

/** The rows of a database in the SQLite of a Durable Object: what the
 *  module imports. No import throws into the module: a failure is told by
 *  its result, and kept in `failed`. */
export class Store {
  failed: unknown = null;
  /** The rows the object counted, which is what is billed. */
  rows_written = 0;
  rows_read = 0;

  #cursor: SqlStorageCursor<Record<string, SqlStorageValue>> | null = null;
  #rows: Iterator<Row> | null = null;
  #row: Row | null = null;

  constructor(
    readonly sql: SqlStorage,
    /** The memory of the module, read again at every import: it is
     *  another buffer once it has grown. */
    readonly memory: () => ArrayBuffer,
  ) {
    for (const table of TABLES) sql.exec(`CREATE TABLE IF NOT EXISTS ${table} (key INTEGER PRIMARY KEY, value BLOB NOT NULL)`);
  }

  #try(work: () => number): number {
    try {
      return work();
    } catch (error) {
      this.failed ??= error;
      return -1;
    }
  }

  #write(statement: string, ...bound: (number | Uint8Array)[]): number {
    const { rowsWritten } = this.sql.exec(statement, ...bound);
    this.rows_written += rowsWritten;
    return rowsWritten;
  }

  /** Ends a scan, also one the module left before its last row. */
  #end(): void {
    this.rows_read += this.#cursor?.rowsRead ?? 0;
    this.#cursor = this.#rows = this.#row = null;
  }

  /** An `u32` of the module arrives as a signed number. */
  imports(): Record<string, (...given: number[]) => number | void> {
    return {
      put: (table, high, low, at, length) =>
        this.#try(() => {
          const value = new Uint8Array(this.memory(), at! >>> 0, length! >>> 0);
          this.#write(PUT[table!]!, high! >>> 0, low! >>> 0, value);
          return 0;
        }),
      delete: (table, ...keys) => this.#try(() => this.#write(DELETE[table!]!, ...keys.map((half) => half >>> 0))),
      scan: (table, ...keys) =>
        this.#try(() => {
          this.#end();
          this.#cursor = this.sql.exec(SCAN[table!]!, ...keys.map((half) => half >>> 0));
          this.#rows = this.#cursor.raw<Row>();
          return 0;
        }),
      next: () =>
        this.#try(() => {
          this.#row = this.#rows?.next().value ?? null;
          if (this.#row === null) this.#end();
          return this.#row === null ? 0 : 1;
        }),
      high: () => this.#row?.[0] ?? 0,
      low: () => this.#row?.[1] ?? 0,
      length: () => this.#row?.[2].byteLength ?? 0,
      take: (at) => {
        if (this.#row !== null) new Uint8Array(this.memory()).set(new Uint8Array(this.#row[2]), at! >>> 0);
      },
    };
  }
}
