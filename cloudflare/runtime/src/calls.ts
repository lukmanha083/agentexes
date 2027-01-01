/** What a Durable Object does with a request of an actor to the host
 *  (contract 09 §9.4): the request as `ravm_take` gives it, the
 *  resources as the host has them, and fetch, R2, D1 and the objects of
 *  sandboxes by them. A
 *  result is a term of the JSON form of `terms.ts`, with its binaries
 *  as bytes: `{ok, Value}` or `{error, Reason}`. */
import { KINDS as KIND_NAMES, type Declared } from "./registry";
import { decode, textOf, uleb as put } from "./terms";
import type { Carried } from "./files";
import type { Answered, Asked } from "./vessel";

/** The functions, by their numbers (contract 09 §11). */
const HTTP_FETCH = 4;
const R2_GET = 5;
const R2_PUT = 6;
const R2_DELETE = 7;
const R2_LIST = 8;
const D1_QUERY = 9;
const SANDBOX_EXEC = 10;
const SANDBOX_READ = 11;
const SANDBOX_WRITE = 12;
const CONTAINER_REQUEST = 13;

/** The kinds of a resource, by their numbers (contract 09 §9.1). */
const KIND_HTTP = 4;
const KIND_R2 = 5;
const KIND_D1 = 6;
const KIND_SANDBOX = 7;
const KIND_CONTAINER = 8;

/** The kind of resource each function is made by. */
const KINDS: Record<number, number> = {
  [HTTP_FETCH]: KIND_HTTP,
  [R2_GET]: KIND_R2,
  [R2_PUT]: KIND_R2,
  [R2_DELETE]: KIND_R2,
  [R2_LIST]: KIND_R2,
  [D1_QUERY]: KIND_D1,
  [SANDBOX_EXEC]: KIND_SANDBOX,
  [SANDBOX_READ]: KIND_SANDBOX,
  [SANDBOX_WRITE]: KIND_SANDBOX,
  [CONTAINER_REQUEST]: KIND_CONTAINER,
};

const READ = 1;
const WRITE = 2;

/** The classes of a request (contract 09 §5.2). */
export const KEYED = 1;
export const ONCE = 2;

/** No result is read past this: it would be answered `too_large` by
 *  the shard (contract 09 §3.4), whose `max_message_bytes` is 1 MiB at
 *  most (contract 07 §3.2). */
const RESULT_BYTES = 1 << 20;

/** What a reason of a failure says, at most (contract 09 §3.4). */
const TEXT_BYTES = 1024;

/** A request to make (contract 09 §9.3). */
export interface Call {
  reference: bigint;
  actor: bigint;
  turn: bigint;
  index: bigint;
  function: number;
  class: number;
  until: number;
  name: string;
  /** How many arguments there are after the capability, and their
   *  terms one after the other, each without the byte of the version. */
  count: number;
  arguments: Uint8Array;
}

/** A resource as the shard was told it (contract 09 §9.1). */
export interface Resource {
  kind: number;
  rights: number;
  keyed: boolean;
  scope: Uint8Array;
  /** The names of the headers the host adds, in lower case. */
  headers: string[];
}

/** What stands behind a name, which the shard is not told (contract 09
 *  §2.1): the binding of the Worker, and the headers the host adds,
 *  each the secret of the Worker of that name after a prefix. */
export interface Bound {
  binding?: string;
  /** Of a Container: the binding of the bucket the sandboxes keep their
   *  files in, which an instance then reaches those of its name of. */
  files?: string;
  headers?: Record<string, { secret: string; prefix?: string }>;
}

/** The resources of a deployment as the input of `ravm_resources`
 *  (contract 09 §9.1), in the order they are given in, which is that of
 *  their names; and what stands behind each name. */
export function given(list: Declared[]): { input: Uint8Array; bound: Record<string, Bound> } {
  const out: number[] = [];
  put(BigInt(list.length), out);
  const bound: Record<string, Bound> = {};
  for (const { name, kind, rights, scope, keyed, binding, files, headers } of list) {
    out.push(...textOf(name), KIND_NAMES[kind]!, (rights.includes("read") ? READ : 0) | (rights.includes("write") ? WRITE : 0), keyed ? 1 : 0, ...textOf(scope));
    const names = Object.keys(headers);
    put(BigInt(names.length), out);
    for (const header of names) out.push(...textOf(header));
    bound[name] = { ...(binding === null ? {} : { binding }), ...(files === null ? {} : { files }), ...(names.length === 0 ? {} : { headers }) };
  }
  return { input: Uint8Array.from(out), bound };
}

