// Checkpoints of a sandbox's file system.
//
// A sandbox stores its file system as the rows that differ from the base
// image: `inodes (ino, seq, data)` and `removed (ino)` (index.js). A
// checkpoint is a copy of those rows under a number; restoring one puts the
// copy back in their place. The copies are made inside SQLite, so a
// checkpoint costs no memory in the Worker, and its size is that of the
// difference from the image, not of the whole file system.
//
// There are two kinds. A caller makes a checkpoint and may name it; the
// sandbox makes automatic ones before a command, when the file system has
// changed since the last checkpoint and the last automatic one is old enough,
// and keeps only the newest few of those.
//
// A checkpoint can also leave the sandbox, as a backup in object storage
// (backups.js): `parts` writes its rows as byte sequences, and `importBegin`,
// `importPart` and `importEnd` make a checkpoint of such sequences again.
//
// Only files are kept: a sandbox has no process between two commands. The
// record of tool calls is not part of a checkpoint, and nothing a command did
// on another system is undone by restoring one.
//
// This file does no I/O of its own: it is given the database, so the tests
// run it under Node (worker/test/checkpoints.test.mjs).

// Checkpoints a caller may make in one sandbox; automatic ones are counted
// apart. Each is at most the size of the file system (32 MiB in the Worker);
// a Durable Object's database holds 10 GB.
export const MAX_CHECKPOINTS = 16;
// Characters in a checkpoint's name.
export const MAX_NAME = 100;
// Bytes in one part of a backup, about: a part is held in memory.
export const PART_BYTES = 8 << 20;

// The kinds of record in a part of a backup. All numbers are little-endian.
//   INODE:   u8 kind, u64 ino, u32 seq, u32 length, the bytes of the row
//   REMOVED: u8 kind, u64 ino
const INODE = 1;
const REMOVED = 2;

/// A refusal the caller can act on; `code` is one of `invalid_arguments`,
/// `no_checkpoint`, `too_many_checkpoints`, `image_changed`, and, from
/// backups, `no_backup`, `invalid_backup`, `not_available`.
export class CheckpointError extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

function checkId(id) {
  if (!Number.isSafeInteger(id) || id < 1) {
    throw new CheckpointError("invalid_arguments", '"id" must be the number of a checkpoint');
  }
}

export class Checkpoints {
  // `sql.exec(query, ...values)` returns the rows; `transaction(work)` runs
  // `work` so that either all of its changes are kept or none; `now()` is the
  // time in milliseconds.
  constructor({ sql, transaction, now }) {
    this.sql = sql;
    this.transaction = transaction;
    this.now = now;
    // AUTOINCREMENT: the number of a deleted checkpoint is not given again,
    // so a caller that kept an old number cannot restore something else.
    sql.exec(
      "CREATE TABLE IF NOT EXISTS checkpoints (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, created INTEGER NOT NULL, image TEXT NOT NULL, inodes INTEGER NOT NULL, bytes INTEGER NOT NULL, auto INTEGER NOT NULL DEFAULT 0, backup TEXT)",
    );
    // A database made before automatic checkpoints and backups.
    const columns = this.rows("PRAGMA table_info(checkpoints)").map((c) => c.name);
    if (!columns.includes("auto")) {
      sql.exec("ALTER TABLE checkpoints ADD COLUMN auto INTEGER NOT NULL DEFAULT 0");
    }
    if (!columns.includes("backup")) sql.exec("ALTER TABLE checkpoints ADD COLUMN backup TEXT");
    sql.exec(
      "CREATE TABLE IF NOT EXISTS checkpoint_inodes (id INTEGER, ino INTEGER, seq INTEGER, data BLOB, PRIMARY KEY (id, ino, seq))",
    );
    sql.exec(
      "CREATE TABLE IF NOT EXISTS checkpoint_removed (id INTEGER, ino INTEGER, PRIMARY KEY (id, ino))",
    );
    // `changed`: whether the file system differs from the last checkpoint
    // made or restored.
    sql.exec("CREATE TABLE IF NOT EXISTS checkpoint_state (key TEXT PRIMARY KEY, value INTEGER)");
    // The rows of a backup while its parts arrive.
    sql.exec(
      "CREATE TABLE IF NOT EXISTS import_inodes (ino INTEGER, seq INTEGER, data BLOB, PRIMARY KEY (ino, seq))",
    );
    sql.exec("CREATE TABLE IF NOT EXISTS import_removed (ino INTEGER PRIMARY KEY)");
  }

