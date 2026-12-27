/**
 * The object of a Container (contract 09 §4.6; docs/ravm/platform.md
 * §31): it starts the instance of its name when a request comes and none
 * runs, waits until the server in it listens, and hands the request on.
 * Nothing of the work is here (specification §12.3): the instance sleeps
 * when it is left alone and starts anew, and the object stores only
 * which of its instances a request with a key was sent to, so that one
 * that comes again is not made by an instance that never saw it. An
 * instance that is given the files of the sandbox of its name asks for
 * them by HTTP, which the object routes to an entrypoint of the Worker
 * (`src/files.ts`): it has no other way out.
 */

import { DurableObject } from "cloudflare:workers";
import { type Carried, FILES_HOST } from "./files";

/** The port the server of a Container listens on. */
const PORT = 8080;
/** How long an instance is kept when nothing asks it. */
const IDLE_MS = 60_000;
/** How long a start may take until the server answers `GET /health`. */
const START_MS = 30_000;
const PROBE_MS = 100;
/** How long past its time the key of a request is kept. */
const KEPT_MS = 60_000;

/** A request as the object of a shard hands it over. */
export interface Asked {
  method: string;
  /** The path with what follows it, which begins with `/`. */
  path: string;
  headers: [string, string][];
  body?: Uint8Array;
}

/** What came of it: the answer of the server in the Container, or why
 *  there is none. `not_started` and `too_late` say that the server was
 *  not asked by this request, and `gone` that the request was sent
 *  before, to an instance that has ended. */
export type Answered =
  | { ok: true; status: number; headers: [string, string][]; body: Uint8Array; started_ms: number }
  | { ok: false; code: "not_started" | "too_late" | "too_large" | "lost" | "gone"; said?: string };

/** What an instance asks of the files of a sandbox goes to. */
type Routed = { Files(options: { props: Carried }): Fetcher };

export class Vessel extends DurableObject {
  /** The start that is under way, for the requests that come meanwhile. */
  #starting: Promise<number> | null = null;
  /** Whether this life of the object has seen the server answer and
   *  told the instance when to sleep: a restart of the object forgets
   *  both, and the platform the second. */
  #readied = false;
  /** What the last failure of a start or of a request said, for a test. */
  #last = "";
  /** Whose files the instance that runs was given, in this life of the
   *  object. */
  #carried: string | null = null;
  /** The requests under way, when the last one ended, and whether the
   *  alarm that ends an instance left alone is set. */
  #under = 0;
  #asked = Date.now();
  #alarmed = false;

  constructor(ctx: DurableObjectState, env: unknown) {
    super(ctx, env as never);
    // Which instance a request with a key was sent to, until its time.
    ctx.storage.sql.exec("CREATE TABLE IF NOT EXISTS sent (key TEXT PRIMARY KEY, instance INTEGER NOT NULL, until INTEGER NOT NULL) WITHOUT ROWID");
  }