function uleb(bytes: Uint8Array, at: number): [number, number] {
  let value = 0;
  for (let shift = 0; ; shift += 7) {
    const byte = bytes[at];
    if (byte === undefined) throw new Error("truncated");
    at += 1;
    value += (byte & 0x7f) * 2 ** shift;
    if (byte < 0x80) return [value, at];
  }
}

const text = (bytes: Uint8Array): string => new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
const utf8 = (value: string): Uint8Array => new TextEncoder().encode(value);

/** The record of a request at `at` of what `ravm_take` gave, after its
 *  tag, and where the next record begins. */
export function requested(records: Uint8Array, at: number): [Call, number] {
  const view = new DataView(records.buffer, records.byteOffset, records.byteLength);
  const reference = view.getBigUint64(at + 1, true);
  const actor = view.getBigUint64(at + 9, true);
  const [turn, indexed] = uleb(records, at + 17);
  const [index, fixed] = uleb(records, indexed);
  const until = Number(view.getBigInt64(fixed + 2, true));
  const [named, name] = uleb(records, fixed + 10);
  const [count, counted] = uleb(records, name + named);
  const [length, begins] = uleb(records, counted);
  const call: Call = {
    reference,
    actor,
    turn: BigInt(turn),
    index: BigInt(index),
    function: records[fixed]!,
    class: records[fixed + 1]!,
    until,
    name: text(records.subarray(name, name + named)),
    count,
    arguments: records.slice(begins, begins + length),
  };
  return [call, begins + length];
}

/** The resources of an input of `ravm_resources`, by their names. The
 *  input is one the runtime took, so it is well formed. */
export function resources(input: Uint8Array): Map<string, Resource> {
  const table = new Map<string, Resource>();
  let [count, at] = uleb(input, 0);
  for (; count > 0; count -= 1) {
    const [named, name] = uleb(input, at);
    at = name + named;
    const [kind, rights, keyed] = [input[at]!, input[at + 1]!, input[at + 2] === 1];
    const [scoped, scope] = uleb(input, at + 3);
    let [headers, next] = uleb(input, scope + scoped);
    const names: string[] = [];
    for (; headers > 0; headers -= 1) {
      const [length, begins] = uleb(input, next);
      names.push(text(input.subarray(begins, begins + length)).toLowerCase());
      next = begins + length;
    }
    table.set(text(input.subarray(name, name + named)), { kind, rights, keyed, scope: input.slice(scope, scope + scoped), headers: names });
    at = next;
  }
  return table;
}

/** The key of a request (contract 09 §5.1), after what makes it unique
 *  among every store: the id of the object. */
export function keyOf(object: string, shard: number, call: Call): string {
  return `${object}.s${shard}.a${call.actor}.t${call.turn}.c${call.index}`;
}

const atom = (name: string): unknown => ({ atom: name });
const ok = (value: unknown): unknown => ({ tuple: [atom("ok"), value] });
const error = (reason: unknown): unknown => ({ tuple: [atom("error"), reason] });
/** The result `{error, Reason}` of an atom. */
export const refused = (reason: "denied" | "interrupted" | "invalid" | "not_found" | "quota" | "too_large" | "unavailable"): unknown => error(atom(reason));

/** `{error, {failed, Text}}`: what a service said of its failure, cut
 *  to its bound at a whole character. */
export function failed(said: unknown): unknown {
  let bytes = utf8(said instanceof Error ? said.message : String(said));
  if (bytes.length > TEXT_BYTES) {
    let end = TEXT_BYTES;
    while (end > 0 && (bytes[end]! & 0xc0) === 0x80) end -= 1;
    bytes = bytes.subarray(0, end);
  }
  return error({ tuple: [atom("failed"), bytes] });
}

/** A request that cannot be made as it was asked: `invalid`. */
class Invalid extends Error {}
/** A request the resource of the host does not allow: `denied`. */
class Denied extends Error {}

const within = (bytes: Uint8Array, scope: Uint8Array): boolean => bytes.length >= scope.length && scope.every((byte, at) => bytes[at] === byte);

