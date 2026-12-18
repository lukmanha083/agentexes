import { type Experiment, whole } from "../experiment";

/** The proof that the frame works: rows are written to the object's SQLite
 *  database and read again. It also shows what an experiment can measure
 *  from inside an object: what the database counts of rows, and the clock. */
export const row: Experiment = {
  fact: null,
  about: "A Durable Object writes rows to its SQLite database and reads them again",
  async run(state, params) {
    const rows = whole(params, "rows", 100, 10_000);
    const bytes = whole(params, "bytes", 100, 65_536);
    const sql = state.storage.sql;
    sql.exec("CREATE TABLE probe (key INTEGER PRIMARY KEY, value BLOB NOT NULL) WITHOUT ROWID");

    const value = new Uint8Array(bytes);
    crypto.getRandomValues(value);

    let written = 0;
    let read = 0;
    let same = true;
    const began = Date.now();
    for (let key = 0; key < rows; key += 1) {
      value[0] = key & 0xff;
      const put = sql.exec("INSERT INTO probe (key, value) VALUES (?, ?)", key, value);
      written += put.rowsWritten;
      const got = sql.exec<{ value: ArrayBuffer }>("SELECT value FROM probe WHERE key = ?", key);
      const stored = new Uint8Array(got.one().value);
      read += got.rowsRead;
      same &&= stored.length === bytes && stored.every((byte, at) => byte === value[at]);
    }
    // The clock of an object stands still until it waits for something
    // outside: this is expected to be 0 however long the loop took.
    const inside = Date.now() - began;

    const before = Date.now();
    await state.storage.sync();
    const sync = Date.now() - before;

    return {
      rows,
      bytes_each: bytes,
      read_back_the_same: same,
      rows_written: written,
      rows_read: read,
      database_bytes: sql.databaseSize,
      clock_ms_over_the_writes: inside,
      clock_ms_over_the_sync: sync,
    };
  },
};
