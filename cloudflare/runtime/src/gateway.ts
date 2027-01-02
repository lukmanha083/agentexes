/** The gateway: the way in from outside (specification §10.3, §10.7). A
 *  request names an actor by its registered name; the name chooses the
 *  shard, by the slot table, and the shard does the rest.
 *
 *    POST /gateway/NAME/start     spawns a root actor, which registers NAME itself
 *    POST /gateway/NAME/send      a message to the actor that holds NAME
 *    POST /gateway/NAME/request   spawns a request actor, and answers how it ended
 *    POST /gateway/start          spawns a root actor without a name on a shard that
 *                                 has room, and answers its address (§10.6)
 *    POST /gateway/ADDRESS/send, /request   the same for the actor of an address
 *    POST /gateway/NAME/inspect   what the actor that holds NAME is, and of an
 *                                 address; /gateway/inspect what a shard is
 *                                 (contract 10 §4.5)
 *
 *  A start and a request name an entry of the deployment (`"entry"`),
 *  which fixes the module and the function and grants the actor its
 *  resources (contract 09 §2.6), or, with a key that may do everything,
 *  a module and a function. Every request is held against the key it
 *  carries before a shard is asked (contract 09 §8).
 *
 *  Each body is JSON, in the JSON form of terms (`terms.ts`). */

import { FULL, LOADED, MODULE_BYTES, ROOM, type Asked, type Given, type Shard } from "./shard";
import { BUSY, NOPROC } from "./module";
import { answer, body, said } from "./http";
import { append, bytesOf, decode, encode, TermError, textOf, uleb } from "./terms";
import { amountsOf, entryNamed, full, NAMESPACE, quotasOf, releaseNow, shardOf, shardsOf, type Entry, type Key } from "./registry";
import type { Quotas } from "./quotas";
import { Holder } from "./share";

/** The most a request or an answer may hold: one message (contract 02 §6.2). */
const REQUEST_BYTES = MODULE_BYTES;

/** A name of an actor: the same as the door takes for a shard. */
const NAME = /^[a-z0-9_-]{1,64}$/;

/** The address of an actor that was started without a name: the number
 *  of its shard and the serial of its Pid (contract 01 §1.3), which no
 *  name is. It is what the gateway gave when it placed the actor. */
const ADDRESS = /^([1-9][0-9]{0,9})\.([1-9][0-9]{0,19})$/;

/** The name of an entry. */
const ENTRY = /^[a-z0-9_-]{1,64}$/;

/** The shares this isolate holds of the quotas (contract 10 §2.3): an
 *  isolate that ends loses what is left of them, which the counter
 *  counted as used when it gave them. */
export const holder = new Holder();

/** Holds a request that is within its key's rights against the quotas
 *  (contract 10 §2.1, §2.2), before a shard is asked: against its key
 *  first and then against the namespace, as a request, and a start then
 *  against the amounts the shards last said and as a start. Null
 *  if the request may go on, and the answer that refuses it otherwise.
 *  The key that may do everything is bound by none. */
export async function bounded(quotas: DurableObjectNamespace<Quotas>, registry: D1Database, key: Key, start: boolean): Promise<Response | null> {
  if (key.rights.admin === true) return null;
  try {
    const declared = await quotasOf(registry);
    if (declared.size === 0) return null;
    const counter = quotas.get(quotas.idFromName(NAMESPACE));
    /** One use of the rate `quota`, of the key and then of the namespace. */
    const rate = async (quota: string): Promise<Response | null> => {
      for (const of of [key.name, ""]) {
        if (!declared.has(`${quota}|${of}`)) continue;
        const over = await holder.use(counter, quota, of);
        if (over !== null) return answer(429, { error: "quota", quota, of: of === "" ? "namespace" : "key" }, { "Retry-After": String(over.retry) });
      }
      return null;
    };
    const asked = await rate("requests");
    if (asked !== null || !start) return asked;
    // The amounts before the starts: a start they refuse asks no shard,
    // and is no start of the quota (contract 10 §2.1).
    for (const quota of ["actors", "stored"] as const) {
      const amount = declared.get(`${quota}|`);
      if (amount === undefined || (await amountsOf(registry))[quota] < amount) continue;
      // Waiting does not help: an actor must end, or the quota be raised.
      await holder.refused(counter, quota, "");
      return answer(429, { error: "quota", quota, of: "namespace" });
    }
    return await rate("starts");
  } catch (error) {
    // No use is let through uncounted (contract 10 §2.3).
    return answer(503, { error: "no_quota", message: said(error) }, { "Retry-After": "1" });
  }
}