/** The text of an argument that is said to be text. */
function textual(value: unknown): string {
  if (!(value instanceof Uint8Array)) throw new Invalid();
  try {
    return text(value);
  } catch {
    throw new Invalid();
  }
}

/** The pairs of a Map whose keys are atoms, by the names of the keys. */
function fields(value: unknown): Map<string, unknown> {
  const pairs = (value as { map?: [{ atom?: string }, unknown][] }).map;
  if (!Array.isArray(pairs)) throw new Invalid();
  return new Map(pairs.map(([key, field]) => [key.atom ?? "", field]));
}

/** An Integer that counts or measures. One past what the platform
 *  counts with is the number nearest it, which is as far past the end
 *  of anything. */
const natural = (value: unknown): number | undefined => {
  if (value === undefined) return undefined;
  const large = (value as { integer?: string }).integer;
  const count = typeof large === "string" ? Number(large) : value;
  if (typeof count !== "number" || count < 0) throw new Invalid();
  return count;
};

/** The bytes of an object the bucket gave. It answered: bytes that are
 *  lost on the way are a failure of it, and not a bucket that was not
 *  reached. */
async function bytesOf(object: R2ObjectBody): Promise<unknown> {
  try {
    return ok(new Uint8Array(await object.arrayBuffer()));
  } catch (thrown) {
    return failed(thrown);
  }
}

/** The body of an answer, or null for one that is past the bound. */
async function body(response: Response): Promise<Uint8Array | null> {
  if (response.body === null) return new Uint8Array();
  const parts: Uint8Array[] = [];
  let length = 0;
  for await (const part of response.body) {
    length += part.length;
    if (length > RESULT_BYTES) {
      await response.body.cancel().catch(() => undefined);
      return null;
    }
    parts.push(part);
  }
  const whole = new Uint8Array(length);
  let at = 0;
  for (const part of parts) {
    whole.set(part, at);
    at += part.length;
  }
  return whole;
}

/** The headers of a request (contract 09 §4.2): those of the program,
 *  the key of one that is not a read, and those the deployment adds, or
 *  null when the host has not all of these. */
function headed(asked: Map<string, unknown>, reads: boolean, resource: Resource, bound: Bound, env: Record<string, unknown>, key: string): Headers | null {
  const headers = new Headers();
  for (const pair of (asked.get("headers") as { tuple: [unknown, unknown] }[] | undefined) ?? []) {
    const name = textual(pair.tuple[0]);
    // Where a request goes is its URL, which was held against the
    // scope, and nothing a program says beside it.
    if (name.toLowerCase() === "host") throw new Invalid();
    headers.append(name, textual(pair.tuple[1]));
  }
  if (!reads) headers.set("Idempotency-Key", key);
  // A header the deployment says it adds and the host has nothing
  // for, or no secret: the service is not asked without its
  // credential.
  const added = Object.entries(bound.headers ?? {});
  if (resource.headers.some((name) => !added.some(([has]) => has.toLowerCase() === name))) return null;
  for (const [name, { secret, prefix }] of added) {
    const value = env[secret];
    if (typeof value !== "string") return null;
    headers.set(name, `${prefix ?? ""}${value}`);
  }
  return headers;
}

