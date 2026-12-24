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
 *
 *  Each body is JSON, in the JSON form of terms (`terms.ts`). */

import { FULL, MODULE_BYTES, ROOM, type Asked, type Given, type Shard } from "./shard";
import { answer, body, said } from "./http";
import { append, bytesOf, decode, encode, TermError, textOf, uleb } from "./terms";
import { full, shardOf, shardsOf } from "./registry";

/** The most a request or an answer may hold: one message (contract 02 §6.2). */
const REQUEST_BYTES = MODULE_BYTES;

/** A name of an actor: the same as the door takes for a shard. */
const NAME = /^[a-z0-9_-]{1,64}$/;

/** The address of an actor that was started without a name: the number
 *  of its shard and the serial of its Pid (contract 01 §1.3), which no
 *  name is. It is what the gateway gave when it placed the actor. */
const ADDRESS = /^([1-9][0-9]{0,9})\.([1-9][0-9]{0,19})$/;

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
export async function place(request: Request, shards: DurableObjectNamespace<Shard>, registry: D1Database): Promise<Response> {
  const fields = await fieldsIn(request);
  if (fields instanceof Response) return fields;
  let input: Uint8Array;
  try {
    const { module, function: fn, args, durable } = fieldsOf(fields, ["module", "function"], ["args", "durable"]);
    input = spawning(module, fn, args, durable === true);
  } catch (error) {
    return failure(error);
  }
  let known;
  try {
    known = await shardsOf(registry);
  } catch (error) {
    return answer(503, { error: "no_registry", message: said(error) }, { "Retry-After": "1" });
  }
  if (known.length === 0) return answer(503, { error: "no_namespace", message: "the deployment has no shards yet" });
  const byNumber = (one: { number: number }, other: { number: number }): number => one.number - other.number;
  const roomy = known.filter(({ fill }) => fill < ROOM).sort((one, other) => other.fill - one.fill || byNumber(one, other));
  const saidFull = known.filter(({ fill }) => fill >= ROOM).sort((one, other) => one.fill - other.fill || byNumber(one, other));
  /** Whether a shard said that it is full: the others did not answer. */
  let refused = false;
  for (const shard of [...roomy, ...saidFull].slice(0, MOST_ASKED)) {
    let given: Given;
    try {
      given = await shards.get(shards.idFromName(shard.object)).place(input);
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
    // Not opened: not a shard to place on. One that stopped may have
    // spawned the actor first, and ends the placement (`-1`, below).
    if (given.result === -2) continue;
    // What every shard would refuse.
    if (given.result < 0) return refusal(given.result);
    const pid = serial(given.output);
    return answer(200, { pid, shard: shard.number, address: `${shard.number}.${pid}` }, { "Ravm-Shard": shard.object });
  }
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
): Promise<Response> {
  const address = ADDRESS.exec(name);
  if (address === null && !NAME.test(name)) return answer(400, { error: "a name is 1 to 64 of a-z, 0-9, _ and -, and an address a shard and a serial" });
  const fields = await fieldsIn(request);
  if (fields instanceof Response) return fields;
  if (address !== null) return addressed(Number(address[1]), BigInt(address[2]!), what, fields, shards, registry);
  // The shard of the name, by the slot table of the registry
  // (specification §10.3): a copy in memory, held against D1 now and then.
  let object: string | null;
  try {
    object = await shardOf(registry, name);
  } catch (error) {
    return answer(503, { error: "no_registry", message: said(error) }, { "Retry-After": "1" });
  }
  if (object === null) return answer(503, { error: "no_namespace", message: "the deployment has no slot table yet" });
  const response = await asked(shards.get(shards.idFromName(object)), name, what, fields, null);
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
  shards: DurableObjectNamespace<Shard>,
  registry: D1Database,
): Promise<Response> {
  if (what === "start") return answer(400, { error: "an address is of an actor that was started: POST /gateway/start starts one" });
  if (pid >= 2n ** 64n) return answer(400, { error: "a serial is less than 2 to the 64" });
  let object: string | undefined;
  try {
    // A shard this isolate does not know may have been added since: the
    // shards are read again for it, and not more than once a second.
    object = (await shardsOf(registry)).find((shard) => shard.number === number)?.object;
    object ??= (await shardsOf(registry, 1_000)).find((shard) => shard.number === number)?.object;
  } catch (error) {
    return answer(503, { error: "no_registry", message: said(error) }, { "Retry-After": "1" });
  }
  if (object === undefined) return answer(404, { error: "no_shard", shard: number });
  const response = await asked(shards.get(shards.idFromName(object)), `${number}.${pid}`, what, fields, pid);
  response.headers.set("Ravm-Shard", object);
  return response;
}

/** What the shard of a name answers a request of the gateway with; of
 *  an address, when `pid` is the serial of its actor. */
async function asked(shard: DurableObjectStub<Shard>, name: string, what: string, fields: Record<string, unknown>, pid: bigint | null): Promise<Response> {
  // An address whose actor is not there, as a name that nobody holds.
  const none = (result: number): Response => (pid !== null && result === -6 ? answer(404, { error: "no_actor", name }) : refusal(result));
  try {
    if (what === "start") {
      const { module, function: fn, args, durable } = fieldsOf(fields, ["module", "function"], ["args", "durable"]);
      const given = await shard.give("spawn", spawning(module, fn, args, durable === true));
      if (given.result < 0) return refusal(given.result);
      return answer(200, { pid: serial(given.output) });
    }
    if (what === "request") {
      const { module, function: fn, args } = fieldsOf(fields, ["module", "function"], ["args"]);
      // For an address the request actor is about its actor, whose Pid
      // is its first argument (contract 07 §3.4).
      const input = spawning(module, fn, args, false);
      const given = await shard.request(pid === null ? input : Uint8Array.from([...input, ...u64(pid)]));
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
      const found = await shard.give("whereis", Uint8Array.from(textOf(name)));
      if (found.result < 0) return refusal(found.result);
      to = BigInt(serial(found.output));
      if (to === 0n) return answer(404, { error: "no_actor", name });
    }
    const sent = await shard.give("send", sending(to, document));
    if (sent.result < 0) return none(sent.result);
    return answer(200, { sent: true });
  } catch (error) {
    return failure(error);
  }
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
    if (!(key in fields)) throw new TermError("bad_term", `${key} is required`);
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
    default:
      return answer(500, { error: `refused with ${result}` });
  }
}