/** For how long the gateway goes by what a shard's answer said of its
 *  overload (contract 10 §3.4). */
const OVERLOAD_TRUST_MS = 1_000;
/** The shards that said they are overloaded, by their objects, each
 *  with the time until which that is gone by. */
const strained = new Map<string, number>();

/** Whether the shard of `object` is taken as overloaded without asking it. */
function overloaded(object: string): boolean {
  const until = strained.get(object);
  if (until === undefined) return false;
  if (Date.now() < until) return true;
  strained.delete(object);
  return false;
}

/** Notes what an answer of the shard of `object` said of its overload,
 *  and gives the answer. */
function heard<T extends { busy?: true }>(object: string, given: T): T {
  if (given.busy === true) strained.set(object, Date.now() + OVERLOAD_TRUST_MS);
  else strained.delete(object);
  return given;
}

/** The answer to what is refused for overload (contract 10 §3.3), as a
 *  shard at its budget is answered. */
function busy(): Response {
  return answer(503, { error: "overloaded" }, { "Retry-After": "1" });
}

/** The most shards one placement asks. */
const MOST_ASKED = 8;

/** The fields of a request: a JSON object of at most a message's size,
 *  or the answer that refuses the body. */
async function fieldsIn(request: Request): Promise<Record<string, unknown> | Response> {
  const text = await body(request, REQUEST_BYTES);
  if (text === null) return answer(413, { error: `a request is at most ${REQUEST_BYTES} bytes` });
  try {
    const parsed: unknown = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(text));
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) throw new Error("an object");
    return parsed as Record<string, unknown>;
  } catch {
    return answer(400, { error: "the body is a JSON object" });
  }
}

/** A failure of a request as the gateway answers it. */
function failure(error: unknown): Response {
  if (error instanceof TermError) {
    return answer(error.code === "too_large" ? 413 : 400, { error: error.code, message: error.message });
  }
  return answer(500, { error: said(error) });
}

/** Places a root actor without a name (specification §10.6): on the
 *  fullest shard that has room by what the shards last said, and on the
 *  next when that one says it is full by now. When none has room by
 *  what was said, those that said they are full are asked themselves,
 *  the least full first: one whose actors were lost with its memory has
 *  not said so. No shard is added here.
 *
 *  A call to a shard that fails is not known to have placed nothing,
 *  so no other shard is asked after it. A request that is sent again
 *  after such an answer may still start a second actor. */