async function fetched(args: unknown[], resource: Resource, bound: Bound, env: Record<string, unknown>, exports: Record<string, unknown>, key: string, signal: AbortSignal): Promise<unknown> {
  const asked = fields(args[0]);
  const method = asked.has("method") ? textual(asked.get("method")) : "GET";
  const reads = method === "GET" || method === "HEAD";
  if ((resource.rights & (reads ? READ : WRITE)) === 0) throw new Denied();
  const url = asked.get("url");
  if (!(url instanceof Uint8Array) || !within(url, resource.scope)) throw new Denied();
  const address = textual(url);
  // The URL is sent as the bytes that were checked, or not at all
  // (contract 09 §9.4): one the platform would write otherwise is not.
  let parsed: URL;
  try {
    parsed = new URL(address);
  } catch {
    throw new Denied();
  }
  if (parsed.href !== address) throw new Denied();
  let request: Request;
  try {
    const headers = headed(asked, reads, resource, bound, env, key);
    if (headers === null) return refused("unavailable");
    const sent = asked.get("body");
    if (sent !== undefined && !(sent instanceof Uint8Array)) throw new Invalid();
    request = new Request(address, { method, headers, body: sent, redirect: "manual", signal });
  } catch (thrown) {
    if (thrown instanceof Denied) throw thrown;
    throw new Invalid();
  }
  // A binding of the Worker in the place of the network, for a service
  // that is one: another Worker, or an entrypoint of this one.
  const through = bound.binding === undefined ? null : ((env[bound.binding] ?? exports[bound.binding]) as { fetch?: (request: Request) => Promise<Response> } | undefined);
  if (through !== null && typeof through?.fetch !== "function") return refused("unavailable");
  let response: Response;
  let bytes: Uint8Array | null;
  try {
    response = await (through === null ? fetch(request) : through.fetch!(request));
  } catch {
    return refused("unavailable");
  }
  try {
    bytes = await body(response);
  } catch (thrown) {
    // The service answered, and its answer was lost on the way: it
    // acted, which `unavailable` would deny.
    return failed(thrown);
  }
  if (bytes === null) return refused("too_large");
  const given = [...response.headers].map(([name, value]) => ({ tuple: [utf8(name.toLowerCase()), utf8(value)] }));
  return ok({ map: [[atom("status"), response.status], [atom("headers"), given], [atom("body"), bytes]] });
}

async function stored(call: Call, args: unknown[], resource: Resource, bucket: R2Bucket): Promise<unknown> {
  const reads = call.function === R2_GET || call.function === R2_LIST;
  if ((resource.rights & (reads ? READ : WRITE)) === 0) throw new Denied();
  if (!(args[0] instanceof Uint8Array) || !within(args[0], resource.scope)) throw new Denied();
  const key = textual(args[0]);
  const options = fields(args[call.function === R2_PUT ? 2 : 1]);
  try {
    if (call.function === R2_PUT) {
      if (!(args[1] instanceof Uint8Array)) throw new Invalid();
      await bucket.put(key, args[1]);
      return ok(atom("true"));
    }
    if (call.function === R2_DELETE) {
      await bucket.delete(key);
      return ok(atom("true"));
    }
    if (call.function === R2_LIST) {
      const from = options.has("from") ? textual(options.get("from")) : undefined;
      const listed = await bucket.list({ prefix: key, startAfter: from, limit: natural(options.get("limit")) ?? 1000 });
      const keys = listed.objects.map((object) => utf8(object.key));
      return ok({ map: [[atom("keys"), keys], [atom("more"), listed.truncated && keys.length > 0 ? keys.at(-1) : atom("false")]] });
    }
    const [offset, length] = [natural(options.get("offset")), natural(options.get("length"))];
    if (offset === undefined && length === undefined) {
      const object = await bucket.get(key);
      if (object === null) return refused("not_found");
      // Not read: what is past the bound is not asked for.
      if (object.size > RESULT_BYTES) return refused("too_large");
      return await bytesOf(object);
    }
    // A part is held against the size of the object first: the bucket
    // refuses one that begins past the end, which is no bytes. The
    // part is then read of the object that was measured, and of no
    // other that was written meanwhile: the read is made again then.
    for (let tries = 0; tries < 3; tries += 1) {
      const whole = await bucket.head(key);
      if (whole === null) return refused("not_found");
      const from = offset ?? 0;
      const part = Math.min(length ?? Infinity, Math.max(whole.size - from, 0));
      if (part === 0) return ok(new Uint8Array());
      if (part > RESULT_BYTES) return refused("too_large");
      const object = await bucket.get(key, { range: { offset: from, length: part }, onlyIf: { etagMatches: whole.etag } });
      if (object === null) return refused("not_found");
      if ("body" in object) return await bytesOf(object);
    }
    return refused("unavailable");
  } catch (thrown) {
    if (thrown instanceof Invalid) throw thrown;
    // The bucket did not take the request, or was not reached.
    return refused("unavailable");
  }
}

/** A value of a row as a term (contract 09 §4.4), or a failure. */
function cell(value: unknown): unknown {
  if (value === null) return atom("undefined");
  if (typeof value === "string") return utf8(value);
  if (typeof value === "number") {
    if (Number.isSafeInteger(value)) return value;
    // The platform gives an Integer past 2^53 as the number nearest it.
    if (Number.isInteger(value)) throw new Error("an Integer the platform does not give whole");
    if (!Number.isFinite(value)) throw new Error("a number that is no Float");
    return { float: value };
  }
  if (value instanceof ArrayBuffer) return { tuple: [atom("blob"), new Uint8Array(value)] };
  if (Array.isArray(value)) return { tuple: [atom("blob"), Uint8Array.from(value as number[])] };
  throw new Error("a value that is no term");
}

