/** The JSON form of terms (contract 02 §10): what the gateway takes from a
 *  request and gives in an answer. A term is a document of RTF (contract
 *  02 §3.1) once it is encoded, and what a shard gives is decoded from one.
 *
 *    integer          a JSON number that is a safe integer, or {"integer": "−123…"}
 *    binary           a JSON string, as its UTF-8 bytes; {"bytes": "hex"} for any bytes
 *    atom             {"atom": "name"}, 1 to 255 bytes of UTF-8
 *    tuple            {"tuple": [terms]}, at most 65,535
 *    list             an array of terms; [] is nil
 *    float            {"float": 1.5}: finite, and not −0.0
 *    map              {"map": [[key, value], …]}: the pairs in any order, no key twice
 *
 *  Within the Worker a binary may also be a `Uint8Array`, which JSON does
 *  not have: what a host call takes and gives is bytes (`decode` with
 *  `raw`), and is not written as text of twice its length.
 *
 *  Pids, references, capabilities and closures are refused in input: a
 *  request from outside holds none of them (contract 02 §5). An answer is
 *  decoded whatever it holds, in the forms of contract 02 §10. */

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

/** Encodes a value of the JSON form as a document. The work is done with
 *  explicit stacks, so that nesting is bounded by the size of the document
 *  alone (contract 02 §1), and nothing is kept of a term once it is
 *  written: the maps are put in order first, in place, and the document is
 *  then written from the value as it is read. */
export function encode(value: unknown): Uint8Array {
  order(value);
  const out: number[] = [VERSION];
  const work: unknown[] = [value];
  while (work.length > 0) {
    const children = write(view(work.pop()), out);
    // The children go on the stack in reverse, so the first is written first.
    for (let at = children.length - 1; at >= 0; at -= 1) work.push(children[at]);
  }
  return Uint8Array.from(out);
}

/** The document of a text: `bytes` of its UTF-8 (contract 07 §2.3). */
export function textOf(text: string): number[] {
  return bytesOf(utf8(text));
}

/** `bytes`: a `uleb` length and that many bytes (contract 07 §2.3). */
export function bytesOf(bytes: Uint8Array): number[] {
  const out: number[] = [];
  uleb(BigInt(bytes.length), out);
  for (const byte of bytes) out.push(byte);
  return out;
}

/** Appends `items` to `out`, one by one: a spread of a long list into a call
 *  would pass each of them as an argument, which an engine bounds. */
