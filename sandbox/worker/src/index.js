// The sandbox in a Cloudflare Durable Object.
//
// One Durable Object is one sandbox: a file system that outlives commands and
// evictions (it is stored in the object's SQLite database, one row per
// changed inode), and one command at a time.
//
//   POST /<name>/exec    with the header `Idempotency-Key`, the same request
//                        again is answered with what came of the first
//   POST /<name>/exec    {"cmd": "...", "stdin": "...", "maxInstructions": 2e9,
//                         "grants": {...}, "allowWrites": false,
//                         "http": {"headers": {"<host>": {"<name>": "<value>"}}}}
//   POST /<name>/call    {"tool": "...", "args": {...}, "grants": {...}}
//   GET  /<name>/tools   every tool, with the schema of its arguments
//   GET  /<name>/calls   the record of tool calls
//   GET  /<name>/browser the browser's hosts, budget and time used this month,
//                        and the searches used
//   POST /<name>/checkpoint   {"name": "..."} keeps the file system as it is,
//                             here and, with the bucket BACKUPS, as a backup
//   GET  /<name>/checkpoints  the checkpoints, oldest first
//   POST /<name>/restore      {"id": 1} puts a checkpoint's file system back;
//                             {"backup": "...", "from": "<name>"} a backup's,
//                             of this sandbox or of another
//   GET  /<name>/backups      the backups the bucket holds for this name
//   DELETE /<name>/checkpoint?id=1   deletes it, and its backup
//
//   PUT  /<name>/transfer?name=x   stores the body as the transfer x
//   GET  /<name>/transfer?name=x   its bytes
//   GET  /<name>/transfers         the transfers of this sandbox
//   DELETE /<name>/transfer?name=x
//
//   GET  /<name>/file?path=/work/x   the bytes of a file of the sandbox
//   PUT  /<name>/file?path=/work/x   makes or replaces it with the body, and
//                                    its missing directories; &mode=755
//   DELETE /<name>/file?path=/work/x removes a file, a link or an empty
//                                    directory
//   GET  /<name>/files?path=/work    what a directory holds
//   DELETE /<name>                   deletes the sandbox: its files, its
//                                    checkpoints, backups and transfers
//
//   PUT  /<name>/store?name=x      keeps the body in the sandbox's store,
//                                  passed on to the bucket as it arrives
//   GET  /<name>/store?name=x      its bytes; &offset= and &length= for a range
//   GET  /<name>/store             what the store holds, and its bound
//   DELETE /<name>/store?name=x
//
// The store is room outside a sandbox's own 14 MiB (store.js; contract 03).
// A guest program uses it with the commands `store` and `store-put`.
//
// A transfer is a file handed between a sandbox and something outside it,
// for instance a Container that does what the sandbox cannot (transfers.js).
// A guest program writes and reads them with the command `transfer`.
//
// `exec` with "checkpoint": 1 runs the command on that checkpoint's file
// system instead, and keeps nothing of what it changes. A guest program reads
// old files with the command `checkpoint`. Before a command, the sandbox
// makes a checkpoint of its own if the file system has changed and the last
// such one is AUTO_CHECKPOINT_MINUTES old; it keeps AUTO_CHECKPOINT_KEEP.
//
// Every request needs `Authorization: Bearer <SANDBOX_TOKEN>`; the token is a
// secret of the Worker (`wrangler secret put SANDBOX_TOKEN`).
//
// `grants` carries the access tokens the request may use, as
// {"github": {"token": "..."}, "google": {"token": "...", "capabilities": ["gmail"]}}.
// The caller obtained them (OAuth 2.0) and keeps them; here they live for the
// one request, are added to tool calls by tools.js, and are neither stored nor
// shown to the guest. A guest program calls the tools with the command `tool`.
//
// The tools `browser_fetch` and `browser_screenshot` need no grant: they use
// the deployment's own browser (the binding BROWSER), for the hosts listed in
// BROWSER_HOSTS and within BROWSER_BUDGET_HOURS of browser time a month, which
// the object `Meter` counts for all sandboxes together. `browser_act` fills
// fields and clicks; from a guest command it needs "allowWrites". `web_search`
// uses Cloudflare Web Search (the binding AI), for SEARCH_BUDGET searches a
// month.

import { DurableObject } from "cloudflare:workers";
// The image a sandbox starts from: its identity (a SHA-256) and its size.
// The image itself is in the bucket, at images/<identity>.img, where
// `worker/put-image.sh` puts it: with Python it is more than a Worker may
// bundle (specification §5.9). `worker/build.sh` writes this file.
import IMAGE from "./image.json";
import { Backups } from "./backups.js";
import { hostList, httpCommand } from "./http.js";
import { pypiCommand } from "./pypi.js";
import { CheckpointError, Checkpoints } from "./checkpoints.js";
import { HELD_MS } from "./gate.js";
import { readGrants, ToolError, Tools, TOOLS } from "./tools.js";
import { MAX_TRANSFER_BYTES, Transfers } from "./transfers.js";
import { DEFAULT_MAX_MB, DEFAULT_READ_MB, megabytes, Store, storeCommand } from "./store.js";
import wasmModule from "./sandbox_cf.wasm";

// Instructions run in one call into the module. Between two calls the object
// does not return to the event loop: see `run`.
const SLICE = 20_000_000n;
// Bytes per stored row: under the size limit of a SQLite value.
const CHUNK = 1_000_000;

const LIMITS = {
  memoryPages: 12 * 1024, // 48 MiB of guest memory
  processes: 64,
  outputBytes: 1 << 20,
  // File content, the image's counted in: the image, and 14 MiB of a
  // sandbox's own. The file system is held in memory, image and all, and a
  // changed file is held several times while it is stored; what fits was
  // measured on Cloudflare, not computed (specification §7, item 2): raise
  // neither part without measuring again.
  fsBytes: BigInt(IMAGE.bytes) + (14n << 20n),
};

// A file system built only to look at a checkpoint: less guest memory, as it
// shares the isolate with the sandbox itself.
const VIEW_LIMITS = { ...LIMITS, memoryPages: 4 * 1024 };
// What a guest's `checkpoint` command may read at once, and the instructions
// it may spend on it. More than a command may print (LIMITS.outputBytes),
// because the guest reads files with it; a larger file is refused, not cut.
const VIEW_BYTES = 8 << 20;
const VIEW_INSTRUCTIONS = 500_000_000;

// The largest file the file routes read or write: it passes through the
// object's memory whole, like a transfer.
const MAX_FILE_BYTES = MAX_TRANSFER_BYTES;
// What the module's file functions answer (Linux error numbers), as the
// error of a route.
const FILE_ERRORS = {
  2: ["no_file", "there is no such file or directory"],
  20: ["not_a_directory", "a part of the path is not a directory"],
  21: ["is_a_directory", "the path names a directory: list it with /files"],
  22: ["invalid_path", "the path cannot be used for this"],
  28: ["no_room", "the file does not fit in what the sandbox may hold"],
  36: ["invalid_path", "a name in the path is too long"],
  39: ["not_empty", "the directory is not empty"],
  40: ["invalid_path", "the path has too many symbolic links"],
};
const FILE_TYPES = { 0o100000: "file", 0o040000: "directory", 0o120000: "link", 0o020000: "device" };

// How long past its time the key of a command is kept (`exec`).
const EXEC_KEPT_MS = 60_000;
// Requests a note of what commands did names (`note`).
const NOTED = 16;
// How long the door gives a command with an `Idempotency-Key`.
const EXEC_KEY_MS = 15 * 60_000;

const encoder = new TextEncoder();
const decoder = new TextDecoder();

function vmInput(vm, bytes) {
  const ptr = vm.sb_input(bytes.length);
  new Uint8Array(vm.memory.buffer, ptr, bytes.length).set(bytes);
}

function vmOutput(vm) {
  const ptr = vm.sb_output_ptr();
  return new Uint8Array(vm.memory.buffer, ptr, vm.sb_output_len()).slice();
}

// Builds in `vm` the file system of the image `image` with stored rows on
// top: `removed` are rows with `ino`, `inodes` rows with `ino` and `data` in
// the order (ino, seq). What the module held before is dropped.
function vmLoad(vm, image, limits, removed, inodes, hostCommands) {
  vmInput(vm, new Uint8Array(image));
  const { memoryPages, processes, outputBytes, fsBytes } = limits;
  if (vm.sb_init(memoryPages, processes, outputBytes, fsBytes) !== 0) {
    throw new Error("the base image is not valid");
  }
  for (const row of removed) vm.sb_forget(BigInt(row.ino));
  let ino = null;
  let chunks = [];
  const flush = () => {
    if (ino === null) return;
    const all = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
    let at = 0;
    for (const c of chunks) {
      all.set(c, at);
      at += c.length;
    }
    vmInput(vm, all);
    if (vm.sb_import(BigInt(ino)) !== 0) {
      throw new Error(`stored inode ${ino} is not valid`);
    }
  };
  for (const row of inodes) {
    if (row.ino !== ino) {
      flush();
      ino = row.ino;
      chunks = [];
    }
    chunks.push(new Uint8Array(row.data));
  }
  flush();
  // A name ending in "<" is a command that is given its standard input.
  for (const name of hostCommands) {
    vmInput(vm, encoder.encode(name.replace("<", "")));
    vm.sb_host_command(name.endsWith("<") ? 1 : 0);
  }
  vm.sb_loaded();
}

// Minutes between automatic checkpoints (0: none) and how many are kept.
// The store of a deployment, or null without a bucket.
// `own`: with the gates of the isolate that asks, which only the object of
// the deployment's gates does (`Puts`).
function storeOf(env, own = false) {
  return env.BACKUPS
    ? new Store({ bucket: env.BACKUPS, maxBytes: megabytes(env.STORE_MAX_MB, DEFAULT_MAX_MB), gate: own ? undefined : gateFor(env, "store") })
    : null;
}