async function queried(args: unknown[], resource: Resource, database: D1Database): Promise<unknown> {
  if ((resource.rights & WRITE) === 0) throw new Denied();
  const sql = textual(args[0]);
  if (!Array.isArray(args[1])) throw new Invalid();
  const params = args[1].map((param: unknown) => {
    if (typeof param === "number") return param;
    if (param instanceof Uint8Array) return textual(param);
    const tagged = param as { float?: number; atom?: string; tuple?: [unknown, unknown]; integer?: string };
    if (typeof tagged.float === "number") return tagged.float;
    if (tagged.atom === "undefined") return null;
    if (tagged.tuple?.[1] instanceof Uint8Array) return tagged.tuple[1].slice().buffer;
    // An Integer that is no number of the platform.
    throw new Invalid();
  });
  let result: D1Result<Record<string, unknown>>;
  try {
    result = await database
      .prepare(sql)
      .bind(...params)
      .all();
  } catch (thrown) {
    // The database says so of a statement it refused and of one it
    // could not run alike: what was asked may have happened.
    return failed(thrown);
  }
  try {
    const [first] = result.results;
    const columns = first === undefined ? [] : Object.keys(first);
    // The rows are held against the bound as they are made into terms:
    // by the bytes of their texts and blobs, and eight for every value.
    let held = 0;
    const rows: unknown[][] = [];
    for (const row of result.results) {
      const cells = columns.map((column) => cell(row[column]));
      for (const value of cells) held += 8 + (value instanceof Uint8Array ? value.length : (((value as { tuple?: [unknown, Uint8Array] }).tuple?.[1].length) ?? 0));
      if (held > RESULT_BYTES) return refused("too_large");
      rows.push(cells);
    }
    return ok({ map: [[atom("columns"), columns.map((column) => utf8(column))], [atom("rows"), rows], [atom("changes"), result.meta.changes ?? 0]] });
  } catch (thrown) {
    return failed(thrown);
  }
}

/** What the object of a sandbox answers when it does not do what it
 *  was asked (the project `agentexes_sandbox`). */
interface Unable {
  ok: false;
  error: { code: string; message?: string };
}

/** The object of one sandbox, as its class has it: a command with the
 *  name of the sandbox and the key of the request, what is known of the
 *  command of a key after the object was lost under it, and a file read
 *  and written. A class that keeps the keys of its commands (a `keyed`
 *  resource) answers a key it has seen with what came of the first. */
interface Sandbox {
  exec(request: { cmd: string; stdin?: string; maxInstructions?: number; until: number }, name: string, id: string): Promise<{ ok?: true; status: string; code: number; stdout: string | Uint8Array; stderr: string | Uint8Array; truncated: boolean } | Unable>;
  execStored(id: string): Promise<{ stored: boolean; outside: boolean }>;
  fileRead(path: string, most?: number): Promise<{ ok: true; bytes: Uint8Array } | Unable>;
  fileWrite(path: string, bytes: Uint8Array): Promise<{ ok: true } | Unable>;
}

/** The objects of the sandboxes of a resource, by their names. */
interface Sandboxes {
  idFromName(name: string): unknown;
  get(id: unknown): Sandbox;
}

/** How often a sandbox whose object was lost under a request is asked
 *  again, and how long is waited before it. */
const SANDBOX_TRIES = 3;
const SANDBOX_WAIT_MS = 500;

/** What a command printed, cut to what leaves room for both in one
 *  message; whether it was cut. */
const OUTPUT_BYTES = (RESULT_BYTES >> 1) - 1024;
function printed(output: string | Uint8Array): [Uint8Array, boolean] {
  const bytes = typeof output === "string" ? utf8(output) : output;
  return bytes.length > OUTPUT_BYTES ? [bytes.subarray(0, OUTPUT_BYTES), true] : [bytes, false];
}

/** The result of what a sandbox says it could not do. A full sandbox
 *  (`no_room`) says the work belongs in a Container (contract 09 §4.5). */
