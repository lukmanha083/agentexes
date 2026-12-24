/** The gateway: the way in from outside (specification §10.3, §10.7). A
 *  request names an actor by its registered name; the name chooses the
 *  shard, by the slot table, and the shard does the rest.
 *
 *    POST /gateway/NAME/start     spawns a root actor, which registers NAME itself
 *    POST /gateway/NAME/send      a message to the actor that holds NAME
 *    POST /gateway/NAME/request   spawns a request actor, and answers how it ended
 *
 *  Each body is JSON, in the JSON form of terms (`terms.ts`). */

import { MODULE_BYTES, type Asked, type Shard } from "./shard";
import { answer, body, said } from "./http";
import { append, bytesOf, decode, encode, TermError, textOf, uleb } from "./terms";
import { shardOf } from "./registry";

/** The most a request or an answer may hold: one message (contract 02 §6.2). */
const REQUEST_BYTES = MODULE_BYTES;

/** A name of an actor: the same as the door takes for a shard. */
const NAME = /^[a-z0-9_-]{1,64}$/;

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
  if (!NAME.test(name)) return answer(400, { error: "a name is 1 to 64 of a-z, 0-9, _ and -" });
  const text = await body(request, REQUEST_BYTES);
  if (text === null) return answer(413, { error: `a request is at most ${REQUEST_BYTES} bytes` });
  let fields: Record<string, unknown>;
  try {
    const parsed: unknown = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(text));
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) throw new Error("an object");
    fields = parsed as Record<string, unknown>;
  } catch {
    return answer(400, { error: "the body is a JSON object" });
  }
  // The shard of the name, by the slot table of the registry
  // (specification §10.3): a copy in memory, held against D1 now and then.
  let object: string | null;
  try {
    object = await shardOf(registry, name);
  } catch (error) {
    return answer(503, { error: "no_registry", message: said(error) }, { "Retry-After": "1" });
  }
  if (object === null) return answer(503, { error: "no_namespace", message: "the deployment has no slot table yet" });
  const response = await asked(shards.get(shards.idFromName(object)), name, what, fields);
  // Which object the slot table chose, for whoever looks into a request.
  response.headers.set("Ravm-Shard", object);
  return response;
}

/** What the shard of a name answers a request of the gateway with. */
async function asked(shard: DurableObjectStub<Shard>, name: string, what: string, fields: Record<string, unknown>): Promise<Response> {
  try {
    if (what === "start") {
      const { module, function: fn, args, durable } = fieldsOf(fields, ["module", "function"], ["args", "durable"]);
      const given = await shard.give("spawn", spawning(module, fn, args, durable === true));
      if (given.result < 0) return refusal(given.result);
      return answer(200, { pid: serial(given.output) });
    }
    if (what === "request") {
      const { module, function: fn, args } = fieldsOf(fields, ["module", "function"], ["args"]);
      const given = await shard.request(spawning(module, fn, args, false));
      if (given.result < 0) return refusal(given.result);
      const ended = given as Asked;
      return answer(200, { how: ended.how, reason: ended.reason.length > 0 ? decode(ended.reason) : null });
    }
    const { message } = fieldsOf(fields, ["message"], []);
    // Refused before the name is looked up: a message that has no term is a
    // bad request whoever it is for.
    const document = encodeTerm(message);
    const found = await shard.give("whereis", Uint8Array.from(textOf(name)));
    if (found.result < 0) return refusal(found.result);
    const pid = serial(found.output);
    if (pid === "0") return answer(404, { error: "no_actor", name });
    const sent = await shard.give("send", sending(BigInt(pid), document));
    if (sent.result < 0) return refusal(sent.result);
    return answer(200, { sent: true });
  } catch (error) {
    if (error instanceof TermError) {
      return answer(error.code === "too_large" ? 413 : 400, { error: error.code, message: error.message });
    }
    return answer(500, { error: said(error) });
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
  const head = new Uint8Array(8);
  new DataView(head.buffer).setBigUint64(0, serial, true);
  return Uint8Array.from([...head, ...bytesOf(message)]);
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