// The transfers of a deployment, or null without a bucket.
function transfersOf(env, own = false) {
  return env.BACKUPS ? new Transfers({ bucket: env.BACKUPS, gate: own ? undefined : gateFor(env, "transfers") }) : null;
}

// The gate every put of a sandbox into the store or the transfers passes
// (gate.js): the object `Puts` of the sandbox's name, which admits one put
// after another. It is held while the put is under way, by a call that ends
// with it, so that the object stays in memory, where its gates are. A
// deployment without the binding has the gates of each isolate.
function gateFor(env, kind) {
  if (!env.PUTS) return undefined;
  return async (sandbox, name, bytes) => {
    // A new stub each time: one that failed stays broken.
    const puts = () => env.PUTS.get(env.PUTS.idFromName(sandbox));
    const answer = await puts().admit(kind, sandbox, name, bytes);
    if (answer.error) throw new CheckpointError(answer.error.code, answer.error.message);
    let token = answer.token;
    let over = false;
    // The call that lasts with the put. If it ends before the put, the
    // object was lost, and what it counted with it, while the put goes on:
    // the put is then counted again by the object that follows, without
    // being asked whether it fits, since it is under way.
    const held = (async () => {
      for (let lost = 0; lost < 4; lost++) {
        try {
          if ((await puts().hold(token)) === true) return;
        } catch {
          // Lost.
        }
        if (over) return;
        await scheduler.wait(200 * lost);
        try {
          token = (await puts().admit(kind, sandbox, name, bytes, true)).token ?? token;
        } catch {
          // Not yet there: the next round asks again.
        }
      }
    })();
    // A put that takes long says that it is still under way, or it would
    // count no longer after `HELD_MS` and another be admitted beside it.
    const beat = setInterval(() => void puts().again(token).catch(() => {}), HELD_MS / 3);
    return async () => {
      over = true;
      clearInterval(beat);
      try {
        await puts().release(token);
        await held;
      } catch {
        // The object was lost, and its gate with it, or the call did not
        // reach it: then the put counts until its time is over (`HELD_MS`),
        // and nothing here waits for that.
      }
    };
  };
}

function autoOf(env) {
  const minutes = Number(env.AUTO_CHECKPOINT_MINUTES);
  const keep = Number(env.AUTO_CHECKPOINT_KEEP);
  return {
    minutes: Number.isFinite(minutes) && minutes > 0 ? minutes : 0,
    keep: Number.isFinite(keep) && keep >= 1 ? Math.floor(keep) : 4,
  };
}

// The identity of the base image, a SHA-256 in hexadecimal: stored rows and
// checkpoints name inodes of the image they were made with.
function imageId() {
  return IMAGE.id;
}

// Builds the byte sequences the module reads.
class Writer {
  parts = [];
  u32(v) {
    const b = new Uint8Array(4);
    new DataView(b.buffer).setUint32(0, v, true);
    this.parts.push(b);
    return this;
  }
  u64(v) {
    const b = new Uint8Array(8);
    new DataView(b.buffer).setBigUint64(0, BigInt(v), true);
    this.parts.push(b);
    return this;
  }
  bytes(b) {
    this.u32(b.length);
    this.parts.push(b);
    return this;
  }
  string(s) {
    return this.bytes(encoder.encode(s));
  }
  strings(list) {
    this.u32(list.length);
    for (const s of list) this.string(s);
    return this;
  }
  finish() {
    const out = new Uint8Array(this.parts.reduce((n, p) => n + p.length, 0));
    let at = 0;
    for (const p of this.parts) {
      out.set(p, at);
      at += p.length;
    }
    return out;
  }
}

// Reads the byte sequences the module writes.
class Reader {
  constructor(bytes) {
    this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    this.data = bytes;
    this.at = 0;
  }
  u32() {
    const v = this.view.getUint32(this.at, true);
    this.at += 4;
    return v;
  }
  u64() {
    const v = this.view.getBigUint64(this.at, true);
    this.at += 8;
    return v;
  }
  bytes() {
    const n = this.u32();
    const b = this.data.slice(this.at, this.at + n);
    this.at += n;
    return b;
  }
  string() {
    return decoder.decode(this.bytes());
  }
}

// The gates of one sandbox's puts into the bucket (gate.js). It stores
// nothing: a put it admitted counts while the call `hold` of its writer
// lasts, and one whose writer was lost for `HELD_MS`.
export class Puts extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.held = new Map();
  }

  // Admits a put: `{token}`, or `{error}` for one that is refused. `under`:
  // the put is under way already, admitted by an object before this one
  // that was lost, and is counted without being asked whether it fits.
  // A token is of this object's life alone: one of a life before it names
  // nothing here.
  async admit(kind, sandbox, name, bytes, under = false) {
    const files = kind === "store" ? storeOf(this.env, true) : transfersOf(this.env, true);
    try {
      if (!files) throw new CheckpointError("not_available", "this deployment has no bucket");
      const ended = await files.admit(sandbox, name, bytes, under);
      const now = Date.now();
      for (const [token, put] of this.held) if (put.until <= now) this.release(token);
      const token = crypto.randomUUID();
      let end;
      const lasts = new Promise((resolve) => (end = resolve));
      this.held.set(token, { ended, end, lasts, until: now + HELD_MS });
      return { token };
    } catch (e) {
      if (!(e instanceof CheckpointError)) throw e;
      return { error: { code: e.code, message: e.message } };
    }
  }

  // The put of `token` is still under way.
  again(token) {
    const put = this.held.get(token);
    if (!put) return;
    put.until = Date.now() + HELD_MS;
    put.ended.again();
  }

  // Lasts as long as the put of `token`, and is true at its end; false at
  // once for a token this object does not know.
  hold(token) {
    return this.held.get(token)?.lasts ?? false;
  }

  // The put of `token` has ended.
  release(token) {
    const put = this.held.get(token);
    if (!put) return;
    this.held.delete(token);
    put.ended();
    put.end(true);
  }
}

// What the deployment has used in each month of the things it pays for by
// use: browser time ("browser", in milliseconds) and searches ("search").
// There is one object of this class, so all sandboxes share one count.
export class Meter extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    ctx.storage.sql.exec(
      "CREATE TABLE IF NOT EXISTS used (month TEXT, what TEXT, amount INTEGER, calls INTEGER, PRIMARY KEY (month, what))",
    );
  }

  month() {
    return new Date().toISOString().slice(0, 7);
  }

  used(what) {
    const rows = [
      ...this.ctx.storage.sql.exec(
        "SELECT amount, calls FROM used WHERE month = ? AND what = ?",
        this.month(),
        what,
      ),
    ];
    return rows[0] ?? { amount: 0, calls: 0 };
  }

  add(what, amount) {
    this.ctx.storage.sql.exec(
      "INSERT INTO used (month, what, amount, calls) VALUES (?, ?, ?, 1) ON CONFLICT (month, what) DO UPDATE SET amount = amount + excluded.amount, calls = calls + 1",
      this.month(),
      what,
      amount,
    );
  }

  // Counts one more of `what` unless this month has `budget` of it: the
  // month it was counted in, or null. The look and the count are one step,
  // so that requests at the same time cannot all find room for the last one.
  take(what, budget) {
    if (this.used(what).amount >= budget) return null;
    this.add(what, 1);
    return this.month();
  }

  // Gives back one of `what` that `take` counted in `month` and that was
  // not used.
  give(what, month) {
    this.ctx.storage.sql.exec(
      "UPDATE used SET amount = MAX(amount - 1, 0), calls = MAX(calls - 1, 0) WHERE month = ? AND what = ?",
      month,
      what,
    );
  }
}

const meterOf = (env) => env.METER.get(env.METER.idFromName("browser"));
const meterFor = (env, what) => ({
  used: async () => (await meterOf(env).used(what)).amount,
  add: (amount) => meterOf(env).add(what, amount),
  take: (budget) => meterOf(env).take(what, budget),
  give: (month) => meterOf(env).give(what, month),
});
const limitOf = (text) => (Number.isFinite(Number(text)) && Number(text) >= 0 ? Number(text) : 0);

// A browser session as tools.js drives it: the Chrome DevTools Protocol over
// the binding's WebSocket. The session may reach only the allowed hosts (and
// the common content networks pages load their parts from).
async function browserSession(env, hosts) {
  const options = { keepAlive: 30_000 };
  if (!hosts.includes("*")) {
    options.guardrails = { allowedDomains: hosts, allowedDomainSets: ["common-cdns"] };
  }
  const session = await env.BROWSER.launch(options);
  const close = async () => {
    await env.BROWSER.closeSession(session.sessionId);
  };
  try {
    const response = await session.webSocket.fetch("https://browser-binding.invalid", {
      headers: { Upgrade: "websocket" },
    });
    const socket = response.webSocket;
    if (!socket) throw new Error("the browser gave no connection");
    socket.accept();
    const waiting = new Map();
    const listening = new Map();
    let last = 0;
    socket.addEventListener("message", (event) => {
      let message;
      try {
        message = JSON.parse(String(event.data));
      } catch {
        return;
      }
      // What the browser tells without being asked: for those who listen.
      if (message.id === undefined && typeof message.method === "string") {
        for (const heard of listening.get(message.method) ?? []) heard(message.params ?? {});
        return;
      }
      const entry = waiting.get(message.id);
      if (!entry) return;
      waiting.delete(message.id);
      if (message.error) entry.reject(new Error(message.error.message));
      else entry.resolve(message.result ?? {});
    });
    socket.addEventListener("close", () => {
      for (const entry of waiting.values()) entry.reject(new Error("the browser closed"));
      waiting.clear();
    });
    const raw = (method, params, sessionId) =>
      new Promise((resolve, reject) => {
        const id = ++last;
        const timer = setTimeout(() => {
          waiting.delete(id);
          reject(new Error(`${method} got no answer`));
        }, 30_000);
        waiting.set(id, {
          resolve: (v) => (clearTimeout(timer), resolve(v)),
          reject: (e) => (clearTimeout(timer), reject(e)),
        });
        socket.send(JSON.stringify({ id, method, params: params ?? {}, ...(sessionId ? { sessionId } : {}) }));
      });
    // The connection may be to the browser or to a page. If it is to the
    // browser, a page is opened and its commands carry the page's session.
    let page;
    try {
      await raw("Page.enable");
    } catch {
      const { targetId } = await raw("Target.createTarget", { url: "about:blank" });
      page = (await raw("Target.attachToTarget", { targetId, flatten: true })).sessionId;
      await raw("Page.enable", {}, page);
    }
    return {
      send: (method, params) => raw(method, params, page),
      // Calls `heard(params)` for every event `method` of the browser.
      on: (method, heard) => void listening.set(method, [...(listening.get(method) ?? []), heard]),
      close: async () => {
        try {
          socket.close();
        } finally {
          await close();
        }
      },
    };
  } catch (e) {
    await close().catch(() => {});
    throw e;
  }
}

