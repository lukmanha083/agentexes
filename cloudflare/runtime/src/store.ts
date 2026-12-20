/** A read found no row (contract 07 §4.1). */
const NONE = -1n;
/** A read or a commit failed. */
const FAILED = -2n;

/** The tags of the writes of a commit (contract 07 §4.3). */
const PUT = 0x01;
const DELETE = 0x02;
const DELETE_RANGE = 0x03;
const DELETE_FROM = 0x04;

/** What can be the name of a table (contract 06 §2.1). A name is part of
 *  the text of a statement, so nothing else is let near one. */
const TABLE = /^[a-z0-9_]{1,32}$/;

const text = new TextDecoder("utf-8", { fatal: true });

type Row = { k: ArrayBuffer; v: ArrayBuffer };

/** The table that `name` names, if it is the name of one. */
function tableOf(name: Uint8Array): string | null {
  try {
    const table = text.decode(name);
    return TABLE.test(table) ? table : null;
  } catch {
    return null;
  }
}

/** One write of a transaction, as it is in the module's memory. */
type Write =
  | { tag: typeof PUT; table: string; key: Uint8Array; value: Uint8Array }
  | { tag: typeof DELETE; table: string; key: Uint8Array }
  | { tag: typeof DELETE_RANGE; table: string; from: Uint8Array; to: Uint8Array }
  | { tag: typeof DELETE_FROM; table: string; from: Uint8Array };

/** FNV-1a of 64 bits, carried on from `hash` over the length of `bytes`
 *  in eight bytes, little-endian, and over `bytes`. */
function digest(hash: bigint, bytes: Uint8Array): bigint {
  const length = new Uint8Array(8);
  new DataView(length.buffer).setBigUint64(0, BigInt(bytes.length), true);
  for (const part of [length, bytes]) {
    for (const byte of part) hash = BigInt.asUintN(64, (hash ^ BigInt(byte)) * 0x0000_0100_0000_01b3n);
  }
  return hash;
}

/** The writes of a commit, if `bytes` are the layout of contract 07 §4.3. */
function decode(bytes: Uint8Array): Write[] | null {
  let at = 0;
  /** `bytes` of a layout: a `uleb` length and that many bytes. */
  const part = (): Uint8Array | null => {
    let length = 0;
    for (let shift = 0; ; shift += 7) {
      const byte = bytes[at];
      // A length is at most 2³¹ − 1 (§2.1): five bytes of seven bits.
      if (byte === undefined || shift > 28) return null;
      at += 1;
      length += (byte & 0x7f) * 2 ** shift;
      if (byte < 0x80) break;
    }
    if (at + length > bytes.length) return null;
    at += length;
    return bytes.subarray(at - length, at);
  };
  const writes: Write[] = [];
  while (at < bytes.length) {
    const tag = bytes[at]!;
    at += 1;
    const name = part();
    const first = part();
    if (name === null || first === null) return null;
    const table = tableOf(name);
    if (table === null) return null;
    if (tag === PUT || tag === DELETE_RANGE) {
      const second = part();
      if (second === null) return null;
      writes.push(
        tag === PUT
          ? { tag, table, key: first, value: second }
          : { tag, table, from: first, to: second },
      );
    } else if (tag === DELETE) writes.push({ tag, table, key: first });
    else if (tag === DELETE_FROM) writes.push({ tag, table, from: first });
    else return null;
  }
  return writes;
}

/** What a test asks of a store, to hold a shard in a Durable Object
 *  against one elsewhere and to lose it where it chooses. */
export interface Probe {
  /** How many more writes and commits succeed: every one after them
   *  fails, as the fuse of the simulation's store does. With `cut`, the
   *  one that would fail is what `cut` is called at, and so is the
   *  moment after a commit, which counts as one more. */
  fuse: number | null;
  /** Ends the object. */
  cut: (() => void) | null;
  /** A digest of every transaction that was given, committed or not
   *  (FNV-1a of 64 bits over the length and the bytes of each). */
  given: bigint;
}

/** A new probe, which does nothing yet. */
export function probe(): Probe {
  return { fuse: null, cut: null, given: 0xcbf2_9ce4_8422_2325n };
}

/** The imports of the module (contract 07 §4) over the SQLite of a
 *  Durable Object: the tables of contract 06 §2.4, a key and a value
 *  each, with the statements of the SQLite file of `ravm-host`, so that
 *  both hold the same bytes for the same shard.
 *
 *  The module keeps the open transaction in its own memory, so the
 *  database is only read between two commits, and a commit is given
 *  whole, in one `transactionSync`. No import throws: what the database
 *  refuses is a failure the module is told of, and from then on every
 *  import fails (contract 07 §4.2, §6.4). */
export class Store {
  /** What the database said when it refused an operation: the object is
   *  no longer the shard's (specification §12.5), or the store is broken. */
  failed: string | null = null;
  /** The rows the database counted as written and read, which is what is
   *  billed. */
  rows_written = 0;
  rows_read = 0;
  /** How many transactions were committed, and how many reads were made. */
  commits = 0;
  reads = 0;
  /** For the tests of the adapter, and nothing else (`Probe`). */
  probe: Probe | null = null;
  /** Rows of the host's own, written in the transaction of the next
   *  commit and with it (contract 07 §6.3). */
  beside: (() => void) | null = null;

  /** The tables the database has. One that it has not has no row. */
  readonly #tables = new Set<string>();
  /** What the last read found, until the module takes it. */
  #found: Uint8Array[] = [];

  constructor(
    readonly storage: DurableObjectStorage,
    /** The memory of the module, read again at every import: it is
     *  another buffer once the memory has grown (contract 07 §2.1). */
    readonly memory: () => Uint8Array,
  ) {
    try {
      const names = storage.sql.exec<{ name: string }>(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 't\\_%' ESCAPE '\\'",
      );
      for (const { name } of names) this.#tables.add(name.slice(2));
    } catch (error) {
      this.#fail(error);
    }
  }

