/** The JSON form of terms (contract 02 §10): what the gateway takes from a
 *  request and gives in an answer. A term is a document of RTF (contract
 *  02 §3.1) once it is encoded, and what a shard gives is decoded from one.
 *
 *    integer          a JSON number that is a safe integer, or {"integer": "−123…"}
 *    binary           a JSON string, as its UTF-8 bytes; {"bytes": "hex"} for any bytes
 *    atom             {"atom": "name"}, 1 to 255 bytes of UTF-8
 *    tuple            {"tuple": [terms]}, at most 65,535
 *    list             an array of terms; [] is nil
 *
 *  Floats and maps have no form here yet, and nor have Pids, references,
 *  capabilities and closures in input: a request from outside holds none of
 *  them (contract 02 §5). A decoded answer may hold them, in the form
 *  `{"pid": {"shard": 1, "serial": "2"}}` and the like. */

const TAG = {
  integer: 0x01,
  float: 0x02,
  atom: 0x03,
  reference: 0x04,
  pid: 0x05,
  capability: 0x06,
  closure: 0x07,
  tuple: 0x08,
  nil: 0x09,
  list: 0x0a,
  map: 0x0b,
  binary: 0x0c,
} as const;

const VERSION = 0x01;
const TUPLE_MOST = 65_535;
const ATOM_MOST = 255;
const INTEGER_LOW = -(2n ** 63n);
const INTEGER_HIGH = 2n ** 63n;

/** Why a value has no term: `bad_term` for a value of the wrong shape,
 *  `too_large` for a term past its limit of contract 02 §6. */
export class TermError extends Error {
  readonly code: "bad_term" | "too_large";

  constructor(code: "bad_term" | "too_large", message: string) {
    super(message);
    this.code = code;
  }
}

/** Encodes a value of the JSON form as a document. */
export function encode(value: unknown): Uint8Array {
  const out: number[] = [VERSION];
  term(value, out);
  return Uint8Array.from(out);
}

/** The document of a text: `bytes` of its UTF-8 (contract 07 §2.3). */
export function textOf(text: string): number[] {
  return bytesOf(new TextEncoder().encode(text));
}

/** `bytes`: a `uleb` length and that many bytes (contract 07 §2.3). */
export function bytesOf(bytes: Uint8Array): number[] {
  const out: number[] = [];
  uleb(BigInt(bytes.length), out);
  for (const byte of bytes) out.push(byte);
  return out;
}

/** A `uleb` of `n`, minimal (contract 02 §2). */
export function uleb(n: bigint, out: number[]): void {
  let rest = n;
  do {
    let group = Number(rest & 0x7fn);
    rest >>= 7n;
    if (rest > 0n) group |= 0x80;
    out.push(group);
  } while (rest > 0n);
}

function term(value: unknown, out: number[]): void {
  if (typeof value === "number") {
    if (!Number.isSafeInteger(value)) throw new TermError("bad_term", "a number is a safe integer, or an integer in a string");
    return integer(BigInt(value), out);
  }
  if (typeof value === "string") {
    out.push(TAG.binary, ...textOf(value));
    return;
  }
  if (Array.isArray(value)) {
    if (value.length === 0) {
      out.push(TAG.nil);
      return;
    }
    out.push(TAG.list);
    uleb(BigInt(value.length), out);
    for (const element of value) term(element, out);
    return;
  }
  if (typeof value === "object" && value !== null) {
    const keys = Object.keys(value);
    const [key] = keys;
    const field = (value as Record<string, unknown>)[key!];
    if (keys.length === 1 && key === "integer" && typeof field === "string" && /^-?(0|[1-9][0-9]*)$/.test(field)) {
      return integer(BigInt(field), out);
    }
    if (keys.length === 1 && key === "atom" && typeof field === "string") {
      const bytes = new TextEncoder().encode(field);
      if (bytes.length < 1 || bytes.length > ATOM_MOST) throw new TermError("bad_term", "an atom is 1 to 255 bytes");
      out.push(TAG.atom, bytes.length, ...bytes);
      return;
    }
    if (keys.length === 1 && key === "bytes" && typeof field === "string" && /^(?:[0-9a-f]{2})*$/.test(field)) {
      const bytes = Uint8Array.from(field.match(/../g) ?? [], (pair) => parseInt(pair, 16));
      out.push(TAG.binary, ...bytesOf(bytes));
      return;
    }
    if (keys.length === 1 && key === "tuple" && Array.isArray(field)) {
      if (field.length > TUPLE_MOST) throw new TermError("too_large", "a tuple has at most 65,535 elements");
      out.push(TAG.tuple);
      uleb(BigInt(field.length), out);
      for (const element of field) term(element, out);
      return;
    }
  }
  throw new TermError("bad_term", "not a term of the JSON form");
}