// The deployment's browser as tools.js wants it, or nothing if there is none.
function browserOf(env) {
  if (!env.BROWSER || !env.METER) return undefined;
  const hosts = (env.BROWSER_HOSTS ?? "").split(",").map((h) => h.trim().toLowerCase()).filter(Boolean);
  return {
    quickAction: (action, params) => env.BROWSER.quickAction(action, params),
    session: () => browserSession(env, hosts),
    sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
    hosts,
    budgetMs: limitOf(env.BROWSER_BUDGET_HOURS) * 3_600_000,
    meter: meterFor(env, "browser"),
  };
}

// The deployment's search service: Cloudflare Web Search, reached through the
// AI binding and an AI Gateway, and paid from the account's AI Gateway credits.
function searchOf(env) {
  if (!env.AI || !env.METER) return undefined;
  return {
    websearch: (query, limit) =>
      env.AI.websearch({
        gatewayId: env.SEARCH_GATEWAY || "default",
        provider: env.SEARCH_PROVIDER || "ceramic",
        query,
        limit,
      }),
    budget: limitOf(env.SEARCH_BUDGET),
    meter: meterFor(env, "search"),
  };
}

// Whether a host command changes what the bucket keeps of a sandbox.
const CHANGES = (name, argv) =>
  name === "store-put" || ((name === "transfer" || name === "store") && (argv[1] === "put" || argv[1] === "rm"));