  #fail(error: unknown): bigint {
    this.failed ??= error instanceof Error ? error.message : String(error);
    return FAILED;
  }

  /** A statement over a table, with what the database counted for it. */
  #exec(statement: string, ...bound: Uint8Array[]): Row[] {
    const cursor = this.storage.sql.exec<Row>(statement, ...bound);
    const rows = cursor.toArray();
    this.rows_written += cursor.rowsWritten;
    this.rows_read += cursor.rowsRead;
    return rows;
  }

  /** One step of the probe's fuse. */
  #burn(): void {
    const probe = this.probe;
    if (probe === null || probe.fuse === null) return;
    if (probe.fuse === 0) {
      probe.cut?.();
      throw new Error("the fuse of a test has burnt");
    }
    probe.fuse -= 1;
  }

  /** One row of a search over `table`, kept for `take`. */
  #search(table: string | null, statement: (name: string) => string, bound: Uint8Array[]): bigint {
    if (this.failed !== null || table === null) return FAILED;
    this.reads += 1;
    if (!this.#tables.has(table)) return NONE;
    try {
      const row = this.#exec(statement(`"t_${table}"`), ...bound)[0];
      if (row === undefined) return NONE;
      this.#found = [new Uint8Array(row.k), new Uint8Array(row.v)];
      return (BigInt(row.k.byteLength) << 32n) | BigInt(row.v.byteLength);
    } catch (error) {
      return this.#fail(error);
    }
  }

  /** The functions the module imports from `ravm_host`. An address or a
   *  length arrives as a signed number, and is unsigned (§1.1). */
  imports(): Record<string, (...given: number[]) => number | bigint> {
    const bytes = (at: number, length: number) => this.memory().subarray(at >>> 0, (at >>> 0) + (length >>> 0));
    return {
      get: (table, table_len, key, key_len) => {
        const found = this.#search(
          tableOf(bytes(table, table_len)),
          (name) => `SELECT k, v FROM ${name} WHERE k = ?1`,
          [bytes(key, key_len)],
        );
        if (found < 0n) return found;
        // Of a `get` the value alone is taken.
        this.#found = this.#found.slice(1);
        return found & 0xffff_ffffn;
      },
      next: (table, table_len, from, from_len) =>
        this.#search(
          tableOf(bytes(table, table_len)),
          (name) => `SELECT k, v FROM ${name} WHERE k >= ?1 ORDER BY k LIMIT 1`,
          [bytes(from, from_len)],
        ),
      prev: (table, table_len, before, before_len, bounded) => {
        const named = tableOf(bytes(table, table_len));
        return bounded === 0
          ? this.#search(named, (name) => `SELECT k, v FROM ${name} ORDER BY k DESC LIMIT 1`, [])
          : this.#search(
              named,
              (name) => `SELECT k, v FROM ${name} WHERE k < ?1 ORDER BY k DESC LIMIT 1`,
              [bytes(before, before_len)],
            );
      },
      take: (at, length) => {
        const found = this.#found;
        this.#found = [];
        const into = bytes(at, length);
        const all = found.reduce((sum, part) => sum + part.length, 0);
        if (found.length === 0 || all !== length >>> 0 || into.length !== all) return -1;
        let to = 0;
        for (const part of found) {
          into.set(part, to);
          to += part.length;
        }
        return 0;
      },
      commit: (at, length) => {
        if (this.failed !== null) return Number(FAILED);
        const given = bytes(at, length);
        if (this.probe !== null) this.probe.given = digest(this.probe.given, given);
        const writes = decode(given);
        if (writes === null) return Number(this.#fail("a commit that is not the layout of the contract"));
        // A commit of nothing is a commit, and asks nothing of the
        // database (§4.3).
        const beside = this.beside;
        this.beside = null;
        try {
          if (writes.length === 0 && beside === null) this.#burn();
          else {
            this.storage.transactionSync(() => {
              for (const write of writes) {
                this.#burn();
                this.#write(write);
              }
              beside?.();
              this.#burn();
            });
          }
        } catch (error) {
          return Number(this.#fail(error));
        }
        this.commits += 1;
        // A test may end the object here, with the commit made and
        // nothing of it let out yet.
        if (this.probe?.cut) {
          try {
            this.#burn();
          } catch (error) {
            return Number(this.#fail(error));
          }
        }
        return 0;
      },
    };
  }

  /** One write, inside the transaction of its commit. */
  #write(write: Write): void {
    const name = `"t_${write.table}"`;
    if (write.tag === PUT) {
      if (!this.#tables.has(write.table)) {
        this.#exec(`CREATE TABLE IF NOT EXISTS ${name} (k BLOB PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID`);
        this.#tables.add(write.table);
      }
      this.#exec(
        `INSERT INTO ${name} (k, v) VALUES (?1, ?2) ON CONFLICT (k) DO UPDATE SET v = excluded.v`,
        write.key,
        write.value,
      );
      return;
    }
    // A table that is not there has no row to delete.
    if (!this.#tables.has(write.table)) return;
    if (write.tag === DELETE) this.#exec(`DELETE FROM ${name} WHERE k = ?1`, write.key);
    else if (write.tag === DELETE_RANGE) {
      this.#exec(`DELETE FROM ${name} WHERE k >= ?1 AND k < ?2`, write.from, write.to);
    } else this.#exec(`DELETE FROM ${name} WHERE k >= ?1`, write.from);
  }

  /** The tables of the store, in the order of their names. */
  tables(): string[] {
    return [...this.#tables].sort();
  }
}
