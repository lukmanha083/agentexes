import compiled from "./built/edge_link_cf.wasm";

type Call = "envelope" | "messages" | "response";

type Exports = {
  memory: WebAssembly.Memory;
  link_input(length: number): number;
  link_output(): number;
} & Record<`link_${Call}`, () => number>;

/** The bytes a device sent are not what they have to be. */
export class Malformed extends Error {
  override name = "Malformed";
}

/** `Refusal::Device` of `edge-link-cf`. */
const DEVICE = -1;

const { memory, ...calls } = new WebAssembly.Instance(compiled).exports as unknown as Exports;

/** What each call takes and gives is told in `crates/edge-link-cf/src/lib.rs`. */
function call(name: Call, input: Uint8Array): Uint8Array {
  const at = calls.link_input(input.length) >>> 0;
  if (at === 0) throw new Error("the module has no memory for the input");
  new Uint8Array(memory.buffer, at, input.length).set(input);
  const length = calls[`link_${name}`]();
  if (length === DEVICE) throw new Malformed(name);
  if (length < 0) throw new Error(`the module refused a call (${length})`);
  return new Uint8Array(memory.buffer, calls.link_output() >>> 0, length).slice();
}

/** The envelope of a request, its signature not verified. */
export function envelope(request: Uint8Array): { device: Uint8Array; signature: Uint8Array; signed: Uint8Array } {
  const out = call("envelope", request);
  return { device: out.subarray(0, 16), signature: out.subarray(16, 80), signed: out.subarray(80) };
}

export interface Message {
  seq: bigint;
  topic: string;
  payload: Uint8Array;
}

/** The messages of a request whose signature was verified. */
export function messages(request: Uint8Array): Message[] {
  const out = call("messages", request);
  const view = new DataView(out.buffer);
  const all: Message[] = [];
  for (let at = 0; at < out.length; ) {
    const topic = at + 16;
    const payload = topic + view.getUint32(at + 8, true);
    const end = payload + view.getUint32(at + 12, true);
    all.push({ seq: view.getBigUint64(at, true), topic: new TextDecoder().decode(out.subarray(topic, payload)), payload: out.slice(payload, end) });
    at = end;
  }
  return all;
}

export interface Told {
  req_hash: Uint8Array;
  kid: Uint8Array;
  now: number;
  up_ack: bigint | null;
  error: [code: number, text: string] | null;
}

/** The envelope of a response, whose last 64 bytes are for the signature,
 *  and the bytes to sign. */
export function response(told: Told): { envelope: Uint8Array; signed: Uint8Array } {
  const text = new TextEncoder().encode(told.error?.[1] ?? "");
  const input = new Uint8Array(58 + text.length);
  const view = new DataView(input.buffer);
  input.set(told.req_hash, 0);
  input.set(told.kid, 32);
  view.setBigInt64(40, BigInt(told.now), true);
  view.setBigInt64(48, told.up_ack ?? -1n, true);
  view.setUint16(56, told.error?.[0] ?? 0, true);
  input.set(text, 58);
  const out = call("response", input);
  const end = 4 + new DataView(out.buffer).getUint32(0, true);
  return { envelope: out.subarray(4, end), signed: out.subarray(end) };
}