export class Sandbox extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    this.queue = Promise.resolve();
    this.begin();
  }

  // Everything this object holds besides its queue, made from what is
  // stored: at its start, and again after its storage was emptied (`destroy`).
  begin() {
    const { ctx, env } = this;
    this.sql.exec(
      "CREATE TABLE IF NOT EXISTS inodes (ino INTEGER, seq INTEGER, data BLOB, PRIMARY KEY (ino, seq))",
    );
    this.sql.exec("CREATE TABLE IF NOT EXISTS removed (ino INTEGER PRIMARY KEY)");
    // `image`: the identity of the base image the stored rows were made with.
    this.sql.exec("CREATE TABLE IF NOT EXISTS sandbox_state (key TEXT PRIMARY KEY, value TEXT)");
    // What came of the commands that were given a key and a time (`exec`):
    // `result` is NULL for one that came to act outside the sandbox and
    // has not ended. The output is rows of its own, a megabyte each at
    // most, since a row holds two.
    this.sql.exec("DROP TABLE IF EXISTS execs");
    this.sql.exec("CREATE TABLE IF NOT EXISTS kept (id TEXT PRIMARY KEY, until INTEGER NOT NULL, result TEXT) WITHOUT ROWID");
    this.sql.exec("CREATE TABLE IF NOT EXISTS kept_output (id TEXT, stream INTEGER, data BLOB NOT NULL, PRIMARY KEY (id, stream))");
    this.vm = new WebAssembly.Instance(wasmModule, {}).exports;
    this.checkpoints = new Checkpoints({
      sql: this.sql,
      transaction: (work) => ctx.storage.transactionSync(work),
      now: () => Date.now(),
    });
    // Backups need the bucket; without it checkpoints stay in this object.
    this.backups = env.BACKUPS ? new Backups({ bucket: env.BACKUPS }) : null;
    this.transfers = transfersOf(env);
    this.kept = storeOf(env);
    this.tools = new Tools({
      sql: this.sql,
      // The test deployment has stand-ins for the providers (worker/fake);
      // every other deployment reaches the real ones.
      fetch: (url, init) =>
        env.FAKE_PROVIDERS ? env.FAKE_PROVIDERS.fetch(url, init) : fetch(url, init),
      now: () => Date.now(),
      browser: browserOf(env),
      search: searchOf(env),
    });
    // What the command that is running may use: its grants, and whether it
    // may call tools that change data.
    this.guestGrants = {};
    this.guestWrites = false;
    // The name this sandbox was called by for the command that is running.
    // The object itself does not know its name.
    this.guestName = null;
    // The Worker's identifier of the request whose command is running.
    this.guestRequest = null;
    // By when the caller of the running command takes its answer, if the
    // command has a key that is kept with what came of it.
    this.guestUntil = null;
    // The file system is built at the first use (`ready`), not here: whether
    // the stored rows fit the base image must be known first, and the
    // image's identity is a digest, which a constructor cannot wait for.
    this.image = null;
    // What `ready` did to bring this sandbox to the present image, until the
    // answer of a request has told the caller.
    this.moved = null;
  }

  // Builds the file system in memory, once. The stored rows name inodes of
  // the base image they were made with. If that is not the present one, the
  // sandbox is moved to it first (`moveRows`), which needs the old image
  // from the bucket; what it was before is kept as a checkpoint. It refuses
  // if the old image cannot be had, and for a sandbox that stored rows
  // before the image was recorded.
  async ready() {
    if (this.image !== null) return;
    const image = imageId();
    // Waiting for the bucket comes first, before the command computes: a
    // wait after long computation is what gets an object reset
    // (specification §7).
    const bytes = await this.imageBytes(image);
    const [{ n }] = [
      ...this.sql.exec("SELECT (SELECT COUNT(*) FROM inodes) + (SELECT COUNT(*) FROM removed) AS n"),
    ];
    const [row] = [...this.sql.exec("SELECT value FROM sandbox_state WHERE key = 'image'")];
    if (Number(n) === 0 || row?.value === image) {
      this.load(bytes);
      this.image = image;
      return;
    }
    if (!row) {
      throw new CheckpointError(
        "image_changed",
        "this sandbox stored its files with another base image, of which there is no record; restore a checkpoint or a backup, or use a new sandbox",
      );
    }
    const from = row.value;
    const oldBytes = await this.imageBytes(from);
    let paths;
    try {
      this.ctx.storage.transactionSync(() => {
        this.checkpoints.insert("stored", {
          name: "before the move to a new image",
          created: Date.now(),
          image: from,
          auto: true,
        });
        paths = this.moveRows(oldBytes, bytes);
        this.recordImage(image);
        this.checkpoints.touch();
        this.load(bytes);
      });
    } catch (e) {
      if (e instanceof CheckpointError) throw e;
      throw new CheckpointError("image_changed", `this sandbox could not be moved to the new base image: ${e.message}`);
    }
    this.image = image;
    this.moved = { from, to: image, paths };
  }

  // The bytes of the base image `identity`, from the bucket, checked
  // against its name. They are not kept: an image is as large as all a
  // sandbox may hold of its own, and is needed only to build a file system.
  async imageBytes(identity) {
    const present = identity === imageId();
    if (!this.backups) {
      throw new CheckpointError(
        present ? "image_missing" : "image_changed",
        "this deployment has no bucket, and the base images are kept in it",
      );
    }
    try {
      return await this.backups.image(identity);
    } catch (e) {
      if (!present || !(e instanceof CheckpointError)) throw e;
      throw new CheckpointError(
        "image_missing",
        "the base image of this deployment is not in the bucket: put it there with worker/put-image.sh",
      );
    }
  }

  // Makes the stored rows, which were made with the image `oldBytes`, rows of
  // the present base image: what they add to the old image, change in it and
  // remove from it is found by path and done again in the present one
  // (`Fs::rebase`; specification §5.8). Returns the number of paths carried
  // over. To be called inside a transaction; afterwards the module holds a
  // file system without host commands, and `load` must follow.
  moveRows(oldBytes, newBytes) {
    const vm = this.vm;
    vmLoad(
      vm,
      oldBytes,
      LIMITS,
      this.sql.exec("SELECT ino FROM removed"),
      this.sql.exec("SELECT ino, data FROM inodes ORDER BY ino, seq"),
      [],
    );
    vmInput(vm, new Uint8Array(oldBytes));
    if (vm.sb_rebase_from() !== 0) throw new Error("the old base image is not valid");
    vmInput(vm, new Uint8Array(newBytes));
    const paths = Number(vm.sb_rebase(LIMITS.fsBytes));
    if (paths < 0) {
      throw new CheckpointError(
        "image_changed",
        paths === -28
          ? "the files of this sandbox do not fit with the new base image: it has less room than the old one"
          : `the files of this sandbox could not be moved to the new base image (error ${-paths})`,
      );
    }
    const { changed, removed } = this.changes();
    this.sql.exec("DELETE FROM inodes");
    this.sql.exec("DELETE FROM removed");
    this.store(changed, removed);
    return paths;
  }

  // Records the base image the stored rows belong to. To be called inside
  // the transaction that stores rows.
  recordImage(image) {
    this.sql.exec("INSERT OR REPLACE INTO sandbox_state (key, value) VALUES ('image', ?)", image);
  }

  input(bytes) {
    vmInput(this.vm, bytes);
  }

  output() {
    return vmOutput(this.vm);
  }

  // The base image, whose bytes are `image`, then what this object has
  // stored on top of it.
  load(image) {
    vmLoad(
      this.vm,
      image,
      LIMITS,
      this.sql.exec("SELECT ino FROM removed"),
      this.sql.exec("SELECT ino, data FROM inodes ORDER BY ino, seq"),
      ["http", "http-body<", "http-get", "pypi", "tool", "checkpoint", "transfer<", "store", "store-put<"],
    );
  }

  // A second file system, holding the checkpoint `id`. It is for reading:
  // nothing done in it is stored, and it has no host commands. A checkpoint
  // made with another base image is shown on that image, as it was.
  async view(id, outputBytes = LIMITS.outputBytes) {
    const made = this.checkpoints.imageOf(id);
    const image = await this.imageBytes(made);
    const { removed, inodes } = this.checkpoints.stored(id);
    const vm = new WebAssembly.Instance(wasmModule, {}).exports;
    vmLoad(vm, image, { ...VIEW_LIMITS, outputBytes }, removed, inodes, []);
    return vm;
  }

  // What changed in the module's file system since it was last asked: the
  // changed inodes as [number, bytes], and the numbers of the removed ones.
  changes() {
    this.vm.sb_changes();
    const r = new Reader(this.output());
    const changed = [];
    for (let n = r.u32(); n > 0; n--) changed.push([Number(r.u64()), r.bytes()]);
    const removed = [];
    for (let n = r.u32(); n > 0; n--) removed.push(Number(r.u64()));
    return { changed, removed };
  }

  // Writes changes as rows. To be called inside a transaction.
  store(changed, removed) {
    for (const [ino, data] of changed) {
      this.sql.exec("DELETE FROM inodes WHERE ino = ?", ino);
      this.sql.exec("DELETE FROM removed WHERE ino = ?", ino);
      for (let seq = 0, at = 0; at < data.length || seq === 0; seq++, at += CHUNK) {
        this.sql.exec(
          "INSERT INTO inodes (ino, seq, data) VALUES (?, ?, ?)",
          ino,
          seq,
          data.slice(at, at + CHUNK),
        );
      }
    }
    for (const ino of removed) {
      this.sql.exec("DELETE FROM inodes WHERE ino = ?", ino);
      this.sql.exec("INSERT OR REPLACE INTO removed (ino) VALUES (?)", ino);
    }
  }

  // The requests a note of `sandbox_state` names, the newest last. A note
  // was one request once, and a row written then is read as that.
  noted(key) {
    const [row] = [...this.sql.exec("SELECT value FROM sandbox_state WHERE key = ?", key)];
    if (!row) return [];
    try {
      const list = JSON.parse(row.value);
      if (Array.isArray(list)) return list;
    } catch {
      // One request, as it was written before.
    }
    return [row.value];
  }

  // Adds the request `id` to a note. The note keeps the last `NOTED`: a
  // request is asked about (`execStored`) right after its object was lost,
  // and the commands of other requests that end before that must not take
  // its place.
  note(key, id) {
    const list = this.noted(key).filter((other) => other !== id);
    list.push(id);
    this.sql.exec("INSERT OR REPLACE INTO sandbox_state (key, value) VALUES (?, ?)", key, JSON.stringify(list.slice(-NOTED)));
  }

  // Stores what the last command changed, as one transaction; and with it
  // what came of the command (`ran`), if the command has a key that is kept.
  persist(ran) {
    const { changed, removed } = this.changes();
    const changes = changed.length + removed.length > 0;
    const kept = ran !== undefined && this.guestRequest !== null && this.guestUntil !== null;
    if (!changes && !kept) return;
    this.ctx.storage.transactionSync(() => {
      if (changes) {
        this.store(changed, removed);
        this.recordImage(this.image);
        // Which request these changes are of: `execStored`.
        if (this.guestRequest) this.note("last_exec", this.guestRequest);
        // An automatic checkpoint is due only after a change.
        this.checkpoints.touch();
      }
      if (kept) {
        const { rawStdout, rawStderr, ...rest } = ran;
        this.sql.exec(
          "INSERT OR REPLACE INTO kept (id, until, result) VALUES (?, ?, ?)",
          this.guestRequest,
          this.guestUntil,
          JSON.stringify(rest),
        );
        for (const [stream, data] of [rawStdout, rawStderr].entries()) {
          this.sql.exec("INSERT OR REPLACE INTO kept_output (id, stream, data) VALUES (?, ?, ?)", this.guestRequest, stream, data);
        }
        // A key is kept past its time, and not for ever: no command is run
        // after its time, so a key that is dropped is never run again by
        // a caller that gave the time with it. The door gives a time
        // itself at every request: there a key is good for that long.
        const past = Date.now() - EXEC_KEPT_MS;
        this.sql.exec("DELETE FROM kept_output WHERE id IN (SELECT id FROM kept WHERE until < ?)", past);
        this.sql.exec("DELETE FROM kept WHERE until < ?", past);
      }
    });
  }

  // What came of the command of the key `id`, if it is kept: its answer
  // again. `{unknown}` if the command came to act outside the sandbox and
  // nothing of its end is stored.
  execKept(id) {
    const [row] = [...this.sql.exec("SELECT result FROM kept WHERE id = ?", id)];
    if (!row) return null;
    if (row.result === null) return { unknown: true };
    const [rawStdout, rawStderr] = [...this.sql.exec("SELECT data FROM kept_output WHERE id = ? ORDER BY stream", id)].map(
      (output) => new Uint8Array(output.data),
    );
    return { ...this.shown({ ...JSON.parse(row.result), rawStdout, rawStderr }), again: true };
  }

  // A command the guest runs and this object carries out. It answers with
  // [exit code, standard output, standard error].
  async hostCommand(name, argv, cwd, stdin) {
    // A command that changes what the bucket keeps is noted first, and the
    // note stored: the same command again would not find what the first run
    // found, so the Worker does not run it again (`execRoute`). Requests to
    // other systems that change something need `allowWrites`, which says
    // the same of the whole command.
    if (CHANGES(name, argv) && this.guestRequest && !this.guestChanged) {
      this.note("changed_exec", this.guestRequest);
      await this.ctx.storage.sync();
      this.guestChanged = true;
    }
    if (name === "tool") return this.toolCommand(argv);
    if (name === "checkpoint") return this.checkpointCommand(argv, cwd);
    if (name === "transfer") return this.transferCommand(argv, stdin);
    // Requests to other systems (http.js), within what this command's
    // request allows (`guestHttp`, set by `exec`).
    if (name === "http" || name === "http-body" || name === "http-get") {
      const state = this.guestHttp ?? { hosts: [], secrets: {}, allowWrites: false, used: 0 };
      return httpCommand(name === "http-get" ? ["http", "get", ...argv.slice(1)] : argv, stdin, state);
    }
    // The store (store.js), with the count of what this command has read.
    if (name === "store" || name === "store-put") {
      return storeCommand(argv, stdin, {
        store: this.kept,
        sandbox: this.guestName,
        read: this.guestStore ?? { used: 0, limit: 0 },
      });
    }
    if (name === "pypi") return pypiCommand(argv, this.guestHttp ?? { hosts: [], secrets: {}, allowWrites: false, used: 0 });
    return [127, "", `${name}: not a command of this sandbox\n`];
  }

  // The guest's `checkpoint` command, which reads and changes nothing:
  //   checkpoint                 the checkpoints, one per line
  //   checkpoint ls ID [PATH]    lists a directory as it was in a checkpoint
  //   checkpoint cat ID PATH...  prints files as they were in a checkpoint
  // A path that does not start with / is taken from the working directory of
  // the command. Making and restoring checkpoints is for the caller: a
  // restore would replace the file system under the running command.
  async checkpointCommand(argv, cwd) {
    const usage = "usage: checkpoint | checkpoint ls ID [PATH] | checkpoint cat ID PATH...\n";
    if (argv.length === 1 || (argv.length === 2 && argv[1] === "list")) {
      const lines = this.checkpoints
        .list()
        .map(
          (c) =>
            `${c.id}\t${c.auto ? "auto" : "manual"}\t${new Date(c.created).toISOString()}\t${c.bytes}\t${c.name}\n`,
        );
      return [0, lines.join(""), ""];
    }
    const [, action, number, ...paths] = argv;
    if (!["ls", "cat"].includes(action) || !/^\d+$/.test(number ?? "")) return [2, "", usage];
    if (action === "cat" && paths.length === 0) return [2, "", usage];
    if (paths.length === 0) paths.push(".");
    const absolute = paths.map((path) => (path.startsWith("/") ? path : `${cwd}/${path}`));
    try {
      const vm = await this.view(Number(number), VIEW_BYTES);
      const r = await this.run(
        {
          // BusyBox by its own path: the checkpoint may lack /bin/cat.
          argv: ["/bin/busybox", ...(action === "ls" ? ["ls", "-la", "--"] : ["cat", "--"]), ...absolute],
          cwd: "/",
          maxInstructions: VIEW_INSTRUCTIONS,
        },
        vm,
      );
      if (r.truncated) {
        return [1, "", `checkpoint: more than ${VIEW_BYTES >> 20} MiB: read it in pieces, or restore the checkpoint\n`];
      }
      return [r.code, r.rawStdout, r.rawStderr];
    } catch (e) {
      return [1, "", `checkpoint: ${e.message}\n`];
    }
  }

  // The guest's `transfer` command, for files that leave or enter the sandbox
  // (transfers.js):
  //   transfer               the transfers, one per line: name, bytes, time
  //   transfer put NAME      stores standard input as NAME
  //   transfer get NAME      prints NAME
  //   transfer rm NAME       deletes NAME
  async transferCommand(argv, stdin) {
    const usage = "usage: transfer | transfer put NAME < file | transfer get NAME | transfer rm NAME\n";
    if (!this.transfers) return [1, "", "transfer: this deployment has no bucket for transfers\n"];
    const [, action, name] = argv;
    try {
      if (argv.length === 1 || (argv.length === 2 && action === "list")) {
        const lines = (await this.transfers.list(this.guestName)).map(
          (t) => `${t.name}\t${t.bytes}\t${new Date(t.uploaded).toISOString()}\n`,
        );
        return [0, lines.join(""), ""];
      }
      if (argv.length !== 3 || !["put", "get", "rm"].includes(action)) return [2, "", usage];
      if (action === "put") {
        const done = await this.transfers.put(this.guestName, name, stdin);
        return [0, "", `transfer: ${done.name}: ${done.bytes} bytes\n`];
      }
      if (action === "get") return [0, await this.transfers.get(this.guestName, name), ""];
      await this.transfers.remove(this.guestName, name);
      return [0, "", ""];
    } catch (e) {
      // A refusal, or a bucket that cannot be reached: the command fails, the
      // sandbox goes on.
      return [1, "", `transfer: ${e.message}\n`];
    }
  }

  // The guest's `tool` command:
  //   tool                  the tools that can be called, one per line
  //   tool --schema NAME    a tool's description and arguments, as JSON
  //   tool NAME [JSON]      calls it; prints the provider's answer as JSON
  async toolCommand(argv) {
    const usage = "usage: tool | tool --schema NAME | tool NAME ['{json arguments}']\n";
    if (argv.length === 1 || argv[1] === "--list") {
      const lines = this.tools.list(this.guestGrants).map((t) => `${t.name}\t${t.kind}\t${t.description}\n`);
      return [0, lines.join(""), lines.length ? "" : "tool: this command was given no grants\n"];
    }
    if (argv[1] === "--schema") {
      const t = this.tools.list(this.guestGrants).find((t) => t.name === argv[2]);
      return t ? [0, `${JSON.stringify(t, null, 2)}\n`, ""] : [1, "", `tool: no tool "${argv[2]}"\n`];
    }
    if (argv[1].startsWith("-") || argv.length > 3) return [2, "", usage];
    let args = {};
    if (argv.length === 3) {
      try {
        args = JSON.parse(argv[2]);
      } catch {
        return [2, "", "tool: the arguments are not JSON\n"];
      }
    }
    try {
      const r = await this.tools.call(argv[1], args, {
        grants: this.guestGrants,
        origin: "guest",
        allowWrites: this.guestWrites,
      });
      // A picture goes out as it is, a page as its text, anything else as JSON.
      const out =
        (r.ok ? (r.binary ?? r.plain) : undefined) ??
        (r.body !== undefined ? `${JSON.stringify(r.body)}\n` : (r.text ?? ""));
      return [r.ok ? 0 : 1, out, r.ok ? "" : `tool: ${argv[1]}: status ${r.status}\n`];
    } catch (e) {
      if (!(e instanceof ToolError)) throw e;
      return [1, "", `tool: ${e.message}\n`];
    }
  }

  toolList() {
    return { ok: true, tools: this.tools.list() };
  }

  callList(limit) {
    return { ok: true, calls: this.tools.calls(limit) };
  }

  // A tool call from outside. The caller holds the Worker's secret and decides
  // for itself whether a change is wanted, so changes are allowed.
  async callTool(tool, args, grants) {
    try {
      const result = await this.tools.call(tool, args, {
        grants: readGrants(grants),
        origin: "api",
        allowWrites: true,
      });
      // A picture travels in JSON as base64; `plain` is for the guest only.
      const { binary, plain, ...rest } = result;
      if (binary) {
        let s = "";
        for (let i = 0; i < binary.length; i += 0x8000) {
          s += String.fromCharCode(...binary.subarray(i, i + 0x8000));
        }
        rest.body = { ...rest.body, png_base64: btoa(s) };
      }
      return { ok: true, result: rest };
    } catch (e) {
      if (!(e instanceof ToolError)) throw e;
      return { ok: false, error: { code: e.code, message: e.message } };
    }
  }

  // Runs `work` when everything asked of this sandbox before it has ended:
  // commands, and the checkpoint actions, run one after another.
  serial(work) {
    const result = this.queue.then(work);
    this.queue = result.catch(() => {});
    return result;
  }

  // Runs a shell command. With `checkpoint`, runs it on the file system of
  // that checkpoint, of which nothing is kept and which has no host commands.
  //
  // With `until`, a time in milliseconds by which the caller takes an
  // answer, the identifier `id` is a key: what came of the command is kept
  // under it, in the write of what the command changed, until that time is
  // well past. The same key again is answered with the first result
  // (`again`), and the command is not run a second time; a key whose command
  // was lost after it acted outside the sandbox is `unknown_exec`, and a
  // command that comes after its time `too_late`.
  exec(request, sandbox, id = null) {
    let grants;
    try {
      grants = readGrants(request.grants);
    } catch (e) {
      if (!(e instanceof ToolError)) throw e;
      return { ok: false, error: { code: e.code, message: e.message } };
    }
    return this.serial(async () => {
      let rebased;
      try {
        await this.ready();
        rebased = this.takeMoved();
        if (request.checkpoint !== undefined) {
          const result = await this.run(request, await this.view(request.checkpoint));
          return { ...this.shown(result), checkpoint: request.checkpoint, ...rebased };
        }
      } catch (e) {
        if (!(e instanceof CheckpointError)) throw e;
        return { ok: false, error: { code: e.code, message: e.message }, ...rebased };
      }
      const keyed = id !== null && Number.isFinite(request.until);
      if (keyed) {
        const kept = this.execKept(id);
        if (kept?.unknown) {
          return { ok: false, error: { code: "unknown_exec", message: "the command was lost after it acted outside the sandbox: what came of it is not known" } };
        }
        if (kept) return { ...kept, ...rebased };
        if (request.until < Date.now()) {
          return { ok: false, error: { code: "too_late", message: "the time of the command has passed" } };
        }
      }
      const made = this.checkpoints.automatic(this.image, autoOf(this.env));
      this.guestUntil = keyed ? request.until : null;
      this.guestGrants = grants;
      this.guestWrites = request.allowWrites === true;
      this.guestName = sandbox;
      this.guestRequest = id;
      this.guestOutside = false;
      this.guestChanged = false;
      // What the command `http` may do in this command: the deployment's
      // hosts, the headers the caller sent for some of them, which like
      // grants live for this request and are not stored, and a count.
      this.guestHttp = {
        hosts: hostList(this.env.ALLOWED_HOSTS),
        secrets: request.http?.headers ?? {},
        allowWrites: this.guestWrites,
        used: 0,
      };
      // What the command has read from the store, and may read (contract 03).
      this.guestStore = { used: 0, limit: megabytes(this.env.STORE_READ_MB, DEFAULT_READ_MB) };
      try {
        // Nothing may follow that waits and then writes to storage: in a
        // new object, after a command of some seconds, that was answered
        // with a reset (specification §7).
        const result = { ...this.shown(await this.run(request)), ...rebased, files: this.files() };
        // The number of the automatic checkpoint made before the command.
        return made ? { ...result, autoCheckpoint: made.id } : result;
      } finally {
        this.guestGrants = {};
        this.guestWrites = false;
        this.guestName = null;
        this.guestRequest = null;
        this.guestUntil = null;
        this.guestHttp = null;
        this.guestStore = null;
      }
    });
  }

  // What is known of the command of request `id`: whether its changes were
  // stored, and whether it had come to its first host command (`run`), after
  // which it may have acted outside the sandbox, and whether it had come to
  // a host command that changes what the bucket keeps (`changed`), which
  // the same command again would not find as the first run did. For the
  // Worker, after an object was restarted under that request.
  execStored(id) {
    return this.serial(() => {
      // A command with a key has a row of its own, which no other
      // command writes over.
      const [kept] = [...this.sql.exec("SELECT result FROM kept WHERE id = ?", id)];
      return {
        stored: this.noted("last_exec").includes(id) || (kept !== undefined && kept.result !== null),
        outside: this.noted("outside_exec").includes(id) || (kept !== undefined && kept.result === null),
        changed: this.noted("changed_exec").includes(id),
      };
    });
  }

  // How full the file system is, in bytes, the image's content counted in.
  // For the caller: work that needs more belongs elsewhere (contract 01, §8).
  files() {
    return { used: Number(this.vm.sb_fs_used()), limit: Number(LIMITS.fsBytes) };
  }

  // An action of the file routes, between two commands, on the file system
  // as the last command left it.
  fileAction(path, work) {
    return this.serial(async () => {
      try {
        if (typeof path !== "string" || !path.startsWith("/") || path.includes("\0") || path.length > 4096) {
          throw new CheckpointError("invalid_path", '"path" must be an absolute path, as /work/notes.txt');
        }
        await this.ready();
        return { ok: true, ...this.takeMoved(), ...work() };
      } catch (e) {
        if (!(e instanceof CheckpointError)) throw e;
        return { ok: false, error: { code: e.code, message: e.message } };
      }
    });
  }

  // Throws the error of a route for what a file function of the module
  // answered, unless that is 0.
  fileDone(code, path) {
    if (code === 0) return;
    const [name, message] = FILE_ERRORS[-code] ?? ["invalid_path", `error ${-code}`];
    throw new CheckpointError(name, `${path}: ${message}`);
  }

  // The bytes of a file.
  // `most`: what the caller takes at most, if that is less.
  fileRead(path, most = MAX_FILE_BYTES) {
    return this.fileAction(path, () => {
      this.input(encoder.encode(path));
      this.fileDone(this.vm.sb_file_read(), path);
      const bytes = this.output();
      if (bytes.length > Math.min(most, MAX_FILE_BYTES)) {
        throw new CheckpointError("too_large", `${path}: the routes read at most ${MAX_FILE_BYTES >> 20} MiB; take it in parts with a command`);
      }
      return { bytes };
    });
  }

  // What a directory holds, in name order.
  fileList(path) {
    return this.fileAction(path, () => {
      this.input(encoder.encode(path));
      this.fileDone(this.vm.sb_file_list(), path);
      const r = new Reader(this.output());
      const entries = [];
      for (let n = r.u32(); n > 0; n--) {
        const name = r.string();
        const mode = r.u32();
        const bytes = Number(r.u64());
        const modified = Number(r.u64() / 1_000_000n);
        entries.push({ name, type: FILE_TYPES[mode & 0o170000] ?? "other", mode: (mode & 0o7777).toString(8), bytes, modified });
      }
      return { path, entries };
    });
  }

  // Makes or replaces a file, and stores the change like a command's. An
  // automatic checkpoint that is due is made first, as before a command.
  fileWrite(path, bytes, mode) {
    return this.fileAction(path, () => {
      const made = this.checkpoints.automatic(this.image, autoOf(this.env));
      this.input(new Writer().string(path).bytes(bytes).finish());
      const code = this.vm.sb_file_write(mode ?? 0xffffffff, BigInt(Date.now()) * 1_000_000n);
      // Also after a refusal: memory and the stored rows stay the same.
      this.persist();
      this.fileDone(code, path);
      return { file: { path, bytes: bytes.length }, files: this.files(), ...(made ? { autoCheckpoint: made.id } : {}) };
    });
  }

  // Removes a file, a link or an empty directory.
  fileRemove(path) {
    return this.fileAction(path, () => {
      const made = this.checkpoints.automatic(this.image, autoOf(this.env));
      this.input(encoder.encode(path));
      const code = this.vm.sb_file_remove(BigInt(Date.now()) * 1_000_000n);
      this.persist();
      this.fileDone(code, path);
      return { removed: path, files: this.files(), ...(made ? { autoCheckpoint: made.id } : {}) };
    });
  }

  // Deletes the sandbox: its backups, its transfers and its store in the
  // bucket, then everything this object has stored, its checkpoints
  // included. It cannot be undone. The object is then as one never used,
  // and a later command under the same name starts from the image. The
  // bucket comes first: if that fails, the sandbox is still whole, and the
  // request can be sent again.
  destroy(sandbox) {
    return this.serial(async () => {
      const checkpoints = this.checkpoints.list().length;
      const backups = this.backups ? await this.backups.removeAll(sandbox) : 0;
      const transfers = this.transfers ? await this.transfers.removeAll(sandbox) : 0;
      const stored = this.kept ? await this.kept.removeAll(sandbox) : 0;
      await this.ctx.storage.deleteAll();
      this.image = null;
      this.moved = null;
      this.begin();
      return { ok: true, deleted: { checkpoints, backups, transfers, stored } };
    });
  }

  // `{rebased}` if this sandbox was moved to a new base image since a caller
  // was last told, for the answer of the request that caused the move.
  takeMoved() {
    const moved = this.moved;
    this.moved = null;
    return moved ? { rebased: moved } : {};
  }

  // The result of a command as the caller gets it: output as text.
  shown({ rawStdout, rawStderr, ...rest }) {
    return { ...rest, stdout: decoder.decode(rawStdout), stderr: decoder.decode(rawStderr) };
  }

  // A checkpoint action, between two commands. `work` is given the identity
  // of the base image.
  checkpointAction(work) {
    return this.serial(async () => {
      const image = imageId();
      try {
        return { ok: true, ...(await work(image)) };
      } catch (e) {
        if (!(e instanceof CheckpointError)) throw e;
        return { ok: false, error: { code: e.code, message: e.message } };
      }
    });
  }

  needBackups() {
    if (!this.backups) {
      throw new CheckpointError("not_available", "this deployment has no bucket for backups");
    }
    return this.backups;
  }

  // Keeps the file system as it is after the last command, and stores a
  // backup of it under the sandbox's name `sandbox` if there is a bucket. A
  // backup that fails leaves the checkpoint, and says so in `backupError`.
  checkpointCreate(name, sandbox) {
    return this.checkpointAction(async (image) => {
      // The rows must be this image's before they are kept under its name.
      await this.ready();
      const rebased = this.takeMoved();
      let checkpoint = this.checkpoints.create(name, image);
      if (!this.backups) return { checkpoint, ...rebased };
      try {
        const backup = await this.backups.upload(
          sandbox,
          checkpoint,
          image,
          // The image is in the bucket already: it was read from there.
          null,
          this.checkpoints.parts(checkpoint.id),
        );
        checkpoint = this.checkpoints.setBackup(checkpoint.id, backup);
        return { checkpoint, ...rebased };
      } catch (e) {
        return { checkpoint, backupError: e.message, ...rebased };
      }
    });
  }

  checkpointList() {
    return this.checkpointAction(() => ({
      checkpoints: this.checkpoints.list(),
      automatic: autoOf(this.env),
      backups: this.backups !== null,
    }));
  }

  // The backups the bucket holds under the name `sandbox`. `moves` says that
  // a backup was made with another base image than the one in use, so that
  // restoring it moves it to this one. (`usable` is from the time when such
  // a backup was refused.)
  backupList(sandbox) {
    return this.checkpointAction(async (image) => ({
      backups: (await this.needBackups().list(sandbox)).map(({ image: made, ...rest }) => ({
        ...rest,
        usable: true,
        moves: made !== image,
      })),
    }));
  }

  // Puts a checkpoint's file system in the place of the present one, in the
  // database and in memory. If the rebuilding fails, the stored rows are left
  // as they were and memory is rebuilt from them.
  //
  // With `backup`, the checkpoint is first fetched from the bucket, unless it
  // is here already: from the backups of `from`, or of this sandbox.
  checkpointRestore({ id, backup, from }, sandbox) {
    return this.checkpointAction(async (image) => {
      if (backup !== undefined) {
        const backups = this.needBackups();
        const source = from ?? sandbox;
        const own = source === sandbox;
        const here = own ? this.checkpoints.findBackup(backup) : undefined;
        if (here) {
          id = here.id;
        } else {
          const manifest = await backups.manifest(source, backup);
          this.checkpoints.importBegin();
          for await (const part of backups.parts(source, manifest)) this.checkpoints.importPart(part);
          // A checkpoint taken from another sandbox's backup is a copy: the
          // backup stays the other sandbox's, to keep or to delete.
          id = this.checkpoints.importEnd({ ...manifest, backup: own ? backup : null }).id;
        }
      }
      // A checkpoint made with another base image is moved to this one as
      // it is restored; the checkpoint itself stays as it was made.
      const made = this.checkpoints.imageOf(id);
      const bytes = await this.imageBytes(image);
      const oldBytes = made === image ? null : await this.imageBytes(made);
      // A restore needs no file system to start from, so it is also the way
      // back for a sandbox whose own rows cannot be used.
      const loaded = this.image !== null;
      try {
        let paths;
        const checkpoint = this.checkpoints.restore(id, () => {
          if (oldBytes) paths = this.moveRows(oldBytes, bytes);
          this.recordImage(image);
          this.load(bytes);
        });
        this.image = image;
        this.moved = null;
        return oldBytes ? { checkpoint, rebased: { from: made, to: image, paths } } : { checkpoint };
      } catch (e) {
        // The rows are as they were; the module may not be.
        if (loaded) this.load(bytes);
        throw e;
      }
    });
  }

  // Deletes a checkpoint, and its backup.
  checkpointDelete(id, sandbox) {
    return this.checkpointAction(async () => {
      const checkpoint = this.checkpoints.remove(id);
      if (!checkpoint.backup || !this.backups) return { checkpoint };
      try {
        await this.backups.remove(sandbox, checkpoint.backup);
        return { checkpoint };
      } catch (e) {
        return { checkpoint, backupError: e.message };
      }
    });
  }

  // Runs a command in `vm` to its end: `cmd` by the shell, or `argv` as it
  // is. In the sandbox's own file system (`vm` left out) the guest may use
  // host commands, and what it changed is stored; in another, neither.
  async run({ cmd, argv, stdin = "", maxInstructions = 2_000_000_000, cwd = "/work", env }, vm = this.vm) {
    const live = vm === this.vm;
    // The wall clock the guest starts with. It cannot time the command: on
    // Cloudflare the clock stands still while a Worker computes.
    const started = Date.now();
    const request = new Writer()
      .strings(argv ?? ["/bin/sh", "-c", String(cmd)])
      .strings(
        env ?? ["PATH=/usr/local/bin:/usr/bin:/bin", "HOME=/root", "USER=root", "LANG=C.UTF-8"],
      )
      .string(cwd)
      .string(stdin)
      .u64(maxInstructions)
      .u64(BigInt(started) * 1_000_000n)
      .u64(crypto.getRandomValues(new BigUint64Array(1))[0])
      .finish();
    vmInput(vm, request);
    const errno = vm.sb_start();
    if (errno !== 0) throw new Error(`cannot start the command: error ${-errno}`);

    for (;;) {
      const state = vm.sb_step(SLICE);
      if (state === 0) {
        // Go on at once, without a return to the event loop. On Cloudflare a
        // newly made object that returned to it in a command was reset
        // before it could store the command's changes, and the command was
        // lost (specification §7). The cost: while a command computes, the
        // object hears nothing else, a deployment included. It still returns
        // to the event loop for a host command, below.
        continue;
      } else if (state === 2) {
        const r = new Reader(vmOutput(vm));
        const id = r.u32();
        const name = r.string();
        const args = [];
        for (let n = r.u32(); n > 0; n--) args.push(r.string());
        const from = r.string();
        const stdin = r.bytes();
        if (live && this.guestRequest && !this.guestOutside) {
          // Before the first host command of a command, a note in storage
          // that the command is about to act outside the sandbox, and a wait
          // until it is stored. On Cloudflare an object is often restarted
          // at its first wait after seconds of computation, once in its
          // life, and what it writes after that wait is refused
          // (specification §7). This write is that write: the restart, if
          // it comes, comes here, before anything outside was done, and the
          // Worker runs the command again whatever it is (`execRoute`). With
          // the note stored, a later restart finds it, and the Worker does
          // not repeat a command that may have changed something elsewhere.
          // A return to the event loop comes first, and a real one, by a
          // timer: it is a write after that which is refused. Waiting for
          // storage alone (`sync`) is not one, and the note was then stored
          // and the restart came after the request (measured, 17 December
          // 2026: 18 of 20 without the timer, 0 of 40 with it).
          await scheduler.wait(1);
          this.note("outside_exec", this.guestRequest);
          if (this.guestRequest !== null && this.guestUntil !== null) {
            this.sql.exec("INSERT OR REPLACE INTO kept (id, until, result) VALUES (?, ?, NULL)", this.guestRequest, this.guestUntil);
          }
          await this.ctx.storage.sync();
          this.guestOutside = true;
        }
        const [code, out, err] = live
          ? await this.hostCommand(name, args, from, stdin)
          : [126, "", `${name}: not available here\n`];
        const bytes = (v) => (typeof v === "string" ? encoder.encode(v) : v);
        vmInput(vm, new Writer().bytes(bytes(out)).bytes(bytes(err)).finish());
        vm.sb_host_reply(id, code);
      } else if (state === 1) {
        const r = new Reader(vmOutput(vm));
        const kind = ["exited", "signaled", "timeout", "deadlock"][r.u32()];
        const code = r.u32();
        const truncated = r.u32() !== 0;
        const instructions = Number(r.u64());
        const peakMemory = Number(r.u64());
        const rawStdout = r.bytes();
        const rawStderr = r.bytes();
        const ran = {
          status: kind,
          code: kind === "exited" ? code : kind === "signaled" ? 128 + code : 124,
          rawStdout,
          rawStderr,
          truncated,
          instructions,
          peakMemory,
        };
        if (live) this.persist(ran);
        return ran;
      }
    }
  }
}