export async function place(request: Request, shards: DurableObjectNamespace<Shard>, registry: D1Database, key: Key, quotas: DurableObjectNamespace<Quotas>): Promise<Response> {
  const fields = await fieldsIn(request);
  if (fields instanceof Response) return fields;
  const what = await target(fields, "start", null, key, registry);
  if (what instanceof Response) return what;
  let input: Uint8Array;
  try {
    input = what.input(null);
  } catch (error) {
    return failure(error);
  }
  const over = await bounded(quotas, registry, key, true);
  if (over !== null) return over;
  let known;
  try {
    known = await shardsOf(registry);
  } catch (error) {
    return answer(503, { error: "no_registry", message: said(error) }, { "Retry-After": "1" });
  }
  if (known.length === 0) return answer(503, { error: "no_namespace", message: "the deployment has no shards yet" });
  const release = await releaseNow(registry);
  const byNumber = (one: { number: number }, other: { number: number }): number => one.number - other.number;
  const roomy = known.filter(({ fill }) => fill < ROOM).sort((one, other) => other.fill - one.fill || byNumber(one, other));
  const saidFull = known.filter(({ fill }) => fill >= ROOM).sort((one, other) => one.fill - other.fill || byNumber(one, other));
  /** Whether a shard said that it is full: the others did not answer. */
  let refused = false;
  // A shard that is overloaded takes no placement (contract 10 §3.3):
  // one that said so is not asked, and the next is.
  const asking = [...roomy, ...saidFull].filter(({ object }) => !overloaded(object));
  let loaded = asking.length < known.length;
  for (const shard of asking.slice(0, MOST_ASKED)) {
    let given: Given;
    try {
      given = heard(shard.object, await shards.get(shards.idFromName(shard.object)).place(input, what.by, release));
    } catch (error) {
      // The object may have spawned the actor before it failed: no
      // other shard is asked, which would start a second.
      return answer(503, { error: "unknown", message: `the shard ${shard.number} failed, and may have started the actor: ${said(error)}` }, { "Retry-After": "1" });
    }
    // At its mark: the next is asked, and this one not again from here
    // until its fill is read again. A shard below its mark that has no
    // room for this actor has none for it elsewhere either (`-5`,
    // below).
    if (given.result === FULL) {
      refused = true;
      full(shard.number);
      continue;
    }
    if (given.result === LOADED) {
      loaded = true;
      continue;
    }
    // Not opened: not a shard to place on. One that stopped may have
    // spawned the actor first, and ends the placement (`-1`, below).
    if (given.result === -2) continue;
    // What every shard would refuse.
    if (given.result < 0) return refusal(given.result);
    const pid = serial(given.output);
    return answer(200, { pid, shard: shard.number, address: `${shard.number}.${pid}`, ...leftOut(given.output, what) }, { "Ravm-Shard": shard.object });
  }
  if (loaded) return busy();
  if (!refused) return answer(503, { error: "no_shard", message: "no shard of the namespace took the request: none is open, or none answered" }, { "Retry-After": "1" });
  return answer(503, { error: "no_room", message: "no shard of the namespace has room for a root actor" }, { "Retry-After": "10" });
}

/** Answers a request of the gateway, `what` being start, send or request;
 *  `shards` is the namespace of the shards, `registry` has its slot
 *  table, and the body is read here. */
export async function gateway(
  request: Request,
  name: string,
  what: string,
  shards: DurableObjectNamespace<Shard>,
  registry: D1Database,
  key: Key,
  quotas: DurableObjectNamespace<Quotas>,
): Promise<Response> {
  const address = ADDRESS.exec(name);
  if (address === null && !NAME.test(name)) return answer(400, { error: "a name is 1 to 64 of a-z, 0-9, _ and -, and an address a shard and a serial" });
  const fields = await fieldsIn(request);
  if (fields instanceof Response) return fields;
  // What the key allows is settled here, before a shard is found.
  const named = address === null ? name : null;
  let of: Target | null = null;
  if (what === "send") {
    if (!may(key, "send", named, null)) return forbidden();
    // When an actor goes to another release is the deployment's to say
    // (contract 09 §8).
    if (key.rights.admin !== true && upgrades(fields.message)) return forbidden();
  } else if (address === null || what !== "start") {
    const found = await target(fields, what as "start" | "request", named, key, registry);
    if (found instanceof Response) return found;
    of = found;
  }
  if (address !== null && what === "start") return answer(400, { error: "an address is of an actor that was started: POST /gateway/start starts one" });
  // Within its rights, and a request the gateway takes: counted from
  // here (contract 10 §2.1).
  const over = await bounded(quotas, registry, key, what === "start");
  if (over !== null) return over;
  if (address !== null) return addressed(Number(address[1]), BigInt(address[2]!), what, fields, of, shards, registry);
  // The shard of the name, by the slot table of the registry
  // (specification §10.3): a copy in memory, held against D1 now and then.
  let object: string | null;
  try {
    object = await shardOf(registry, name);
  } catch (error) {
    return answer(503, { error: "no_registry", message: said(error) }, { "Retry-After": "1" });
  }
  if (object === null) return answer(503, { error: "no_namespace", message: "the deployment has no slot table yet" });
  const response = await asked(shards.get(shards.idFromName(object)), object, name, what, fields, of, null, await releaseNow(registry));
  // Which object the slot table chose, for whoever looks into a request.
  response.headers.set("Ravm-Shard", object);
  return response;
}

/** A request for the actor of an address (specification §10.6): its
 *  shard is the one the address names, by the shards of the registry,
 *  and no slot is asked. */