function integer(n: bigint, out: number[]): void {
  if (n < INTEGER_LOW || n >= INTEGER_HIGH) throw new TermError("bad_term", "an integer is 64 bits");
  out.push(TAG.integer);
  uleb((n << 1n) ^ (n >> 63n), out);
}

/** Decodes a document of a shard's answer into the JSON form. Only what
 *  the runtime writes is read: the encoding is trusted, and a document
 *  that does not decode is a failure of the runtime, which the caller
 *  answers as one. */
export function decode(document: Uint8Array): unknown {
  if (document[0] !== VERSION) throw new Error(`a document of version ${document[0]}`);
  const reader = new Reader(document, 1);
  const value = read(reader);
  if (reader.at !== document.length) throw new Error("trailing bytes after a term");
  return value;
}

class Reader {
  readonly bytes: Uint8Array;
  at: number;

  constructor(bytes: Uint8Array, at: number) {
    this.bytes = bytes;
    this.at = at;
  }

  byte(): number {
    if (this.at >= this.bytes.length) throw new Error("truncated");
    return this.bytes[this.at++]!;
  }

  uleb(): bigint {
    let value = 0n;
    for (let shift = 0n; ; shift += 7n) {
      const group = this.byte();
      value |= BigInt(group & 0x7f) << shift;
      if ((group & 0x80) === 0) return value;
    }
  }

  count(): number {
    return Number(this.uleb());
  }

  take(length: number): Uint8Array {
    if (this.at + length > this.bytes.length) throw new Error("truncated");
    const bytes = this.bytes.subarray(this.at, this.at + length);
    this.at += length;
    return bytes;
  }
}

function read(reader: Reader): unknown {
  const tag = reader.byte();
  switch (tag) {
    case TAG.integer: {
      const zigzag = reader.uleb();
      const n = (zigzag >> 1n) ^ -(zigzag & 1n);
      return Number.isSafeInteger(Number(n)) ? Number(n) : { integer: n.toString() };
    }
    case TAG.float: {
      const view = new DataView(reader.take(8).slice().buffer);
      return { float: view.getFloat64(0, true) };
    }
    case TAG.atom: {
      const length = reader.byte();
      return { atom: new TextDecoder("utf-8", { fatal: true }).decode(reader.take(length)) };
    }
    case TAG.reference:
    case TAG.pid:
    case TAG.capability: {
      const shard = reader.count();
      const serial = reader.uleb().toString();
      const name = tag === TAG.reference ? "reference" : tag === TAG.pid ? "pid" : "capability";
      return { [name]: { shard, serial } };
    }
    case TAG.closure: {
      const module = hexOf(reader.take(32));
      const index = reader.count();
      const captured = Array.from({ length: reader.byte() }, () => read(reader));
      return { closure: { module, index, captured } };
    }
    case TAG.tuple:
      return { tuple: Array.from({ length: reader.count() }, () => read(reader)) };
    case TAG.nil:
      return [];
    case TAG.list:
      return Array.from({ length: reader.count() }, () => read(reader));
    case TAG.map: {
      const pairs = Array.from({ length: reader.count() }, () => [read(reader), read(reader)]);
      return { map: pairs };
    }
    case TAG.binary: {
      const bytes = reader.take(reader.count());
      try {
        return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
      } catch {
        return { bytes: hexOf(bytes) };
      }
    }
    default:
      throw new Error(`tag ${tag}`);
  }
}

function hexOf(bytes: Uint8Array): string {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}
