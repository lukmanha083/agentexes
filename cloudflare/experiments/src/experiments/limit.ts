import { type Experiment, type Measured, said, whole } from "../experiment";

/** The largest size from 1 to `most` that `fits`, and what the size after
 *  it is refused with. `fits` must hold for every size below a size that
 *  fits. */
function largest(most: number, fits: (size: number) => void): [number, string | null] {
  let [holds, refused, error] = [0, most + 1, null as string | null];
  const attempt = (size: number) => {
    try {
      fits(size);
      holds = size;
    } catch (thrown) {
      refused = size;
      error = said(thrown);
    }
  };
  attempt(most);
  while (holds + 1 < refused) attempt(holds + Math.floor((refused - holds) / 2));
  return [holds, error];
}

/** Fact 1: the largest value and the largest key a row of the object's
 *  database takes, as a blob and as text, and the largest value of the
 *  key-value interface. Each is searched for up to `most` bytes. */
export const limit: Experiment = {
  fact: 1,
  about: "The largest row of the object's SQLite database, and what a larger one is refused with",
  async run(state, params) {
    const most = whole(params, "most", 16 * 1024 * 1024, 64 * 1024 * 1024);
    const sql = state.storage.sql;
    sql.exec("CREATE TABLE probe (k BLOB PRIMARY KEY, v) WITHOUT ROWID");
    // Sizes are cut from one buffer: what is in a value does not matter.
    const bytes = new Uint8Array(most);
    const one = new Uint8Array([1]);
    const empty = () => sql.exec("DELETE FROM probe");
    const measured: Measured = { searched_up_to: most };

    const [blob, blob_error] = largest(most, (size) => {
      sql.exec("INSERT INTO probe (k, v) VALUES (?, ?)", one, bytes.subarray(0, size));
      empty();
    });
    measured.largest_blob_value = blob;
    measured.past_it_blob_value = blob_error;

    const [text, text_error] = largest(most, (size) => {
      sql.exec("INSERT INTO probe (k, v) VALUES (?, ?)", one, "a".repeat(size));
      empty();
    });
    measured.largest_text_value = text;
    measured.past_it_text_value = text_error;

    const [key, key_error] = largest(most, (size) => {
      sql.exec("INSERT INTO probe (k, v) VALUES (?, ?)", bytes.subarray(0, size), one);
      empty();
    });
    measured.largest_blob_key = key;
    measured.past_it_blob_key = key_error;

    // A row of two values, each as large as one may be.
    try {
      sql.exec("CREATE TABLE pair (k BLOB PRIMARY KEY, v, w) WITHOUT ROWID");
      sql.exec("INSERT INTO pair (k, v, w) VALUES (?, ?, ?)", one, bytes.subarray(0, blob), bytes.subarray(0, blob));
      measured.two_largest_values_in_one_row = "taken";
    } catch (thrown) {
      measured.two_largest_values_in_one_row = said(thrown);
    }

    // The key-value interface of the same storage. Its failures arrive
    // when the write is awaited, so this search waits at every size.
    let [holds, refused, kv_error] = [0, most + 1, null as string | null];
    let size = most;
    while (holds + 1 < refused) {
      try {
        // A copy: a part of a buffer is stored as the whole buffer.
        await state.storage.put("probe", bytes.slice(0, size));
        holds = size;
      } catch (thrown) {
        refused = size;
        kv_error = said(thrown);
      }
      size = holds + Math.floor((refused - holds) / 2);
    }
    measured.largest_kv_value = holds;
    measured.past_it_kv_value = kv_error;
    return measured;
  },
};