async function addressed(
  number: number,
  pid: bigint,
  what: string,
  fields: Record<string, unknown>,
  of: Target | null,
  shards: DurableObjectNamespace<Shard>,
  registry: D1Database,
): Promise<Response> {
  if (what === "start") return answer(400, { error: "an address is of an actor that was started: POST /gateway/start starts one" });
  if (pid >= 2n ** 64n) return answer(400, { error: "a serial is less than 2 to the 64" });
  const object = await numbered(registry, number);
  if (object instanceof Response) return object;
  const response = await asked(shards.get(shards.idFromName(object)), object, `${number}.${pid}`, what, fields, of, pid, await releaseNow(registry));
  response.headers.set("Ravm-Shard", object);
  return response;
}

/** The object of the shard `number`, by the shards of the registry, or
 *  the answer that there is none. */
async function numbered(registry: D1Database, number: number): Promise<string | Response> {
  let object: string | undefined;
  try {
    // A shard this isolate does not know may have been added since: the
    // shards are read again for it, and not more than once a second.
    object = (await shardsOf(registry)).find((shard) => shard.number === number)?.object;
    object ??= (await shardsOf(registry, 1_000)).find((shard) => shard.number === number)?.object;
  } catch (error) {
    return answer(503, { error: "no_registry", message: said(error) }, { "Retry-After": "1" });
  }
  return object ?? answer(404, { error: "no_shard", shard: number });
}

const STATUS = ["running", "runnable", "waiting"];
const PRIORITY = ["max", "high", "normal"];

/** The output of `ravm_inspect` (contract 10 §4.5) as the gateway
 *  answers it: of the shard when `whole`, and of an actor otherwise. */
function inspected(output: Uint8Array, whole: boolean): Record<string, unknown> {
  let at = 0;
  const byte = (): number => output[at++]!;
  const count = (): number => {
    let [value, shift] = [0, 0];
    for (;;) {
      const next = byte();
      value += (next & 0x7f) * 2 ** shift;
      shift += 7;
      if (next < 0x80) return value;
    }
  };
  if (whole) {
    const [shard, actors, max_actors, admitted, shard_bytes, runnable, requests, release] = [count(), count(), count(), count(), count(), count(), count(), count()];
    return { shard, actors, max_actors, admitted, shard_bytes, runnable, requests, release };
  }
  const [status, priority, durable] = [STATUS[byte()], PRIORITY[byte()], byte() === 1];
  const [release, mailbox, mailbox_bytes, words, links, monitors] = [count(), count(), count(), count(), count(), count()];
  let name: string | null = null;
  if (byte() === 1) {
    const length = count();
    name = new TextDecoder().decode(output.subarray(at, at + length));
    at += length;
  }
  const requests = count();
  return { status, priority, durable, release, mailbox, mailbox_bytes, words, links, monitors, name, requests, trap_exit: byte() === 1 };
}

/** What an actor or a shard is (contract 10 §4.5): the actor that holds
 *  `name`, or the one of an address, with an empty body, and with no
 *  name the shard the body names (`{"shard": NUMBER}`). Held against the
 *  key first, then a request of the quotas, and refused while the shard
 *  is overloaded, but for the key that may do everything. */
