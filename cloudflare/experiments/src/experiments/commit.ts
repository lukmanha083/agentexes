import { type Experiment, noise, one, whole } from "../experiment";
import pending from "./writes-pending.json";
import writes from "./writes.json";

/** One operation of a store (`ravm_core::store::Store`), as the example
 *  `writes` of `ravm-core` printed it: a key in hexadecimal, and of a
 *  value its length. */
type Operation =
  | ["get", string, string]
  | ["put", string, string, number]
  | ["delete", string, string]
  | ["delete_range", string, string, string | null]
  | ["next", string, string]
  | ["prev", string, string | null]
  | ["commit"];

interface Trace {
  before: Operation[];
  measured: Operation[];
}

/** The operations as the shard asks them of its store, and as they reach
 *  the store below one that keeps the open transaction in memory
 *  (`ravm_core::pending`, `writes -- pending`). */
const THROUGH: Record<string, Record<string, Trace>> = {
  "the shard": writes as unknown as Record<string, Trace>,
  pending: pending as unknown as Record<string, Trace>,
};

function key(hex: string): Uint8Array {
  const bytes = new Uint8Array(hex.length / 2);
  for (let at = 0; at < bytes.length; at += 1) {
    bytes[at] = Number.parseInt(hex.slice(2 * at, 2 * at + 2), 16);
  }
  return bytes;
}

/** What the operations of a trace did to the database. */
class Count {
  operations = 0;
  rows_written = 0;
  rows_read = 0;
  value_bytes = 0;
  commits = 0;
  sync_ms: number[] = [];
}

/** Does `operations` as the store of `ravm-host` does them in its SQLite
 *  file (`sqlite.rs`): the same tables and the same statements. A commit
 *  is the wait until what was written is durable. The values are bytes
 *  of `values` from `shift` on: with another `shift` a row that is put
 *  again is given other bytes, as a turn gives its actor another state. */
async function replay(
  state: DurableObjectState,
  operations: Operation[],
  values: Uint8Array,
  shift = 0,
): Promise<Count> {
  const sql = state.storage.sql;
  const count = new Count();
  const exec = (text: string, ...bound: (Uint8Array | null)[]) => {
    const cursor = sql.exec(text, ...bound);
    cursor.toArray();
    count.rows_written += cursor.rowsWritten;
    count.rows_read += cursor.rowsRead;
  };
  for (const operation of operations) {
    if (operation[0] === "commit") {
      const before = Date.now();
      await state.storage.sync();
      count.sync_ms.push(Date.now() - before);
      count.commits += 1;
      continue;
    }
    count.operations += 1;
    const table = `"t_${operation[1]}"`;
    switch (operation[0]) {
      case "get":
        exec(`SELECT k, v FROM ${table} WHERE k = ?1`, key(operation[2]));
        break;
      case "put":
        count.value_bytes += operation[3];
        exec(
          `INSERT INTO ${table} (k, v) VALUES (?1, ?2) ON CONFLICT (k) DO UPDATE SET v = excluded.v`,
          key(operation[2]),
          values.subarray(shift, shift + operation[3]),
        );
        break;
      case "delete":
        exec(`DELETE FROM ${table} WHERE k = ?1`, key(operation[2]));
        break;
      case "delete_range":
        if (operation[3] === null) exec(`DELETE FROM ${table} WHERE k >= ?1`, key(operation[2]));
        else exec(`DELETE FROM ${table} WHERE k >= ?1 AND k < ?2`, key(operation[2]), key(operation[3]));
        break;
      case "next":
        exec(`SELECT k, v FROM ${table} WHERE k >= ?1 ORDER BY k LIMIT 1`, key(operation[2]));
        break;
      case "prev":
        if (operation[2] === null) exec(`SELECT k, v FROM ${table} ORDER BY k DESC LIMIT 1`);
        else exec(`SELECT k, v FROM ${table} WHERE k < ?1 ORDER BY k DESC LIMIT 1`, key(operation[2]));
        break;
    }
  }
  return count;
}

/** Facts 11 and what a commit takes: the operations a shard asked of its
 *  store for one of the workloads of persistence, done again here. What
 *  comes before the part that is measured is only replayed. With `times`
 *  the measured part is done that often, one after another, which is right
 *  for a turn (the same rows are written again) and not for the others. */
export const commit: Experiment = {
  fact: 11,
  about: "The rows a shard writes and reads for a workload of persistence, replayed on the object's database",
  async run(state, params) {
    const through = one(params, "through", Object.keys(THROUGH));
    const traces = THROUGH[through]!;
    const name = one(params, "trace", Object.keys(traces));
    const times = whole(params, "times", 1, 1_000);
    const trace = traces[name]!;
    const all = [...trace.before, ...trace.measured];
    const largest = Math.max(0, ...all.map((operation) => (operation[0] === "put" ? operation[3] : 0)));
    // Each time the measured part is done, its values are others: a row
    // that is put with the bytes it has leaves nothing to make durable.
    const values = noise(largest + times);

    // Every table is there before the first operation: the store makes a
    // table when it is first written to, which is not what is measured.
    const tables = new Set(all.flatMap((operation) => (operation[0] === "commit" ? [] : [operation[1]])));
    for (const table of tables) {
      state.storage.sql.exec(
        `CREATE TABLE "t_${table}" (k BLOB PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID`,
      );
    }
    await replay(state, trace.before, values);
    await state.storage.sync();

    const first = await replay(state, trace.measured, values, 1);
    const sync = [...first.sync_ms];
    for (let again = 1; again < times; again += 1) {
      sync.push(...(await replay(state, trace.measured, values, again + 1)).sync_ms);
    }
    sync.sort((a, b) => a - b);

    return {
      through,
      trace: name,
      times,
      operations_each: first.operations,
      rows_written_each: first.rows_written,
      rows_read_each: first.rows_read,
      value_bytes_each: first.value_bytes,
      commits_each: first.commits,
      commits: sync.length,
      sync_ms_total: sync.reduce((sum, ms) => sum + ms, 0),
      sync_ms_least: sync[0] ?? null,
      sync_ms_median: sync[Math.floor(sync.length / 2)] ?? null,
      sync_ms_most: sync[sync.length - 1] ?? null,
      database_bytes: state.storage.sql.databaseSize,
    };
  },
};