function unable({ error: { code } }: Unable): unknown {
  if (code === "no_file") return refused("not_found");
  if (code === "too_large") return refused("too_large");
  if (code === "invalid_path" || code === "invalid_arguments") return refused("invalid");
  if (code === "image_missing" || code === "not_available") return refused("unavailable");
  return failed(code);
}

/** Whether the object was ended for the memory it took: nothing of the
 *  request is stored then, and the same request would end it again. */
const outgrown = (thrown: unknown): boolean => /exceeded its memory limit/.test(thrown instanceof Error ? thrown.message : String(thrown));

/** More than a sandbox runs of one command, whatever a program asks. */
const MOST_INSTRUCTIONS = 1e15;

/** A file read or written, or a command (contract 09 §4.5). An object
 *  that is lost under a request is found again by its name, and a new
 *  stub each time: one that failed stays broken. */
async function sandboxed(call: Call, args: unknown[], resource: Resource, sandboxes: Sandboxes, key: string): Promise<unknown> {
  if ((resource.rights & (call.function === SANDBOX_READ ? READ : WRITE)) === 0) throw new Denied();
  if (!(args[0] instanceof Uint8Array) || !within(args[0], resource.scope)) throw new Denied();
  const name = textual(args[0]);
  if (!/^[A-Za-z0-9_-]{1,64}$/.test(name)) throw new Invalid();
  const sandbox = (): Sandbox => sandboxes.get(sandboxes.idFromName(name));
  if (call.function !== SANDBOX_EXEC) {
    const path = textual(args[1]);
    const body = args[2];
    if (call.function === SANDBOX_WRITE && !(body instanceof Uint8Array)) throw new Invalid();
    // Made again: the same file with the same bytes, or the same read.
    for (let tries = 0; ; tries += 1) {
      try {
        if (call.function === SANDBOX_READ) {
          const read = await sandbox().fileRead(path, RESULT_BYTES);
          if (!read.ok) return unable(read);
          return read.bytes.length > RESULT_BYTES ? refused("too_large") : ok(new Uint8Array(read.bytes));
        }
        const written = await sandbox().fileWrite(path, body as Uint8Array);
        return written.ok ? ok(atom("true")) : unable(written);
      } catch (thrown) {
        if (outgrown(thrown)) return failed("out_of_memory");
        if (tries + 1 >= SANDBOX_TRIES) return refused("unavailable");
        await scheduler.wait(SANDBOX_WAIT_MS * (tries + 1));
      }
    }
  }
  const asked = fields(args[1]);
  const request = {
    cmd: textual(asked.get("cmd")),
    ...(asked.has("stdin") ? { stdin: textual(asked.get("stdin")) } : {}),
    ...(asked.has("limit") ? { maxInstructions: Math.min(natural(asked.get("limit")) ?? MOST_INSTRUCTIONS, MOST_INSTRUCTIONS) } : {}),
    // By when the shard takes an answer: a sandbox that keeps keys
    // keeps this one until then, and runs nothing that comes later.
    until: call.until,
  };
  for (let tries = 0; ; tries += 1) {
    let ran: Awaited<ReturnType<Sandbox["exec"]>>;
    try {
      ran = await sandbox().exec(request, name, key);
    } catch (thrown) {
      if (outgrown(thrown)) return failed("out_of_memory");
      // The object did not take the command.
      // Only at the first try: after it the command may have run.
      if (tries === 0 && (thrown as { overloaded?: boolean }).overloaded === true) return refused("unavailable");
      const last = tries + 1 >= SANDBOX_TRIES;
      if (call.class !== KEYED) {
        // The object was lost under the command. It says whether what
        // the command changed is stored, and whether the command had
        // come to act outside the sandbox: only one that left nothing
        // anywhere is run again, and one that may have is not run twice.
        let known: { stored: boolean; outside: boolean };
        try {
          known = await sandbox().execStored(key);
        } catch {
          return refused("interrupted");
        }
        if (known.stored || known.outside) return refused("interrupted");
        if (last) return refused("unavailable");
      } else if (last) {
        // A sandbox that knows the key is asked again with it, and says
        // itself what came of the first. One that never answers has not
        // said so.
        return refused("interrupted");
      }
      await scheduler.wait(SANDBOX_WAIT_MS * (tries + 1));
      continue;
    }
    if ("error" in ran) {
      // A key the sandbox began and knows no end of.
      if (ran.error.code === "unknown_exec") return refused("interrupted");
      return unable(ran);
    }
    const [stdout, more] = printed(ran.stdout);
    const [stderr, most] = printed(ran.stderr);
    return ok({
      map: [
        [atom("status"), atom(ran.status)],
        [atom("code"), ran.code],
        [atom("stdout"), stdout],
        [atom("stderr"), stderr],
        [atom("truncated"), atom(ran.truncated || more || most ? "true" : "false")],
      ],
    });
  }
}