export async function inspect(
  request: Request,
  name: string | null,
  shards: DurableObjectNamespace<Shard>,
  registry: D1Database,
  key: Key,
  quotas: DurableObjectNamespace<Quotas>,
): Promise<Response> {
  const admin = key.rights.admin === true;
  const allowed = key.rights.inspect;
  const address = name === null ? null : ADDRESS.exec(name);
  let number: number | null = null;
  if (name === null) {
    const fields = await fieldsIn(request);
    if (fields instanceof Response) return fields;
    const shard = fields.shard;
    if (Object.keys(fields).length !== 1 || typeof shard !== "number" || !Number.isInteger(shard) || shard < 1 || shard > 0xffff_ffff) {
      return answer(400, { error: "bad_input", message: "the body is {\"shard\": NUMBER}" });
    }
    if (!admin && allowed?.shards !== true) return forbidden();
    number = shard;
  } else {
    if (address === null && !NAME.test(name)) return answer(400, { error: "a name is 1 to 64 of a-z, 0-9, _ and -, and an address a shard and a serial" });
    const text = await body(request, REQUEST_BYTES);
    if (text === null || text.length > 0) return answer(400, { error: "bad_input", message: "an inspection of an actor has no body" });
    if (address !== null && BigInt(address[2]!) >= 2n ** 64n) return answer(400, { error: "a serial is less than 2 to the 64" });
    const may = address === null ? allowed?.names.some((prefix) => name.startsWith(prefix)) : allowed?.addresses;
    if (!admin && may !== true) return forbidden();
    if (address !== null) number = Number(address[1]);
  }
  const over = await bounded(quotas, registry, key, false);
  if (over !== null) return over;
  let object: string | Response | null;
  if (number !== null) object = await numbered(registry, number);
  else {
    try {
      object = await shardOf(registry, name!);
    } catch (error) {
      return answer(503, { error: "no_registry", message: said(error) }, { "Retry-After": "1" });
    }
    if (object === null) return answer(503, { error: "no_namespace", message: "the deployment has no slot table yet" });
  }
  if (object instanceof Response) return object;
  const of = object;
  const outside = !admin;
  if (outside && overloaded(of)) return busy();
  const noted = <T extends { busy?: true }>(given: T): T => (outside ? heard(of, given) : given);
  const shard = shards.get(shards.idFromName(of));
  const release = await releaseNow(registry);
  const none = answer(404, { error: "no_actor", name }, { "Ravm-Shard": of });
  try {
    let serial = address === null ? 0n : BigInt(address[2]!);
    if (name !== null && address === null) {
      const found = noted(await shard.give("whereis", Uint8Array.from(textOf(name)), false, release, outside));
      if (found.result < 0) return refusal(found.result);
      serial = new DataView(found.output.buffer, found.output.byteOffset, 8).getBigUint64(0, true);
      if (serial === 0n) return none;
    }
    const given = noted(await shard.inspect(serial, release, outside));
    if (given.result === NOPROC) return none;
    if (given.result < 0) return refusal(given.result);
    return answer(200, inspected(given.output, serial === 0n), { "Ravm-Shard": of });
  } catch (error) {
    return failure(error);
  }
}

/** What the shard of a name answers a request of the gateway with; of
 *  an address, when `pid` is the serial of its actor. The shard is told
 *  the release of the deployment with the first call, and comes to it
 *  before it does what is asked (specification §11). */
async function asked(shard: DurableObjectStub<Shard>, object: string, name: string, what: string, fields: Record<string, unknown>, of: Target | null, pid: bigint | null, release: number): Promise<Response> {
  // An address whose actor is not there, as a name that nobody holds.
  const none = (result: number): Response => (pid !== null && result === -6 ? answer(404, { error: "no_actor", name }) : refusal(result));
  // A message that has an actor go to another release is taken by a
  // shard that is overloaded too (contract 10 §3.3): the gateway let
  // only the key with `admin` send it.
  const outside = !(of === null && upgrades(fields.message));
  // What the shard said of its overload is gone by, and it is not asked.
  if (outside && overloaded(object)) return busy();
  // An answer to what is taken whatever the load says nothing of it.
  const noted = <T extends { busy?: true }>(given: T): T => (outside ? heard(object, given) : given);
  try {
    if (of !== null && what === "start") {
      const given = heard(object, await shard.give(of.by, of.input(null), false, release, true));
      if (given.result < 0) return refusal(given.result);
      return answer(200, { pid: serial(given.output), ...leftOut(given.output, of) });
    }
    if (of !== null) {
      // For an address the request actor is about its actor, whose Pid
      // is its first argument (contract 07 §3.4).
      const given = heard(object, await shard.request(of.input(pid), of.by, release, true));
      if (given.result < 0) return none(given.result);
      const ended = given as Asked;
      return answer(200, { how: ended.how, reason: ended.reason.length > 0 ? decode(ended.reason) : null });
    }
    const { message } = fieldsOf(fields, ["message"], []);
    // Refused before the name is looked up: a message that has no term is a
    // bad request whoever it is for.
    const document = encodeTerm(message);
    let to = pid;
    if (to === null) {
      const found = noted(await shard.give("whereis", Uint8Array.from(textOf(name)), false, release, outside));
      if (found.result < 0) return refusal(found.result);
      to = BigInt(serial(found.output));
      if (to === 0n) return answer(404, { error: "no_actor", name });
    }
    const sent = noted(await shard.give("send", sending(to, document), false, pid === null ? 0 : release, outside));
    if (sent.result < 0) return none(sent.result);
    return answer(200, { sent: true });
  } catch (error) {
    return failure(error);
  }
}