  rows(query, ...values) {
    return [...this.sql.exec(query, ...values)];
  }

  // What the caller sees of a checkpoint. `image` stays inside.
  record(row) {
    return {
      id: Number(row.id),
      name: row.name,
      created: Number(row.created),
      inodes: Number(row.inodes),
      bytes: Number(row.bytes),
      auto: Number(row.auto) !== 0,
      backup: row.backup ?? null,
    };
  }

  find(id) {
    checkId(id);
    const [row] = this.rows("SELECT * FROM checkpoints WHERE id = ?", id);
    if (!row) throw new CheckpointError("no_checkpoint", `there is no checkpoint ${id}`);
    return row;
  }

  // Every checkpoint, oldest first.
  list() {
    return this.rows("SELECT * FROM checkpoints ORDER BY id").map((row) => this.record(row));
  }

  // Records that a command changed the file system. To be called inside the
  // transaction that stores the change.
  touch() {
    this.setChanged(1);
  }

  setChanged(value) {
    this.sql.exec(
      "INSERT INTO checkpoint_state (key, value) VALUES ('changed', ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
      value,
    );
  }

  changed() {
    const [row] = this.rows("SELECT value FROM checkpoint_state WHERE key = 'changed'");
    return row !== undefined && Number(row.value) !== 0;
  }

  checkRoom() {
    const [{ n }] = this.rows("SELECT COUNT(*) AS n FROM checkpoints WHERE auto = 0");
    if (Number(n) >= MAX_CHECKPOINTS) {
      throw new CheckpointError(
        "too_many_checkpoints",
        `a sandbox holds at most ${MAX_CHECKPOINTS} checkpoints: delete one first`,
      );
    }
  }

  // Makes a checkpoint of the rows in the tables `inodes` and `removed`
  // (the stored file system) or `import_inodes` and `import_removed`.
  // Call it inside a transaction.
  insert(from, { name, created, image, auto, backup }) {
    const [inodes, removed] =
      from === "import" ? ["import_inodes", "import_removed"] : ["inodes", "removed"];
    const [size] = this.rows(
      `SELECT COUNT(DISTINCT ino) AS inodes, COALESCE(SUM(LENGTH(data)), 0) AS bytes FROM ${inodes}`,
    );
    const [{ id }] = this.rows(
      "INSERT INTO checkpoints (name, created, image, inodes, bytes, auto, backup) VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING id",
      name,
      created,
      image,
      Number(size.inodes),
      Number(size.bytes),
      auto ? 1 : 0,
      backup ?? null,
    );
    this.sql.exec(
      `INSERT INTO checkpoint_inodes (id, ino, seq, data) SELECT ?, ino, seq, data FROM ${inodes}`,
      id,
    );
    this.sql.exec(`INSERT INTO checkpoint_removed (id, ino) SELECT ?, ino FROM ${removed}`, id);
    return Number(id);
  }

  // Keeps the stored file system as a new checkpoint. `image` identifies the
  // base image the rows belong to.
  create(name, image) {
    if (name === undefined) name = "";
    if (typeof name !== "string" || name.length > MAX_NAME) {
      throw new CheckpointError(
        "invalid_arguments",
        `"name" must be a string of at most ${MAX_NAME} characters`,
      );
    }
    this.checkRoom();
    let id;
    this.transaction(() => {
      id = this.insert("stored", { name, created: this.now(), image, auto: false });
      this.setChanged(0);
    });
    return this.record(this.find(id));
  }