// Whether the request carries the secret of this deployment. Without a
// configured secret nothing is allowed.
async function authorized(request, env) {
  const expected = env.SANDBOX_TOKEN;
  const given = (request.headers.get("Authorization") ?? "").replace(/^Bearer /, "");
  if (!expected || !given) return false;
  // Digests have one length, so the comparison leaks neither length nor content.
  const [x, y] = await Promise.all(
    [expected, given].map((v) => crypto.subtle.digest("SHA-256", encoder.encode(v))),
  );
  return crypto.subtle.timingSafeEqual(x, y);
}

// The HTTP status for an error code of tools.js.
const STATUS = {
  unknown_tool: 404,
  invalid_arguments: 400,
  invalid_grants: 400,
  writes_not_allowed: 403,
  not_granted: 403,
  host_not_allowed: 403,
  browser_budget_spent: 429,
  search_budget_spent: 429,
  not_available: 404,
  result_too_large: 413,
  provider_unreachable: 502,
  no_checkpoint: 404,
  too_many_checkpoints: 409,
  image_changed: 409,
  image_missing: 503,
  unknown_exec: 409,
  too_late: 408,
  no_backup: 404,
  invalid_backup: 502,
  no_transfer: 404,
  too_large: 413,
  too_many_transfers: 409,
  no_stored: 404,
  store_full: 507,
  too_many_stored: 409,
  length_required: 411,
  no_file: 404,
  not_a_directory: 400,
  is_a_directory: 400,
  invalid_path: 400,
  no_room: 507,
  not_empty: 409,
};