/** The answer to a request that goes beyond its key (contract 09 §8). */
/** Whether a message in the JSON form is `{upgrade, Release}`, which a
 *  server of the library goes to another release by (specification §11).
 *  The form has one way to write an atom and one to write a tuple. */
function upgrades(message: unknown): boolean {
  const items = (message as { tuple?: unknown } | null)?.tuple;
  if (!Array.isArray(items) || items.length !== 2) return false;
  return (items[0] as { atom?: unknown } | null)?.atom === "upgrade";
}

function forbidden(): Response {
  return answer(403, { error: "forbidden", message: "the key of this request does not allow it" });
}

/** Whether `key` allows `what` of the actor under `name`, or of an
 *  address when `name` is null, through `entry`, or by a module and a
 *  function when that is null (contract 09 §8). A start is of no actor. */
function may(key: Key, what: "start" | "send" | "request", name: string | null, entry: string | null): boolean {
  const { admin, start, reach, address } = key.rights;
  if (admin === true) return true;
  if (what === "start") return entry !== null && (start ?? []).includes(entry);
  const through = name === null ? address : reach;
  if (through === undefined) return false;
  if (name !== null && !reach!.names.some((prefix) => name.startsWith(prefix))) return false;
  return what === "send" || (entry !== null && through.entries.includes(entry));
}

/** What a start or a request spawns: the call of the boundary, and its
 *  input, about the actor `about` if there is one. */
interface Target {
  by: "spawn" | "start";
  input: (about: bigint | null) => Uint8Array;
}

/** The target of a start or a request by its fields, held against the
 *  key first: an entry of the deployment, or a module and a function. An
 *  answer if it is refused. */
async function target(fields: Record<string, unknown>, what: "start" | "request", name: string | null, key: Key, registry: D1Database): Promise<Target | Response> {
  const request = what === "request";
  // The input of a request about an actor ends with the serial of that actor.
  const of = (by: Target["by"], input: Uint8Array): Target => ({ by, input: (about) => (about === null ? input : Uint8Array.from([...input, ...u64(about)])) });
  try {
    if (!("entry" in fields)) {
      if (!may(key, what, name, null)) return forbidden();
      const { module, function: fn, args, durable } = fieldsOf(fields, ["module", "function"], request ? ["args"] : ["args", "durable"]);
      const input = spawning(module, fn, args, !request && durable === true);
      return of("spawn", input);
    }
    const { args } = fieldsOf(fields, ["entry"], ["args"]);
    const named = fields.entry;
    if (typeof named !== "string" || !ENTRY.test(named)) throw new TermError("bad_term", "entry is the name of an entry");
    if (!may(key, what, name, named)) return forbidden();
    let entry: Entry | null;
    try {
      entry = await entryNamed(registry, named);
    } catch (error) {
      return answer(503, { error: "no_registry", message: said(error) }, { "Retry-After": "1" });
    }
    if (entry === null) return answer(404, { error: "no_entry", entry: named });
    // The actor of a request ends with its answer, and is not durable.
    const input = starting(entry, args, !request && entry.durable);
    return of("start", input);
  } catch (error) {
    return failure(error);
  }
}

/** How many of an entry's resources the actor was not granted
 *  (contract 09 §2.6), which `ravm_start` says after the Pid. */
function leftOut(output: Uint8Array, of: Target): { left_out?: number } {
  if (of.by !== "start") return {};
  let [value, shift] = [0, 0];
  for (const byte of output.subarray(8)) {
    value += (byte & 0x7f) * 2 ** shift;
    shift += 7;
    if (byte < 0x80) break;
  }
  return { left_out: value };
}

/** The fields of a body: the required ones, and the optional ones as they
 *  are when they are given. Fields with other names are refused. */