  // Makes an automatic checkpoint if one is due: the file system has changed
  // since the last checkpoint, and the last automatic one is at least
  // `minutes` old. Keeps the newest `keep` automatic checkpoints and deletes
  // the older ones. Returns the checkpoint, or null. `minutes` of 0 turns
  // automatic checkpoints off.
  automatic(image, { minutes, keep }) {
    if (!(minutes > 0) || !this.changed()) return null;
    const now = this.now();
    const [{ last }] = this.rows("SELECT MAX(created) AS last FROM checkpoints WHERE auto = 1");
    if (last !== null && now - Number(last) < minutes * 60_000) return null;
    let id;
    this.transaction(() => {
      id = this.insert("stored", { name: "", created: now, image, auto: true });
      this.setChanged(0);
      const old = this.rows("SELECT id FROM checkpoints WHERE auto = 1 ORDER BY id DESC")
        .slice(Math.max(1, Math.floor(keep) || 1))
        .map((row) => Number(row.id));
      for (const gone of old) this.erase(gone);
    });
    return this.record(this.find(id));
  }

  // Puts the checkpoint `id` in the place of the stored file system, then
  // calls `reload`, which must build the file system in memory from the
  // stored rows. If `reload` throws, the stored rows are left as they were.
  // The checkpoint itself is kept. The rows name inodes of the image the
  // checkpoint was made with: `reload` is given that image's identity, and
  // must move the rows to the image in use if it is another (index.js).
  restore(id, reload) {
    const row = this.find(id);
    this.transaction(() => {
      this.sql.exec("DELETE FROM inodes");
      this.sql.exec("DELETE FROM removed");
      this.sql.exec(
        "INSERT INTO inodes (ino, seq, data) SELECT ino, seq, data FROM checkpoint_inodes WHERE id = ?",
        id,
      );
      this.sql.exec("INSERT INTO removed (ino) SELECT ino FROM checkpoint_removed WHERE id = ?", id);
      this.setChanged(0);
      reload(row.image);
    });
    return this.record(row);
  }

  erase(id) {
    this.sql.exec("DELETE FROM checkpoint_inodes WHERE id = ?", id);
    this.sql.exec("DELETE FROM checkpoint_removed WHERE id = ?", id);
    this.sql.exec("DELETE FROM checkpoints WHERE id = ?", id);
  }

  // Deletes the checkpoint `id`. The stored file system is not touched.
  remove(id) {
    const row = this.find(id);
    this.transaction(() => this.erase(id));
    return this.record(row);
  }

  // The rows of the checkpoint `id`, for a file system built to look at it:
  // the removed inodes, and the inode rows in the order (ino, seq). They
  // belong on the image `imageOf(id)`.
  stored(id) {
    this.find(id);
    return {
      removed: this.rows("SELECT ino FROM checkpoint_removed WHERE id = ?", id),
      inodes: this.sql.exec(
        "SELECT ino, data FROM checkpoint_inodes WHERE id = ? ORDER BY ino, seq",
        id,
      ),
    };
  }

  // The identity of the base image the checkpoint `id` was made with.
  imageOf(id) {
    return this.find(id).image;
  }

  // Records the backup the checkpoint `id` has in object storage.
  setBackup(id, backup) {
    this.sql.exec("UPDATE checkpoints SET backup = ? WHERE id = ?", backup, id);
    return this.record(this.find(id));
  }

  // The checkpoint that has the backup `backup`, if there is one here.
  findBackup(backup) {
    const [row] = this.rows("SELECT * FROM checkpoints WHERE backup = ?", backup);
    return row ? this.record(row) : undefined;
  }

