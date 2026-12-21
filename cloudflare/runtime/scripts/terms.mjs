// The JSON form of terms (contract 02 §10) against the conformance vectors of
// contract 02 §3.2, in both directions. Runs without the Worker:
//
//   node scripts/terms.mjs
import assert from "node:assert/strict";

import { stringify } from "../src/http.ts";
import { decode, encode } from "../src/terms.ts";

const hex = (bytes) => Buffer.from(bytes).toString("hex");
const bytes = (text) => Uint8Array.from(Buffer.from(text, "hex"));

// [the JSON form, its document in hex]: encoded to exactly that document,
// and decoded back to the value.
const both = [
  [0, "010100"],
  [1, "010102"],
  [-1, "010101"],
  [300, "0101d804"],
  [{ atom: "ok" }, "0103026f6b"],
  [[], "0109"],
  [{ tuple: [{ atom: "ok" }, 1] }, "01080203026f6b0102"],
  [[1, 2, 3], "010a03010201040106"],
  ["hi", "010c026869"],
  [{ bytes: "ff00" }, "010c02ff00"],
  [{ integer: "-9223372036854775808" }, "0101ffffffffffffffffff01"],
  [{ float: 1.5 }, "0102000000000000f83f"],
  [{ map: [[{ atom: "a" }, 1]] }, "010b010301610102"],
  [{ map: [] }, "010b00"],
  [{ tuple: [] }, "010800"],
];
for (const [value, document] of both) {
  assert.equal(hex(encode(value)), document, JSON.stringify(value));
  assert.deepEqual(decode(bytes(document)), value, document);
}

// Decoded only: what a shard may give back.
assert.deepEqual(decode(bytes("010503ac02")), { pid: { shard: 3, serial: "300" } });
assert.deepEqual(decode(bytes("010a03010201040106")), [1, 2, 3]);
assert.deepEqual(decode(bytes("010c02ff00")), { bytes: "ff00" });

// What the form does not take is refused.
const refused = [
  1.5,
  {},
  { pid: 1 },
  { atom: "" },
  { atom: "x".repeat(256) },
  { integer: "9223372036854775808" },
  // A float is finite and is not −0.0 (contract 02 §4), and is a number.
  { float: -0 },
  { float: Infinity },
  { float: NaN },
  { float: "1.5" },
  // A map is pairs, and has no key twice: 1 and 1.0 are two keys, "a" and its bytes one.
  { map: [[1]] },
  { map: [[1, 2, 3]] },
  { map: [1, 2] },
  { map: [[1, 2], [1, 3]] },
  { map: [["a", 1], [{ bytes: "61" }, 2]] },
  { map: [[{ map: [[2, 0], [1, 0]] }, 1], [{ map: [[1, 0], [2, 0]] }, 2]] },
];
for (const value of refused) {
  assert.throws(() => encode(value), { code: "bad_term" }, JSON.stringify(value));
}

// The pairs of a map are taken in any order and written in the order of
// their keys (contract 01 §3): numbers by value with the integer before the
// float that is the same number, then atoms, tuples by size, maps by size,
// nil, lists, binaries.
const ordered = [
  { float: -2.5 },
  -1,
  1,
  { float: 1 },
  { float: 1.5 },
  { integer: "9007199254740993" },
  { float: 9007199254740994 },
  { float: 1e300 },
  { atom: "a" },
  { atom: "ab" },
  { atom: "b" },
  { tuple: [] },
  { tuple: [{ atom: "z" }] },
  { tuple: [1, 1] },
  { tuple: [1, 2] },
  { map: [] },
  { map: [[1, 2]] },
  { map: [[1, 3]] },
  { map: [[2, 0]] },
  { map: [[1, 0], [2, 0]] },
  [],
  [1],
  [1, 1],
  [2],
  "",
  "a",
  "ab",
  { bytes: "ff" },
];
const sorted = { map: ordered.map((key, at) => [key, at]) };
const shuffled = { map: [...sorted.map].reverse() };
const interleaved = { map: sorted.map.filter((_, at) => at % 2 === 1).concat(sorted.map.filter((_, at) => at % 2 === 0)) };
assert.equal(hex(encode(shuffled)), hex(encode(sorted)));
assert.equal(hex(encode(interleaved)), hex(encode(sorted)));
assert.deepEqual(decode(encode(shuffled)), sorted);
// A key that is itself a map is ordered before it is compared.
assert.equal(
  hex(encode({ map: [[{ map: [[2, 0], [1, 0]] }, 1]] })),
  hex(encode({ map: [[{ map: [[1, 0], [2, 0]] }, 1]] })),
);
// Keys nested as deep as a request may be are compared without the stack.
let deepKey = 1;
let deeperKey = 2;
for (let level = 0; level < 100_000; level += 1) {
  deepKey = [deepKey];
  deeperKey = [deeperKey];
}
assert.equal(hex(encode({ map: [[deeperKey, 2], [deepKey, 1]] })), hex(encode({ map: [[deepKey, 1], [deeperKey, 2]] })));
assert.throws(() => encode({ tuple: Array.from({ length: 65_536 }, () => 1) }), /65,535/);
// Nesting is bounded by the document, not by the stack: a list 200,000 deep.
let deep = 1;
for (let level = 0; level < 200_000; level += 1) deep = [deep];
const document = encode(deep);
let depth = 0;
for (let at = deep; Array.isArray(at); at = at[0]) depth += 1;
let back = decode(document);
let seen = 0;
while (Array.isArray(back)) {
  back = back[0];
  seen += 1;
}
assert.equal(seen, depth);
assert.equal(back, 1);

// A lone surrogate is refused, a pair is not, and a leading BOM is kept.
assert.throws(() => encode("\ud800"), /unpaired surrogate/);
assert.throws(() => encode({ atom: "\udc00" }), /unpaired surrogate/);
assert.equal(decode(encode("\ud83d\ude00")), "\ud83d\ude00");
assert.equal(decode(bytes("010c05efbbbf6869")), "\ufeffhi");

// The answers are written without recursion: the same JSON as JSON.stringify.
const sample = { tuple: [{ atom: "ok" }, 1, "é\n", [], [1.5, null, true], { a: { b: [] } }] };
assert.equal(stringify(sample), JSON.stringify(sample));
let nested = [];
for (let level = 0; level < 100_000; level += 1) nested = [nested];
assert.equal(stringify(nested).length, 200_002);

console.log("terms: the vectors of contract 02 §3.2 hold in both directions");