function fieldsOf(
  fields: Record<string, unknown>,
  required: string[],
  optional: string[],
): { module: string; function: string; args: unknown[]; durable: boolean; message: unknown } {
  const known = [...required, ...optional];
  for (const key of Object.keys(fields)) {
    if (!known.includes(key)) throw new TermError("bad_term", `${key} is not a field of this request`);
  }
  for (const key of required) {
    if (!(key in fields)) throw new TermError("bad_term", `${key} is required: a start and a request name an entry, or a module and a function`);
  }
  const module = fields.module;
  const fn = fields.function;
  if (module !== undefined && typeof module !== "string") throw new TermError("bad_term", "module is a string");
  if (fn !== undefined && typeof fn !== "string") throw new TermError("bad_term", "function is a string");
  const args = fields.args === undefined ? [] : fields.args;
  if (!Array.isArray(args)) throw new TermError("bad_term", "args is a list");
  if (fields.durable !== undefined && typeof fields.durable !== "boolean") throw new TermError("bad_term", "durable is true or false");
  return {
    module: module as string,
    function: fn as string,
    args,
    durable: fields.durable as boolean,
    message: fields.message,
  };
}

/** The input of `ravm_spawn` (contract 07 §3.3): the module, the function,
 *  a normal priority, the durable flag, and the arguments as documents. */
function spawning(module: string, fn: string, args: unknown[], durable: boolean): Uint8Array {
  if (args.length > 255) throw new TermError("bad_term", "at most 255 arguments");
  const out = [...textOf(module), ...textOf(fn), 2, durable ? 1 : 0];
  uleb(BigInt(args.length), out);
  for (const argument of args) append(out, bytesOf(encodeTerm(argument)));
  return Uint8Array.from(out);
}

/** The input of `ravm_start` (contract 09 §9.1) for an entry: its module
 *  and function, a normal priority, the durable flag, the arguments as
 *  documents, and the names of the resources it grants. */
function starting(entry: Entry, args: unknown[], durable: boolean): Uint8Array {
  if (args.length > 253) throw new TermError("bad_term", "at most 253 arguments through an entry");
  const out = [...textOf(entry.module), ...textOf(entry.function), 2, durable ? 1 : 0];
  uleb(BigInt(args.length), out);
  for (const argument of args) append(out, bytesOf(encodeTerm(argument)));
  uleb(BigInt(entry.grants.length), out);
  for (const grant of entry.grants) out.push(...textOf(grant));
  return Uint8Array.from(out);
}

/** The input of `ravm_send`: the serial of the actor, and the message as a
 *  document (contract 07 §3.3). */
function sending(serial: bigint, message: Uint8Array): Uint8Array {
  return Uint8Array.from([...u64(serial), ...bytesOf(message)]);
}

/** A serial as the boundary takes it, in eight bytes. */
function u64(serial: bigint): Uint8Array {
  const bytes = new Uint8Array(8);
  new DataView(bytes.buffer).setBigUint64(0, serial, true);
  return bytes;
}

/** A term of the JSON form as a document, within the size of one message. */
function encodeTerm(value: unknown): Uint8Array {
  const document = encode(value);
  if (document.length - 1 > REQUEST_BYTES) throw new TermError("too_large", `a term is at most ${REQUEST_BYTES} bytes`);
  return document;
}

/** The serial of a Pid, as the boundary gives it in eight bytes. */
function serial(output: Uint8Array): string {
  return new DataView(output.buffer, output.byteOffset, 8).getBigUint64(0, true).toString();
}

/** A refusal of the shard, as the gateway answers it (contract 07 §3.7). */
function refusal(result: number): Response {
  switch (result) {
    case -1:
      return answer(503, { error: "stopped" });
    case -2:
      return answer(503, { error: "not_open" });
    case -3:
      return answer(400, { error: "bad_input" });
    case -4:
      return answer(404, { error: "undef" });
    case -5:
      return answer(503, { error: "overloaded" }, { "Retry-After": "1" });
    case -6:
      return answer(404, { error: "noproc" });
    case -7:
      return answer(503, { error: "mailbox_full" }, { "Retry-After": "1" });
    case -8:
      return answer(400, { error: "bad_term" });
    case BUSY:
      return answer(503, { error: "recovering" }, { "Retry-After": "1" });
    case LOADED:
      return busy();
    default:
      return answer(500, { error: `refused with ${result}` });
  }
}