/** The objects of a Container class, by a binding of the Worker. */
interface Vessels {
  idFromName(name: string): DurableObjectId;
  get(id: DurableObjectId): { request(asked: Asked, until: number, most: number, key?: string, files?: Carried): Promise<Answered> };
}

/** How often a Container is asked when its object is lost under a
 *  request, and how long is waited before the next. */
const VESSEL_TRIES = 3;
const VESSEL_WAIT_MS = 500;

/** A request to a Container (contract 09 §4.6). Its object is found by
 *  the name; one that is lost under the request is asked again when the
 *  request may be made twice, and with its key when the Container knows
 *  keys. */
async function contained(call: Call, args: unknown[], resource: Resource, bound: Bound, env: Record<string, unknown>, vessels: Vessels, key: string, signal: AbortSignal): Promise<unknown> {
  if (!(args[0] instanceof Uint8Array) || !within(args[0], resource.scope)) throw new Denied();
  const name = textual(args[0]);
  if (!/^[A-Za-z0-9_-]{1,64}$/.test(name)) throw new Invalid();
  const asked = fields(args[1]);
  const method = asked.has("method") ? textual(asked.get("method")) : "GET";
  const reads = method === "GET" || method === "HEAD";
  if ((resource.rights & (reads ? READ : WRITE)) === 0) throw new Denied();
  const path = textual(asked.get("path"));
  // The path is sent as the bytes that were checked, or not at all.
  let parsed: URL;
  try {
    parsed = new URL(`http://container${path}`);
  } catch {
    throw new Invalid();
  }
  if (!path.startsWith("/") || `${parsed.pathname}${parsed.search}` !== path) throw new Invalid();
  const sent = asked.get("body");
  if (sent !== undefined && !(sent instanceof Uint8Array)) throw new Invalid();
  let headers: Headers | null;
  try {
    headers = headed(asked, reads, resource, bound, env, key);
    // What the platform does not send is refused here, before an
    // instance is started for it: a method it does not know, a body
    // with a method that has none, a header it cannot write.
    if (headers !== null) new Request(`http://container${path}`, { method, headers, body: sent });
  } catch {
    throw new Invalid();
  }
  if (headers === null) return refused("unavailable");
  const request: Asked = { method, path, headers: [...headers], ...(sent === undefined ? {} : { body: sent }) };
  // The files of the sandbox of the same name, when the deployment
  // gives them to the Containers of this resource.
  const files: Carried | undefined = bound.files === undefined ? undefined : { sandbox: name, bucket: bound.files };
  // What is said when nothing more can be tried: a request with a key
  // that may have been made is not said to be undone.
  let tried = false;
  const given_up = (): unknown => refused(call.class === KEYED && tried ? "interrupted" : "unavailable");
  for (let tries = 0; ; tries += 1) {
    // No longer wanted: nothing more is started or sent for it.
    if (signal.aborted) return given_up();
    const last = tries + 1 >= VESSEL_TRIES;
    let answered: Answered;
    try {
      answered = await vessels.get(vessels.idFromName(name)).request(request, call.until, RESULT_BYTES, call.class === KEYED ? key : undefined, files);
    } catch {
      // The object was lost under the request, and whether the
      // Container was asked is not known.
      if (call.class === ONCE) return refused("interrupted");
      tried = true;
      if (last) return given_up();
      await scheduler.wait(VESSEL_WAIT_MS * (tries + 1));
      continue;
    }
    if (answered.ok) {
      const given = answered.headers.map(([header, value]) => ({ tuple: [utf8(header.toLowerCase()), utf8(value)] }));
      return ok({ map: [[atom("status"), answered.status], [atom("headers"), given], [atom("body"), answered.body]] });
    }
    if (answered.code === "too_large") return refused("too_large");
    // Sent before with this key, to an instance that has ended: what it
    // did of the request is not known, and no other instance makes it.
    if (answered.code === "gone") return refused("interrupted");
    // The server was not asked by this try: the Container did not
    // start, or the time of the request has passed.
    if (answered.code !== "lost") return given_up();
    // Asked, and the answer lost: the instance ended under it.
    if (call.class === ONCE) return failed(answered.said ?? "lost");
    tried = true;
    if (last) return given_up();
    await scheduler.wait(VESSEL_WAIT_MS * (tries + 1));
  }
}

