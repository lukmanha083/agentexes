/** What a Durable Object does with a request of an actor to the host
 *  (contract 09 §9.4): the request as `ravm_take` gives it, the
 *  resources as the host has them, and fetch, R2 and D1 by them. A
 *  result is a term of the JSON form of `terms.ts`, with its binaries
 *  as bytes: `{ok, Value}` or `{error, Reason}`. */
import { KINDS as KIND_NAMES, type Declared } from "./registry";
import { decode, textOf, uleb as put } from "./terms";

/** The functions, by their numbers (contract 09 §11). */
const HTTP_FETCH = 4;
const R2_GET = 5;
const R2_PUT = 6;
const R2_DELETE = 7;
const R2_LIST = 8;
const D1_QUERY = 9;

/** The kinds of a resource, by their numbers (contract 09 §9.1). */
const KIND_HTTP = 4;
const KIND_R2 = 5;
const KIND_D1 = 6;

/** The kind of resource each function is made by. */
const KINDS: Record<number, number> = {
  [HTTP_FETCH]: KIND_HTTP,
  [R2_GET]: KIND_R2,
  [R2_PUT]: KIND_R2,
  [R2_DELETE]: KIND_R2,
  [R2_LIST]: KIND_R2,
  [D1_QUERY]: KIND_D1,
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
  headers?: Record<string, { secret: string; prefix?: string }>;
}

/** The resources of a deployment as the input of `ravm_resources`
 *  (contract 09 §9.1), in the order they are given in, which is that of
 *  their names; and what stands behind each name. */
export function given(list: Declared[]): { input: Uint8Array; bound: Record<string, Bound> } {
  const out: number[] = [];
  put(BigInt(list.length), out);
  const bound: Record<string, Bound> = {};
  for (const { name, kind, rights, scope, keyed, binding, headers } of list) {
    out.push(...textOf(name), KIND_NAMES[kind]!, (rights.includes("read") ? READ : 0) | (rights.includes("write") ? WRITE : 0), keyed ? 1 : 0, ...textOf(scope));
    const names = Object.keys(headers);
    put(BigInt(names.length), out);
    for (const header of names) out.push(...textOf(header));
    bound[name] = { ...(binding === null ? {} : { binding }), ...(names.length === 0 ? {} : { headers }) };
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
export const refused = (reason: "denied" | "interrupted" | "invalid" | "not_found" | "too_large" | "unavailable"): unknown => error(atom(reason));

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
  const headers = new Headers();
  let request: Request;
  try {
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
    if (resource.headers.some((name) => !added.some(([has]) => has.toLowerCase() === name))) return refused("unavailable");
    for (const [name, { secret, prefix }] of added) {
      const value = env[secret];
      if (typeof value !== "string") return refused("unavailable");
      headers.set(name, `${prefix ?? ""}${value}`);
    }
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
    if (kind === KIND_R2) return await stored(call, args, resource, binding as R2Bucket);
    return await queried(args, resource, binding as D1Database);
  } catch (thrown) {
    if (thrown instanceof Denied) return refused("denied");
    if (thrown instanceof Invalid) return refused("invalid");
    return failed(thrown);
  }
}