function reply(answer) {
  return Response.json(answer, { status: answer.ok ? 200 : (STATUS[answer.error.code] ?? 500) });
}

// Takes a base image into the bucket: `PUT /image` with the image as the
// body (`worker/put-image.sh`). An image is stored under its SHA-256, so the
// name cannot lie about the content, and one that is there is not written
// again. The answer says whether it is this deployment's image.
const MAX_IMAGE_BYTES = 64 << 20;
async function imageRoute(request, env) {
  if (!env.BACKUPS) {
    return reply({ ok: false, error: { code: "not_available", message: "this deployment has no bucket" } });
  }
  if (Number(request.headers.get("content-length")) > MAX_IMAGE_BYTES) {
    return reply({
      ok: false,
      error: { code: "too_large", message: `an image is at most ${MAX_IMAGE_BYTES >> 20} MiB` },
    });
  }
  const bytes = await request.arrayBuffer();
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  const image = [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
  await new Backups({ bucket: env.BACKUPS }).keepImage(image, bytes);
  return reply({ ok: true, image, bytes: bytes.byteLength, present: image === imageId() });
}

// Runs a command, and runs it again if the sandbox's object was restarted
// under it before the command's changes were stored.
//
// On Cloudflare an object that computed for seconds, then waited (for the
// bucket, a tool, a page), then wrote to its storage is sometimes answered
// with "Durable Object reset because its code was updated", with no
// deployment near (specification §7). The object is then started again from
// what it had stored. Each request has an identifier, stored with the
// command's changes, so that afterwards it is known which of two things
// happened:
//
// - the changes were not stored: the command left nothing in the sandbox,
//   and it is run again, up to twice. Not if it was allowed to change data
//   on other systems (`allowWrites`) and had come to a host command, the
//   only way to do so, nor if it had come to one that changes what the
//   bucket keeps of the sandbox (`transfer put`, `transfer rm`, `store-put`,
//   `store rm`), which needs no such leave: its caller is told, and decides. A command notes in
//   storage that it has come that far before its first host command (`run`),
//   and that note is where a restart shows itself, so that most restarts
//   come before anything was done outside;
// - the changes were stored, and only the answer was lost: the caller is
//   told so, and must not run the command again.
//
// With a key of the caller (the header `Idempotency-Key`) the sandbox keeps
// what came of the command under it, and the same request again, by this
// loop or by the caller, is answered with the first result (`again`), for
// `EXEC_KEY_MS` and a minute: after them the key is forgotten and names a
// new command.
async function execRoute(env, ctx, name, body, key) {
  const id = key === null ? crypto.randomUUID() : `key.${key}`;
  // `until` is this Worker's to say: a body from outside names none.
  const { until: _, ...plain } = body ?? {};
  const asked = key === null ? plain : { ...plain, until: Date.now() + EXEC_KEY_MS };
  for (let attempt = 0; ; attempt++) {
    // A new stub each time: one that failed stays broken.
    const sandbox = () => env.SANDBOX.get(env.SANDBOX.idFromName(name));
    try {
      const result = await sandbox().exec(asked, name, id);
      if (result.error?.code) return reply(result);
      return Response.json(attempt > 0 ? { ...result, attempts: attempt + 1 } : result);
    } catch (e) {
      if (!(e.retryable === true && e.overloaded !== true)) throw e;
      // The sandbox knows the key: it answers with what came of the first
      // run, runs what left nothing, and says what it does not know.
      if (key !== null && attempt < 2) continue;
      const { stored, outside, changed } = await sandbox().execStored(id);
      // Run again what stored nothing and cannot have changed anything
      // elsewhere: it never came to a host command, or it may not write
      // and came to none that changes what the bucket keeps.
      if (!stored && (!outside || (body.allowWrites !== true && !changed)) && attempt < 2) continue;
      return Response.json(
        {
          ok: false,
          error: {
            code: "sandbox_restarted",
            message: stored
              ? "the sandbox was restarted after the command ran: what the command changed is stored, its output is lost; do not run it again"
              : "the sandbox was restarted while the command ran: nothing the command changed in the sandbox is stored, but it may have changed data on other systems, or the sandbox's transfers or store",
            stored,
            retryable: !stored,
          },
        },
        { status: 503 },
      );
    }
  }
}

// Sends `work` to the sandbox's object, and again if the object was
// restarted under it. For requests that give the same result when repeated:
// writing a file, removing one, deleting the sandbox.
async function repeated(env, name, work) {
  for (let attempt = 0; ; attempt++) {
    try {
      // A new stub each time: one that failed stays broken.
      return await work(env.SANDBOX.get(env.SANDBOX.idFromName(name)));
    } catch (e) {
      if (!(e.retryable === true && e.overloaded !== true) || attempt >= 2) throw e;
      await new Promise((resolve) => setTimeout(resolve, 500 * (attempt + 1)));
    }
  }
}

// The file routes: a file of the sandbox read, written or removed, and a
// directory listed, without a command.
async function fileRoute(key, name, url, request, env) {
  const path = url.searchParams.get("path") ?? undefined;
  switch (key) {
    case "GET file": {
      const answer = await env.SANDBOX.get(env.SANDBOX.idFromName(name)).fileRead(path);
      if (!answer.ok) return reply(answer);
      return new Response(answer.bytes, { headers: { "content-type": "application/octet-stream" } });
    }
    case "GET files":
      return reply(await env.SANDBOX.get(env.SANDBOX.idFromName(name)).fileList(path ?? "/work"));
    case "PUT file": {
      const given = url.searchParams.get("mode");
      if (given !== null && !/^[0-7]{3,4}$/.test(given)) {
        return reply({ ok: false, error: { code: "invalid_arguments", message: '"mode" is permission bits in octal, as 644 or 755' } });
      }
      // Refused by its declared length before it is read.
      if (Number(request.headers.get("content-length")) > MAX_FILE_BYTES) {
        return reply({ ok: false, error: { code: "too_large", message: `the routes write at most ${MAX_FILE_BYTES >> 20} MiB` } });
      }
      const bytes = new Uint8Array(await request.arrayBuffer());
      if (bytes.length > MAX_FILE_BYTES) {
        return reply({ ok: false, error: { code: "too_large", message: `the routes write at most ${MAX_FILE_BYTES >> 20} MiB` } });
      }
      const mode = given === null ? undefined : parseInt(given, 8);
      return reply(await repeated(env, name, (sandbox) => sandbox.fileWrite(path, bytes, mode)));
    }
    case "DELETE file":
      return reply(await repeated(env, name, (sandbox) => sandbox.fileRemove(path)));
    default:
      return new Response("not found; see worker/src/index.js\n", { status: 404 });
  }
}

// Deletes a sandbox and what the bucket holds under its name.
async function deleteRoute(name, env) {
  return reply(await repeated(env, name, (sandbox) => sandbox.destroy(name)));
}

// The store's routes. They go to the bucket and not through the sandbox's
// object: a body is passed on as it arrives, in either direction, so an
// object may be larger than a sandbox could hold.
async function storeRoute(key, sandbox, url, request, env) {
  const store = storeOf(env);
  if (!store) {
    return reply({ ok: false, error: { code: "not_available", message: "this deployment has no bucket for a store" } });
  }
  const name = url.searchParams.get("name") ?? undefined;
  try {
    switch (key) {
      case "GET store": {
        if (name === undefined) return reply({ ok: true, ...(await store.usage(sandbox)) });
        const found = await store.open(sandbox, name, url.searchParams.get("offset") ?? 0, url.searchParams.get("length") ?? undefined);
        return new Response(found.body ?? "", {
          headers: {
            "content-type": "application/octet-stream",
            "content-length": String(found.length),
            "x-store-size": String(found.size),
            "x-store-offset": String(found.offset),
          },
        });
      }
      case "PUT store": {
        const length = request.headers.get("content-length");
        if (length === null || !request.body) {
          return reply({ ok: false, error: { code: "length_required", message: "the request needs a body and its Content-Length" } });
        }
        return reply({ ok: true, stored: await store.put(sandbox, name, request.body, length) });
      }
      case "DELETE store":
        return reply({ ok: true, stored: await store.remove(sandbox, name) });
      default:
        return new Response("not found; see worker/src/index.js\n", { status: 404 });
    }
  } catch (e) {
    if (!(e instanceof CheckpointError)) throw e;
    return reply({ ok: false, error: { code: e.code, message: e.message } });
  }
}

async function transferRoute(key, sandbox, name, request, env) {
  if (!env.BACKUPS) {
    return reply({
      ok: false,
      error: { code: "not_available", message: "this deployment has no bucket for transfers" },
    });
  }
  const transfers = transfersOf(env);
  try {
    switch (key) {
      case "GET transfers":
        return reply({ ok: true, transfers: await transfers.list(sandbox) });
      case "PUT transfer": {
        // Refused by its declared length before it is read.
        if (Number(request.headers.get("content-length")) > MAX_TRANSFER_BYTES) {
          return reply({
            ok: false,
            error: { code: "too_large", message: `a transfer holds at most ${MAX_TRANSFER_BYTES >> 20} MiB` },
          });
        }
        const bytes = new Uint8Array(await request.arrayBuffer());
        return reply({ ok: true, transfer: await transfers.put(sandbox, name, bytes) });
      }
      case "GET transfer":
        return new Response(await transfers.get(sandbox, name), {
          headers: { "content-type": "application/octet-stream" },
        });
      case "DELETE transfer":
        return reply({ ok: true, transfer: await transfers.remove(sandbox, name) });
      default:
        return new Response("not found; see worker/src/index.js\n", { status: 404 });
    }
  } catch (e) {
    if (!(e instanceof CheckpointError)) throw e;
    return reply({ ok: false, error: { code: e.code, message: e.message } });
  }
}

async function route(request, env, ctx) {
  const url = new URL(request.url);
  if (!(await authorized(request, env))) {
    return new Response("unauthorized\n", { status: 401 });
  }
  if (request.method === "PUT" && url.pathname === "/image") return imageRoute(request, env);
  const whole = url.pathname.match(/^\/([\w-]{1,64})$/);
  if (whole && request.method === "DELETE") return deleteRoute(whole[1], env);
  const match = url.pathname.match(/^\/([\w-]{1,64})\/([a-z]+)$/);
  if (!match) return new Response("not found; see worker/src/index.js\n", { status: 404 });
  const [, name, action] = match;
  const key = `${request.method} ${action}`;
  // Transfers are objects in the bucket: they need no sandbox, and so also
  // work while one is busy with a command.
  if (action === "transfer" || action === "transfers") {
    return transferRoute(key, name, url.searchParams.get("name") ?? undefined, request, env);
  }
  if (action === "store") return storeRoute(key, name, url, request, env);
  if (action === "file" || action === "files") return fileRoute(key, name, url, request, env);
  const sandbox = env.SANDBOX.get(env.SANDBOX.idFromName(name));

  let body = {};
  if (request.method === "POST") {
    try {
      body = await request.json();
    } catch {
      return Response.json({ error: "the body is not JSON" }, { status: 400 });
    }
    if (body === null || typeof body !== "object") {
      return Response.json({ error: "the body is not a JSON object" }, { status: 400 });
    }
  }
  switch (key) {
    case "POST exec":
      if (typeof body.cmd !== "string") {
        return Response.json({ error: 'the body needs a "cmd" string' }, { status: 400 });
      }
      {
        const key = request.headers.get("Idempotency-Key");
        if (key !== null && !/^[\x21-\x7e]{1,128}$/.test(key)) {
          return Response.json({ error: "Idempotency-Key is 1 to 128 visible characters" }, { status: 400 });
        }
        return execRoute(env, ctx, name, body, key);
      }
    case "GET tools":
      return reply(await sandbox.toolList());
    case "GET browser": {
      if (!env.METER) return Response.json({ ok: true, browser: null, search: null });
      const [time, searches] = await Promise.all([meterOf(env).used("browser"), meterOf(env).used("search")]);
      return Response.json({
        ok: true,
        browser: {
          hosts: browserOf(env)?.hosts ?? [],
          budgetHours: limitOf(env.BROWSER_BUDGET_HOURS),
          usedSeconds: Math.round(time.amount / 1000),
          calls: time.calls,
        },
        search: {
          available: Boolean(env.AI) && limitOf(env.SEARCH_BUDGET) > 0,
          provider: env.SEARCH_PROVIDER || "ceramic",
          budget: limitOf(env.SEARCH_BUDGET),
          used: searches.amount,
        },
      });
    }
    case "POST checkpoint":
      return reply(await sandbox.checkpointCreate(body.name, name));
    case "GET checkpoints":
      return reply(await sandbox.checkpointList());
    case "POST restore":
      return reply(
        await sandbox.checkpointRestore({ id: body.id, backup: body.backup, from: body.from }, name),
      );
    case "GET backups":
      return reply(await sandbox.backupList(name));
    case "DELETE checkpoint":
      return reply(await sandbox.checkpointDelete(Number(url.searchParams.get("id")), name));
    case "GET calls":
      return reply(await sandbox.callList(Number(url.searchParams.get("limit")) || 100));
    case "POST call":
      if (typeof body.tool !== "string" || !TOOLS.has(body.tool)) {
        return Response.json(
          { ok: false, error: { code: "unknown_tool", message: `there is no tool "${body.tool}"` } },
          { status: 404 },
        );
      }
      return reply(await sandbox.callTool(body.tool, body.args ?? {}, body.grants));
    default:
      return new Response("not found; see worker/src/index.js\n", { status: 404 });
  }
}

export default {
  async fetch(request, env, ctx) {
    // An object can be restarted under a request: by a deployment ("Durable
    // Object reset because its code was updated"), or by Cloudflare itself.
    // What it had stored is kept; what it was doing is lost. Such an error
    // is marked `retryable`. A request that only reads is sent again here,
    // to a new stub, as a stub that failed stays broken. A request that
    // changes something is not: a command may have run, and may have called
    // a tool on another system. Its caller is told it may try again.
    for (let attempt = 0; ; attempt++) {
      try {
        return await route(request, env, ctx);
      } catch (e) {
        const restarted = e.retryable === true && e.overloaded !== true;
        if (restarted && request.method === "GET" && attempt < 3) {
          await new Promise((resolve) => setTimeout(resolve, 500 * (attempt + 1)));
          continue;
        }
        if (restarted) {
          return Response.json(
            {
              ok: false,
              error: {
                code: "sandbox_restarted",
                message: `the sandbox was restarted during the request, and what the request did may not be stored: look at the sandbox, then send it again (${e.message})`,
                retryable: true,
              },
            },
            { status: 503, headers: { "retry-after": "2" } },
          );
        }
        // The isolate has 128 MB for the Worker, the file system and the
        // guest's memory together, and Cloudflare ends an object that takes
        // more. Nothing of the request is stored then.
        if (/exceeded its memory limit/.test(e.message ?? "")) {
          return Response.json(
            {
              ok: false,
              error: {
                code: "out_of_memory",
                message:
                  "the request needed more memory than a sandbox has, and nothing it changed is stored; work of this size belongs in a Container",
                stored: false,
                retryable: false,
              },
            },
            { status: 507 },
          );
        }
        return Response.json({ error: e.message }, { status: 500 });
      }
    }
  },
};