/** The quotas a request is counted under when the host is about to
 *  act on it (contract 10 §2.1): that of its kind, and for a sandbox
 *  and a Container the quota of names with the name it is for. Null
 *  for a request the host does not act on: one of a resource it has
 *  not, of another kind or with nothing behind it, and one for a name
 *  that is none or not the resource's. What a right refuses is
 *  counted: it is known where the request is made. */
export function countedAs(call: Call, resource: Resource | undefined, bound: boolean): { calls: string; names: [string, string] | null } | null {
  const kind = KINDS[call.function];
  if (resource === undefined || kind === undefined || resource.kind !== kind) return null;
  // What `make` answers without a service: a key the service does not
  // know any more, and a resource with nothing behind it.
  if ((call.class === KEYED && !resource.keyed) || (kind !== KIND_HTTP && !bound)) return null;
  const word = { [KIND_HTTP]: "http", [KIND_R2]: "r2", [KIND_D1]: "d1", [KIND_SANDBOX]: "sandbox", [KIND_CONTAINER]: "container" }[kind]!;
  let names: [string, string] | null = null;
  if (kind === KIND_SANDBOX || kind === KIND_CONTAINER) {
    try {
      const document = new Uint8Array(call.arguments.length + 3);
      document.set([0x01, 0x08, call.count]);
      document.set(call.arguments, 3);
      const first = (decode(document, true) as { tuple: unknown[] }).tuple[0];
      // A request that is refused for its name reaches nothing, and
      // is counted as nothing.
      if (!(first instanceof Uint8Array) || !within(first, resource.scope)) return null;
      const name = textual(first);
      if (!/^[A-Za-z0-9_-]{1,64}$/.test(name)) return null;
      names = [`names.${word}`, name];
    } catch {
      return null;
    }
  }
  return { calls: `calls.${word}`, names };
}

/** Makes the request and gives its result. It does not throw: what
 *  cannot be made is a result too. `resource` is the one of the name as
 *  the host has it now, and `signal` ends what can be ended of a
 *  request that is no longer wanted. */
export async function make(
  call: Call,
  resource: Resource | undefined,
  bound: Bound | undefined,
  env: Record<string, unknown>,
  exports: Record<string, unknown>,
  key: string,
  signal: AbortSignal,
): Promise<unknown> {
  try {
    // The request is held against the resource as the host has it: the
    // shard checked against the list it was given (contract 09 §9.4).
    const kind = KINDS[call.function];
    if (resource === undefined || kind === undefined || resource.kind !== kind) return refused("denied");
    // A request that is asked again with its key, of a service that
    // does not know keys any more: whether it was made is not known.
    if (call.class === KEYED && !resource.keyed) return refused("interrupted");
    // The arguments as one tuple, which is a document.
    const document = new Uint8Array(call.arguments.length + 3);
    document.set([0x01, 0x08, call.count]);
    document.set(call.arguments, 3);
    const args = (decode(document, true) as { tuple: unknown[] }).tuple;
    if (kind === KIND_HTTP) return await fetched(args, resource, bound ?? {}, env, exports, key, signal);
    const binding = bound?.binding === undefined ? undefined : env[bound.binding];
    if (binding === undefined) return refused("unavailable");
    if (kind === KIND_SANDBOX) return await sandboxed(call, args, resource, binding as Sandboxes, key);
    if (kind === KIND_CONTAINER) return await contained(call, args, resource, bound ?? {}, env, binding as Vessels, key, signal);
    if (kind === KIND_R2) return await stored(call, args, resource, binding as R2Bucket);
    return await queried(args, resource, binding as D1Database);
  } catch (thrown) {
    if (thrown instanceof Denied) return refused("denied");
    if (thrown instanceof Invalid) return refused("invalid");
    return failed(thrown);
  }
}