  // The checkpoint `id` as byte sequences of about `limit` bytes, for a
  // backup. A row is read only when its part is built.
  *parts(id, limit = PART_BYTES) {
    this.find(id);
    const removed = this.rows("SELECT ino FROM checkpoint_removed WHERE id = ? ORDER BY ino", id);
    const rows = this.rows(
      "SELECT ino, seq, LENGTH(data) AS n FROM checkpoint_inodes WHERE id = ? ORDER BY ino, seq",
      id,
    );
    let chunks = [];
    let size = 0;
    const take = () => {
      const part = new Uint8Array(size);
      let at = 0;
      for (const c of chunks) {
        part.set(c, at);
        at += c.length;
      }
      chunks = [];
      size = 0;
      return part;
    };
    const head = (kind, ino, more) => {
      const b = new Uint8Array(9 + (more ? 8 : 0));
      const view = new DataView(b.buffer);
      view.setUint8(0, kind);
      view.setBigUint64(1, BigInt(ino), true);
      if (more) {
        view.setUint32(9, more[0], true);
        view.setUint32(13, more[1], true);
      }
      chunks.push(b);
      size += b.length;
    };
    for (const row of removed) {
      if (size >= limit) yield take();
      head(REMOVED, row.ino);
    }
    for (const row of rows) {
      const n = Number(row.n);
      if (size > 0 && size + 17 + n > limit) yield take();
      const [{ data }] = this.rows(
        "SELECT data FROM checkpoint_inodes WHERE id = ? AND ino = ? AND seq = ?",
        id,
        row.ino,
        row.seq,
      );
      head(INODE, row.ino, [Number(row.seq), n]);
      chunks.push(new Uint8Array(data));
      size += n;
    }
    // A checkpoint with no rows still has one, empty, part.
    yield take();
  }

  // Starts taking in a backup. Refused if there is no room for a checkpoint.
  importBegin() {
    this.checkRoom();
    this.transaction(() => {
      this.sql.exec("DELETE FROM import_inodes");
      this.sql.exec("DELETE FROM import_removed");
    });
  }

  // Takes in one part of a backup, as `parts` wrote it.
  importPart(bytes) {
    const bad = () => new CheckpointError("invalid_backup", "a part of the backup is not well formed");
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    this.transaction(() => {
      let at = 0;
      while (at < bytes.length) {
        if (at + 9 > bytes.length) throw bad();
        const kind = view.getUint8(at);
        const ino = Number(view.getBigUint64(at + 1, true));
        if (!Number.isSafeInteger(ino)) throw bad();
        at += 9;
        if (kind === REMOVED) {
          this.sql.exec("INSERT OR REPLACE INTO import_removed (ino) VALUES (?)", ino);
        } else if (kind === INODE) {
          if (at + 8 > bytes.length) throw bad();
          const seq = view.getUint32(at, true);
          const n = view.getUint32(at + 4, true);
          at += 8;
          if (at + n > bytes.length) throw bad();
          this.sql.exec(
            "INSERT OR REPLACE INTO import_inodes (ino, seq, data) VALUES (?, ?, ?)",
            ino,
            seq,
            bytes.slice(at, at + n),
          );
          at += n;
        } else {
          throw bad();
        }
      }
    });
  }

  // Makes a checkpoint of the parts taken in. `backup` is the backup this
  // checkpoint is the local copy of, if it belongs to this sandbox.
  // `inodes` and `bytes` are what the manifest says the checkpoint had: a
  // backup whose parts do not add up to them lacks some, and is refused.
  importEnd({ name, created, image, backup, inodes, bytes }) {
    const [size] = this.rows("SELECT COUNT(DISTINCT ino) AS inodes, COALESCE(SUM(LENGTH(data)), 0) AS bytes FROM import_inodes");
    for (const [said, found] of [[inodes, size.inodes], [bytes, size.bytes]]) {
      if (said !== undefined && said !== Number(found)) {
        this.transaction(() => {
          this.sql.exec("DELETE FROM import_inodes");
          this.sql.exec("DELETE FROM import_removed");
        });
        throw new CheckpointError("invalid_backup", "the parts of the backup are not all that its manifest counts");
      }
    }
    let id;
    this.transaction(() => {
      id = this.insert("import", {
        name: typeof name === "string" ? name.slice(0, MAX_NAME) : "",
        created: Number.isSafeInteger(created) ? created : this.now(),
        image,
        auto: false,
        backup,
      });
      this.sql.exec("DELETE FROM import_inodes");
      this.sql.exec("DELETE FROM import_removed");
    });
    return this.record(this.find(id));
  }
}