  /** The number of the instance that runs, or that ran last. */
  #instance(): number {
    return this.ctx.storage.kv.get<number>("instance") ?? 0;
  }

  /** The instance running and its server listening: how long that took,
   *  0 for one that was. The start has a time of its own, whoever asked
   *  for it first. */
  #ready(): Promise<number> {
    const container = this.ctx.container;
    if (container === undefined) return Promise.reject(new Error("this class has no Container"));
    if (container.running && this.#readied) return Promise.resolve(0);
    this.#starting ??= (async () => {
      const began = Date.now();
      try {
        const fresh = !container.running;
        this.#readied = false;
        // A start that came to nothing is made again while there is
        // time: the platform refuses one for a while after an instance
        // of the same object ended.
        let up = !fresh;
        const begin = (): void => {
          // Counted before it runs: a request is never taken for one of
          // an instance that it was not sent to.
          this.ctx.storage.kv.put("instance", this.#instance() + 1);
          this.#carried = null;
          try {
            container.start({ enableInternet: false });
          } catch (thrown) {
            this.#last = `start: ${String(thrown)}`;
            return;
          }
          up = true;
          // An instance that ends by itself is seen: the next request
          // starts one, and asks nothing of a server that is gone.
          const ended = (thrown?: unknown): void => {
            up = false;
            this.#readied = false;
            this.#carried = null;
            if (thrown !== undefined) this.#last = `ended: ${String(thrown)}`;
          };
          void container.monitor().then(() => ended(), ended);
        };
        for (;;) {
          if (!up && !container.running) begin();
          try {
            // The port is asked for at every try: one that was taken
            // before the instance listened did not come to answer on
            // Cloudflare, after an instance of the object had ended.
            const health = await container.getTcpPort(PORT).fetch("http://container/health", { signal: AbortSignal.timeout(1000) });
            await health.body?.cancel();
            // Any answer is a server that listens.
            break;
          } catch (thrown) {
            // Not listening yet.
            this.#last = `health: ${String(thrown)}`;
          }
          if (Date.now() + PROBE_MS > began + START_MS) throw new Error(`the Container did not start in time (${this.#last})`);
          await scheduler.wait(PROBE_MS);
        }
        // For an instance whose object is gone: the alarm ends one
        // that is left alone while the object is there.
        await container.setInactivityTimeout(IDLE_MS);
        this.#readied = true;
        return fresh ? Date.now() - began : 0;
      } finally {
        this.#starting = null;
      }
    })();
    return this.#starting;
  }

  /** Makes a request of the server, of at most `most` bytes of answer,
   *  by the time `until`. `key` is that of a request which is sent again
   *  with it: one that was sent to an instance before this one is not
   *  made, since the server that knew its key is gone. With `files` the
   *  instance reaches the files of that sandbox, from this request until
   *  it ends. */
  async request(asked: Asked, until: number, most: number, key?: string, files?: Carried): Promise<Answered> {
    this.#under += 1;
    try {
      return await this.#made(asked, until, most, key, files);
    } finally {
      this.#under -= 1;
      this.#asked = Date.now();
      // One alarm for the time an instance is left alone, not one for
      // every request.
      if (!this.#alarmed && this.ctx.container?.running === true) {
        this.#alarmed = true;
        await this.ctx.storage.setAlarm(this.#asked + IDLE_MS);
      }
    }
  }

  /** Ends an instance that nothing asked for `IDLE_MS`. The platform
   *  counts that time only from when this object is at rest, which an
   *  instance that runs keeps it from for minutes (`monitor`). */
  override async alarm(): Promise<void> {
    this.#alarmed = false;
    const container = this.ctx.container;
    if (container === undefined || !container.running) return;
    const left = this.#under > 0 || this.#starting !== null ? IDLE_MS : this.#asked + IDLE_MS - Date.now();
    if (left > 0) {
      this.#alarmed = true;
      await this.ctx.storage.setAlarm(Date.now() + left);
      return;
    }
    await container.destroy();
    this.#readied = false;
    this.#carried = null;
  }

  async #made(asked: Asked, until: number, most: number, key?: string, files?: Carried): Promise<Answered> {
    // Nothing is started for a request whose time has passed.
    if (Date.now() >= until) return { ok: false, code: "too_late" };
    const sql = this.ctx.storage.sql;
    const before = key === undefined ? undefined : [...sql.exec<{ instance: number }>("SELECT instance FROM sent WHERE key = ?", key)][0];
    // Sent before, and the instance it was sent to does not run: no
    // other is started for it.
    if (before !== undefined && this.ctx.container?.running !== true) return { ok: false, code: "gone" };
    let started_ms: number;
    let timer: ReturnType<typeof setTimeout> | null = null;
    try {
      const late = new Promise<null>((leave) => {
        timer = setTimeout(() => leave(null), until - Date.now());
      });
      const ready = await Promise.race([this.#ready(), late]);
      // The time of this request passed while the instance started.
      if (ready === null || Date.now() >= until) return { ok: false, code: "too_late" };
      started_ms = ready;
      // Before the request that may ask for them. The platform keeps the
      // route while the instance runs; the object says it again in each
      // of its lives.
      const carried = files === undefined ? null : `${files.bucket}/${files.sandbox}`;
      if (files !== undefined && carried !== this.#carried) {
        const instance = this.#instance();
        await this.ctx.container!.interceptOutboundHttp(FILES_HOST, (this.ctx.exports as unknown as Routed).Files({ props: files }));
        // Of the instance it was said to: another that was started
        // meanwhile has no route yet.
        if (instance === this.#instance()) this.#carried = carried;
        if (Date.now() >= until) return { ok: false, code: "too_late" };
      }
    } catch (thrown) {
      return { ok: false, code: "not_started", said: String(thrown) };
    } finally {
      // A timer that waits keeps the object in memory.
      clearTimeout(timer);
    }
    if (key !== undefined) {
      const instance = this.#instance();
      if (before !== undefined && before.instance !== instance) return { ok: false, code: "gone" };
      if (before === undefined) {
        sql.exec("DELETE FROM sent WHERE until < ?", Date.now() - KEPT_MS);
        sql.exec("INSERT INTO sent (key, instance, until) VALUES (?, ?, ?)", key, instance, until);
      }
    }
    let response: Response;
    try {
      response = await this.ctx.container!.getTcpPort(PORT).fetch(`http://container${asked.path}`, {
        method: asked.method,
        headers: asked.headers,
        body: asked.body,
        redirect: "manual",
        signal: AbortSignal.timeout(until - Date.now()),
      });
    } catch (thrown) {
      // Sent, or on its way: whether the server acted is not known. The
      // server is asked whether it listens before the next request.
      this.#readied = false;
      this.#last = `request: ${String(thrown)}`;
      return { ok: false, code: "lost", said: String(thrown) };
    }
    const parts: Uint8Array[] = [];
    let length = 0;
    try {
      if (response.body !== null) {
        for await (const part of response.body) {
          length += part.length;
          if (length > most) {
            await response.body.cancel().catch(() => undefined);
            return { ok: false, code: "too_large" };
          }
          parts.push(part);
        }
      }
    } catch (thrown) {
      return { ok: false, code: "lost", said: String(thrown) };
    }
    const body = new Uint8Array(length);
    let at = 0;
    for (const part of parts) {
      body.set(part, at);
      at += part.length;
    }
    return { ok: true, status: response.status, headers: [...response.headers], body, started_ms };
  }

  /** Ends the instance at once, for a test of a start, and says what
   *  the object knows of it. */
  async stop(): Promise<{ stopped: boolean; instance: number; last: string }> {
    const container = this.ctx.container;
    const stopped = container !== undefined && container.running;
    if (stopped) {
      await container.destroy();
      this.#readied = false;
      this.#carried = null;
    }
    return { stopped, instance: this.#instance(), last: this.#last };
  }
}
