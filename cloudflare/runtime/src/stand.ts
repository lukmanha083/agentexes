/** A stand-in for the object of a sandbox (contract 09 §4.5), for the
 *  tests of `sandbox.*`: it has the calls of the sandbox's class that a
 *  shard uses, files that last, and a handful of commands in the place
 *  of a shell. It can be told to be lost at a step of the next call
 *  (`Trouble`), which the sandbox itself cannot be made to do at a
 *  chosen time. Nothing reaches it from outside but the door of the
 *  tests; a deployment binds its resources to the sandbox's own class.
 *
 *  It keeps the key of every command with what came of it, in the
 *  transaction of what the command changed, until the time the shard
 *  takes an answer by: a key it has seen is answered with the first
 *  result, and a command that comes after its time is not run. That is
 *  what a resource declared `keyed` promises (contract 09 §5.2). */
import { DurableObject } from "cloudflare:workers";

/** What happens to the next call: the object is lost before anything
 *  of it is stored, after its changes are stored, or when the command
 *  has noted that it acts outside the sandbox; or it is ended for its
 *  memory, as the platform says it. */
export type Trouble = "lose-before" | "lose-after" | "outside" | "memory";
export const TROUBLES: readonly Trouble[] = ["lose-before", "lose-after", "outside", "memory"];

/** What a stand holds of files at most: a file past it is `no_room`. */
const ROOM_BYTES = 32 << 10;
/** How long past its time the key of a command is kept. */
const KEPT_MS = 60_000;

interface Ran {
  status: "exited" | "signaled" | "timeout" | "deadlock";
  code: number;
  stdout: string;
  stderr: string;
  truncated: boolean;
}
interface Unable {
  ok: false;
  error: { code: string; message: string };
}

const unable = (code: string, message: string): Unable => ({ ok: false, error: { code, message } });
const exited = (code: number, stdout: string, stderr = ""): Ran => ({ status: "exited", code, stdout, stderr, truncated: false });

