import { type Experiment, noise, whole } from "../experiment";

/** What one transaction takes (contract 06 §6): `rows` rows of `bytes`
 *  bytes written in one transaction, and how long the object then waits
 *  until they are durable. A transaction that is refused, or an object
 *  that is ended for what it used, is the answer of the request. */
export const bulk: Experiment = {
  fact: null,
  about: "Many rows written in one transaction of the object's database",
  async run(state, params) {
    const rows = whole(params, "rows", 10_000, 10_000_000);
    const bytes = whole(params, "bytes", 100, 2 * 1024 * 1024);
    const sql = state.storage.sql;
    sql.exec("CREATE TABLE probe (k INTEGER PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID");
    const value = noise(bytes);

    let written = 0;
    state.storage.transactionSync(() => {
      for (let key = 0; key < rows; key += 1) {
        written += sql.exec("INSERT INTO probe (k, v) VALUES (?, ?)", key, value).rowsWritten;
      }
    });
    const before = Date.now();
    await state.storage.sync();
    const sync = Date.now() - before;

    return {
      rows,
      bytes_each: bytes,
      bytes_in_all: rows * bytes,
      rows_written: written,
      rows_there: sql.exec<{ n: number }>("SELECT count(*) AS n FROM probe").one().n,
      database_bytes: sql.databaseSize,
      clock_ms_over_the_sync: sync,
    };
  },
};