export function append(out: number[], items: ArrayLike<number>): void {
  for (let at = 0; at < items.length; at += 1) out.push(items[at]!);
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

/** The UTF-8 of a string that has no unpaired surrogate: one that has is
 *  refused, not replaced with U+FFFD. */
function utf8(text: string): Uint8Array {
  if (/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/.test(text)) {
    throw new TermError("bad_term", "a string holds an unpaired surrogate");
  }
  return new TextEncoder().encode(text);
}

/** What a value of the JSON form is, one level of it: a term that has no
 *  part, whole, or a container with its parts as they came. */
type View =
  | { is: "integer"; n: bigint }
  | { is: "float"; x: number }
  | { is: "atom"; text: string }
  | { is: "tuple"; items: unknown[] }
  | { is: "map"; pairs: unknown[][] }
  | { is: "nil" }
  | { is: "list"; items: unknown[] }
  // As it came: a text, or bytes in hexadecimal. Its bytes are made when
  // it is written, and not each time it is compared.
  | { is: "binary"; text: string; hex: null; raw?: undefined }
  | { is: "binary"; text: null; hex: string; raw?: undefined }
  | { is: "binary"; text: null; hex: null; raw: Uint8Array };

const NONE: unknown[] = [];

/** The view of `value`, or a refusal of what is no term of the form. A
 *  text is looked at when it is written: one with an unpaired surrogate,
 *  and an atom of no byte or of too many, is refused there. */
function view(value: unknown): View {
  if (typeof value === "number") {
    if (!Number.isSafeInteger(value)) throw new TermError("bad_term", "a number is a safe integer, or an integer in a string");
    return whole(BigInt(value));
  }
  if (typeof value === "string") return { is: "binary", text: value, hex: null };
  if (value instanceof Uint8Array) return { is: "binary", text: null, hex: null, raw: value };
  if (Array.isArray(value)) return value.length === 0 ? { is: "nil" } : { is: "list", items: value };
  if (typeof value === "object" && value !== null) {
    const keys = Object.keys(value);
    const [key] = keys;
    const field = (value as Record<string, unknown>)[key!];
    if (keys.length === 1 && key === "integer" && typeof field === "string" && /^-?(0|[1-9][0-9]*)$/.test(field)) {
      return whole(BigInt(field));
    }
    if (keys.length === 1 && key === "float" && typeof field === "number") {
      // Contract 02 §4: finite, and not −0.0. JSON has no other number.
      if (!Number.isFinite(field) || Object.is(field, -0)) throw new TermError("bad_term", "a float is finite and is not −0.0");
      return { is: "float", x: field };
    }
    if (keys.length === 1 && key === "atom" && typeof field === "string") return { is: "atom", text: field };
    if (keys.length === 1 && key === "bytes" && typeof field === "string" && /^(?:[0-9a-f]{2})*$/.test(field)) {
      return { is: "binary", text: null, hex: field };
    }
    if (keys.length === 1 && key === "tuple" && Array.isArray(field)) {
      if (field.length > TUPLE_MOST) throw new TermError("too_large", "a tuple has at most 65,535 elements");
      return { is: "tuple", items: field };
    }
    const pairs = pairsOf(value);
    if (pairs !== null) return { is: "map", pairs };
  }
  throw new TermError("bad_term", "not a term of the JSON form");
}

function whole(n: bigint): View {
  if (n < INTEGER_LOW || n >= INTEGER_HIGH) throw new TermError("bad_term", "an integer is 64 bits");
  return { is: "integer", n };
}

/** The pairs of `{"map": [[key, value], …]}`, or null for a value that is
 *  not written so. Each pair is a key and a value, or the map is refused. */
function pairsOf(value: unknown): unknown[][] | null {
  // Bytes are no object of the form, and have a key for every byte.
  if (typeof value !== "object" || value === null || Array.isArray(value) || value instanceof Uint8Array) return null;
  const keys = Object.keys(value);
  const field = (value as Record<string, unknown>).map;
  if (keys.length !== 1 || keys[0] !== "map" || !Array.isArray(field)) return null;
  for (const pair of field) {
    if (!Array.isArray(pair) || pair.length !== 2) throw new TermError("bad_term", "a map is pairs of a key and a value");
  }
  return field as unknown[][];
}

/** The parts of a value in which a map may be: the elements of a list or
 *  of a tuple, the pairs of a map, and the two of a pair. */
function partsOf(value: unknown): unknown[] | null {
  if (Array.isArray(value)) return value;
  if (typeof value !== "object" || value === null) return null;
  const tuple = (value as Record<string, unknown>).tuple;
  return Array.isArray(tuple) && Object.keys(value).length === 1 ? tuple : null;
}

/** Puts the pairs of every map in `value` in the order of their keys
 *  (contract 01 §3), which a document needs, in place: a map inside
 *  another before it, since a key that is a map is compared by its own
 *  order. Two keys that are equal are refused, not chosen between. */
function order(value: unknown): void {
  // The containers that are open, how far each is read, and which are maps.
  const open: unknown[][] = [];
  const read: number[] = [];
  const maps: boolean[] = [];
  let next = value;
  for (;;) {
    const pairs = pairsOf(next);
    const parts = pairs ?? partsOf(next);
    if (parts !== null && parts.length > 0) {
      open.push(parts);
      read.push(0);
      maps.push(pairs !== null);
    }
    for (;;) {
      const depth = open.length - 1;
      if (depth < 0) return;
      const parts = open[depth]!;
      if (read[depth]! < parts.length) {
        next = parts[read[depth]!];
        read[depth]! += 1;
        break;
      }
      open.pop();
      read.pop();
      if (maps.pop()) sort(parts as unknown[][]);
    }
  }
}

function sort(pairs: unknown[][]): void {
  pairs.sort((a, b) => compare(a[0], b[0]));
  for (let at = 1; at < pairs.length; at += 1) {
    if (compare(pairs[at - 1]![0], pairs[at]![0]) === 0) throw new TermError("bad_term", "a map has a key twice");
  }
}

/** The rank of a type in the order of terms (contract 01 §3.1), for the
 *  types a request may hold. Integers and floats share one. */
const RANK = { integer: 0, float: 0, atom: 1, tuple: 6, map: 7, nil: 8, list: 9, binary: 10 } as const;

/** Two rows of terms compared pairwise, and what decides if they are equal
 *  as far as the shorter goes. A row of pairs is read by one column of
 *  them: the keys, or the values. */
interface Pairwise {
  as: unknown[];
  bs: unknown[];
  column: 0 | 1 | null;
  at: number;
  tail: number;
}

/** The order of two terms (contract 01 §3): negative, zero or positive.
 *  Their maps are in order already. Without recursion, as the terms are as
 *  deep as a request may be. */
function compare(a: unknown, b: unknown): number {
  const rows: Pairwise[] = [];
  let x = a;
  let y = b;
  for (;;) {
    const decided = ahead(view(x), view(y), rows);
    if (decided !== 0) return decided;
    for (;;) {
      const top = rows.at(-1);
      if (top === undefined) return 0;
      if (top.at < top.as.length && top.at < top.bs.length) {
        x = top.column === null ? top.as[top.at] : (top.as[top.at] as unknown[])[top.column];
        y = top.column === null ? top.bs[top.at] : (top.bs[top.at] as unknown[])[top.column];
        top.at += 1;
        break;
      }
      rows.pop();
      if (top.tail !== 0) return top.tail;
    }
  }
}

/** What decides between `a` and `b` before their parts: nonzero if they
 *  differ there. If they do not, their parts are put on `rows`. */
function ahead(a: View, b: View, rows: Pairwise[]): number {
  if (RANK[a.is] !== RANK[b.is]) return RANK[a.is] - RANK[b.is];
  switch (a.is) {
    case "integer": {
      if (b.is === "float") return mixed(a.n, b.x);
      const { n } = b as typeof a;
      if (a.n === n) return 0;
      return a.n < n ? -1 : 1;
    }
    case "float": {
      if (b.is === "integer") return -mixed(b.n, a.x);
      const { x } = b as typeof a;
      if (a.x === x) return 0;
      return a.x < x ? -1 : 1;
    }
    case "atom":
      return textual(a.text, (b as typeof a).text);
    case "binary": {
      const other = b as typeof a;
      if (a.text !== null && other.text !== null) return textual(a.text, other.text);
      // Lower-case hexadecimal is in the order of its bytes.
      if (a.hex !== null && other.hex !== null) return a.hex < other.hex ? -1 : a.hex > other.hex ? 1 : 0;
      return lexical(binary(a), binary(other));
    }
    case "nil":
      return 0;
    case "tuple": {
      const other = (b as typeof a).items;
      if (a.items.length !== other.length) return a.items.length - other.length;
      rows.push({ as: a.items, bs: other, column: null, at: 0, tail: 0 });
      return 0;
    }
    case "list": {
      const other = (b as typeof a).items;
      // The list that ends first is the smaller, if nothing before decides.
      rows.push({ as: a.items, bs: other, column: null, at: 0, tail: a.items.length - other.length });
      return 0;
    }
    case "map": {
      const other = (b as typeof a).pairs;
      if (a.pairs.length !== other.length) return a.pairs.length - other.length;
      // The keys pairwise, then the values in the order of the keys: the
      // row of the keys is on top, and is read first.
      rows.push({ as: a.pairs, bs: other, column: 1, at: 0, tail: 0 });
      rows.push({ as: a.pairs, bs: other, column: 0, at: 0, tail: 0 });
      return 0;
    }
  }
}

/** An integer against a float, by their values exactly (contract 01
 *  §3.3): of two that are the same number, the integer is the smaller. */
function mixed(n: bigint, x: number): number {
  if (x >= 2 ** 63) return -1;
  if (x < -(2 ** 63)) return 1;
  const whole = BigInt(Math.trunc(x));
  if (n !== whole) return n < whole ? -1 : 1;
  if (!Number.isInteger(x)) return x > 0 ? -1 : 1;
  return -1;
}

/** Two texts in the order of their UTF-8 bytes, which is the order of
 *  their code points, without encoding them: where two code units differ
 *  and both are surrogates or above, a surrogate is of a code point past
 *  every other unit. */
function textual(a: string, b: string): number {
  const most = Math.min(a.length, b.length);
  for (let at = 0; at < most; at += 1) {
    let x = a.charCodeAt(at);
    let y = b.charCodeAt(at);
    if (x === y) continue;
    if (x >= 0xd800 && y >= 0xd800) {
      x += x >= 0xe000 ? -0x800 : 0x2000;
      y += y >= 0xe000 ? -0x800 : 0x2000;
    }
    return x - y;
  }
  return a.length - b.length;
}

/** The bytes of a binary: of its text, or of its hexadecimal. */
function binary(term: Extract<View, { is: "binary" }>): Uint8Array {
  if (term.raw !== undefined) return term.raw;
  if (term.text !== null) return utf8(term.text);
  return Uint8Array.from(term.hex.match(/../g) ?? [], (pair) => parseInt(pair, 16));
}

/** Bytes against bytes, as unsigned: a proper prefix comes first. */
function lexical(a: Uint8Array, b: Uint8Array): number {
  const most = Math.min(a.length, b.length);
  for (let at = 0; at < most; at += 1) {
    if (a[at] !== b[at]) return a[at]! - b[at]!;
  }
  return a.length - b.length;
}

/** Writes the head of a term to `out`: a term that has no part, whole, and
 *  a container with its count, whose parts are returned to be written
 *  next. */
function write(term: View, out: number[]): unknown[] {
  switch (term.is) {
    case "integer":
      out.push(TAG.integer);
      uleb((term.n << 1n) ^ (term.n >> 63n), out);
      return NONE;
    case "float": {
      const bits = new DataView(new ArrayBuffer(8));
      bits.setFloat64(0, term.x, true);
      out.push(TAG.float);
      append(out, new Uint8Array(bits.buffer));
      return NONE;
    }
    case "atom": {
      const bytes = utf8(term.text);
      if (bytes.length < 1 || bytes.length > ATOM_MOST) throw new TermError("bad_term", "an atom is 1 to 255 bytes");
      out.push(TAG.atom, bytes.length);
      append(out, bytes);
      return NONE;
    }
    case "binary":
      out.push(TAG.binary);
      append(out, bytesOf(binary(term)));
      return NONE;
    case "nil":
      out.push(TAG.nil);
      return NONE;
    case "tuple":
    case "list":
      out.push(TAG[term.is]);
      uleb(BigInt(term.items.length), out);
      return term.items;
    case "map": {
      out.push(TAG.map);
      uleb(BigInt(term.pairs.length), out);
      // A document has each key before its value.
      const parts: unknown[] = [];
      for (const pair of term.pairs) parts.push(pair[0], pair[1]);
      return parts;
    }
  }
}

/** A container being read: its items so far, how many it takes, and what
 *  it is made of once they are all there. */
interface Frame {
  count: number;
  items: unknown[];
  build: (items: unknown[]) => unknown;
}

/** Where a term read next goes: a whole term, or a container that takes
 *  more terms first. */
type Step = { done: unknown } | { frame: Frame };

/** Decodes a document of a shard's answer into the JSON form. Only what
 *  the runtime writes is read: the encoding is trusted, and a document
 *  that does not decode is a failure of the runtime, which the caller
 *  answers as one. The work is done with an explicit stack of frames. */
export function decode(document: Uint8Array, raw = false): unknown {
  if (document[0] !== VERSION) throw new Error(`a document of version ${document[0]}`);
  const reader = new Reader(document, 1);
  const frames: Frame[] = [];
  let next = begin(reader, raw);
  for (;;) {
    if ("frame" in next) {
      frames.push(next.frame);
    } else {
      // A whole term is the next item of the container it is in, and that
      // container is whole once it has all of its items.
      let value = next.done;
      for (;;) {
        const top = frames.at(-1);
        if (top === undefined) {
          if (reader.at !== document.length) throw new Error("trailing bytes after a term");
          return value;
        }
        top.items.push(value);
        if (top.items.length < top.count) break;
        frames.pop();
        value = top.build(top.items);
      }
    }
    next = begin(reader, raw);
  }
}

/** The first part of a term: its tag, and what its tag says. With `raw`
 *  a binary is its bytes, a copy of them. */
function begin(reader: Reader, raw: boolean): Step {
  const tag = reader.byte();
  switch (tag) {
    case TAG.integer: {
      const zigzag = reader.uleb();
      const n = (zigzag >> 1n) ^ -(zigzag & 1n);
      return { done: Number.isSafeInteger(Number(n)) ? Number(n) : { integer: n.toString() } };
    }
    case TAG.float: {
      const view = new DataView(reader.take(8).slice().buffer);
      return { done: { float: view.getFloat64(0, true) } };
    }
    case TAG.atom: {
      const length = reader.byte();
      return { done: { atom: new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(reader.take(length)) } };
    }
    case TAG.reference:
    case TAG.pid:
    case TAG.capability: {
      const shard = reader.count();
      const serial = reader.uleb().toString();
      const name = tag === TAG.reference ? "reference" : tag === TAG.pid ? "pid" : "capability";
      return { done: { [name]: { shard, serial } } };
    }
    case TAG.closure: {
      const module = hexOf(reader.take(32));
      const index = reader.count();
      return open(reader.byte(), (captured) => ({ closure: { module, index, captured } }));
    }
    case TAG.tuple:
      return open(reader.count(), (items) => ({ tuple: items }));
    case TAG.nil:
      return { done: [] };
    case TAG.list:
      return open(reader.count(), (items) => items);
    case TAG.map:
      return open(2 * reader.count(), (items) => ({
        map: Array.from({ length: items.length / 2 }, (_, at) => [items[2 * at], items[2 * at + 1]]),
      }));
    case TAG.binary: {
      const bytes = reader.take(reader.count());
      if (raw) return { done: bytes.slice() };
      try {
        return { done: new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes) };
      } catch {
        return { done: { bytes: hexOf(bytes) } };
      }
    }
    default:
      throw new Error(`tag ${tag}`);
  }
}

/** A container of `count` terms, or whole at once when it has none. */
function open(count: number, build: (items: unknown[]) => unknown): Step {
  return count === 0 ? { done: build([]) } : { frame: { count, items: [], build } };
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

function hexOf(bytes: Uint8Array): string {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}