export class Stand extends DurableObject<Env> {
  #queue: Promise<unknown> = Promise.resolve();

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    const sql = ctx.storage.sql;
    sql.exec("CREATE TABLE IF NOT EXISTS files (path TEXT PRIMARY KEY, bytes BLOB NOT NULL) WITHOUT ROWID");
    sql.exec("CREATE TABLE IF NOT EXISTS execs (id TEXT PRIMARY KEY, result TEXT NOT NULL, until INTEGER NOT NULL) WITHOUT ROWID");
    sql.exec("CREATE TABLE IF NOT EXISTS state (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID");
  }

  /** One call after another, as a sandbox runs its commands. */
  #serial<T>(work: () => Promise<T>): Promise<T> {
    const result = this.#queue.then(work);
    this.#queue = result.catch(() => undefined);
    return result;
  }

  #state(key: string): string | undefined {
    return this.ctx.storage.sql.exec("SELECT value FROM state WHERE key = ?1", key).toArray()[0]?.value as string | undefined;
  }

  #set(key: string, value: string): void {
    this.ctx.storage.sql.exec("INSERT OR REPLACE INTO state (key, value) VALUES (?1, ?2)", key, value);
  }

  /** Whether the next trouble is `step`, which is then done with: kept
   *  in storage, so that the object that is lost by it finds it gone. */
  #trouble(step: Trouble): boolean {
    const left = JSON.parse(this.#state("troubles") ?? "[]") as Trouble[];
    if (left[0] !== step) return false;
    this.#set("troubles", JSON.stringify(left.slice(1)));
    return true;
  }

  /** Loses the object, with what it has stored. */
  async #lose(): Promise<never> {
    await this.ctx.storage.sync();
    this.ctx.abort("lost by a test");
    throw new Error("lost by a test");
  }

  async #before(): Promise<void> {
    if (this.#trouble("memory")) throw new Error("Durable Object's isolate exceeded its memory limit and was reset.");
    if (this.#trouble("lose-before")) await this.#lose();
  }

  #read(path: string): Uint8Array | undefined {
    const row = this.ctx.storage.sql.exec("SELECT bytes FROM files WHERE path = ?1", path).toArray()[0];
    return row === undefined ? undefined : new Uint8Array(row.bytes as ArrayBuffer);
  }

  /** Writes a file, if there is room for it. */
  #write(path: string, bytes: Uint8Array): boolean {
    const sql = this.ctx.storage.sql;
    const held = Number(sql.exec("SELECT coalesce(sum(length(bytes)), 0) AS held FROM files WHERE path <> ?1", path).one().held);
    if (held + bytes.length > ROOM_BYTES) return false;
    sql.exec("INSERT OR REPLACE INTO files (path, bytes) VALUES (?1, ?2)", path, bytes);
    return true;
  }

  /** The commands of a stand: `echo TEXT`, `cat` (its input), `count`
   *  (how often it ran, kept in `/count`), `put PATH` (its input as a
   *  file), `spin` (to the limit of its instructions), `wait MS`,
   *  `print BYTES` and `exit CODE`. */
  async #run(cmd: string, stdin: string): Promise<Ran> {
    const [verb, rest = ""] = cmd.split(/ (.*)/s);
    if (verb === "echo") return exited(0, `${rest}\n`);
    if (verb === "cat") return exited(0, stdin);
    if (verb === "count") {
      const count = Number(new TextDecoder().decode(this.#read("/count") ?? new Uint8Array())) + 1;
      this.#write("/count", new TextEncoder().encode(String(count)));
      return exited(0, `${count}\n`);
    }
    if (verb === "put") return this.#write(rest, new TextEncoder().encode(stdin)) ? exited(0, "") : exited(1, "", `${rest}: No space left on device\n`);
    if (verb === "spin") return { status: "timeout", code: 124, stdout: "", stderr: "", truncated: false };
    if (verb === "wait") {
      await scheduler.wait(Math.min(Number(rest) || 0, 30_000));
      return exited(0, "waited\n");
    }
    if (verb === "print") return exited(0, "x".repeat(Math.min(Number(rest) || 0, 2 << 20)));
    if (verb === "exit") return exited(Number(rest) || 0, "");
    return exited(127, "", `${verb}: not found\n`);
  }

  /** Runs a command under the key `id` of its request. */
  exec(request: { cmd: string; stdin?: string; until?: number }, _name: string, id: string): Promise<Ran | Unable> {
    return this.#serial(async () => {
      const sql = this.ctx.storage.sql;
      const kept = sql.exec("SELECT result FROM execs WHERE id = ?1", id).toArray()[0];
      if (kept !== undefined) return JSON.parse(kept.result as string) as Ran;
      // Begun, with something done outside the sandbox, and no end
      // stored: what came of it is not known.
      if (this.#state("outside") === id) return unable("unknown_exec", "the command was lost after it acted outside the sandbox");
      const until = request.until ?? Date.now() + KEPT_MS;
      if (until < Date.now()) return unable("too_late", "the time of the command has passed");
      await this.#before();
      if (this.#trouble("outside")) {
        this.#set("outside", id);
        await this.#lose();
      }
      // What the command changes and what came of it are one write.
      const ran = await this.ctx.storage.transaction(async () => {
        const ran = await this.#run(String(request.cmd), request.stdin ?? "");
        sql.exec("INSERT INTO execs (id, result, until) VALUES (?1, ?2, ?3)", id, JSON.stringify(ran), until);
        sql.exec("DELETE FROM execs WHERE until < ?1", Date.now() - KEPT_MS);
        return ran;
      });
      if (this.#trouble("lose-after")) await this.#lose();
      return ran;
    });
  }

  /** What is known of the command of the key `id`. */
  execStored(id: string): Promise<{ stored: boolean; outside: boolean }> {
    return this.#serial(async () => ({
      stored: this.ctx.storage.sql.exec("SELECT 1 FROM execs WHERE id = ?1", id).toArray().length > 0,
      outside: this.#state("outside") === id,
    }));
  }

  fileRead(path: string): Promise<{ ok: true; bytes: Uint8Array } | Unable> {
    return this.#serial(async () => {
      await this.#before();
      if (!path.startsWith("/")) return unable("invalid_path", "an absolute path");
      const bytes = this.#read(path);
      return bytes === undefined ? unable("no_file", "there is no such file") : { ok: true as const, bytes };
    });
  }

  fileWrite(path: string, bytes: Uint8Array): Promise<{ ok: true } | Unable> {
    return this.#serial(async () => {
      await this.#before();
      if (!path.startsWith("/")) return unable("invalid_path", "an absolute path");
      if (!this.#write(path, bytes)) return unable("no_room", "the file does not fit in what the sandbox may hold");
      if (this.#trouble("lose-after")) await this.#lose();
      return { ok: true as const };
    });
  }

  /** For a test: what happens to the next calls. */
  async troubles(troubles: Trouble[]): Promise<void> {
    this.#set("troubles", JSON.stringify(troubles));
  }

  /** For a test: deletes what the stand holds. */
  async clear(): Promise<void> {
    await this.ctx.storage.deleteAll();
    this.ctx.abort("cleared");
  }
}
