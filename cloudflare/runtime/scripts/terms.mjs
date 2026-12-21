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
];
for (const [value, document] of both) {
  assert.equal(hex(encode(value)), document, JSON.stringify(value));
  assert.deepEqual(decode(bytes(document)), value, document);
}

// Decoded only: what a shard may give back.
assert.deepEqual(decode(bytes("0102000000000000f83f")), { float: 1.5 });
assert.deepEqual(decode(bytes("010503ac02")), { pid: { shard: 3, serial: "300" } });
assert.deepEqual(decode(bytes("010b010301610102")), { map: [[{ atom: "a" }, 1]] });
assert.deepEqual(decode(bytes("010a03010201040106")), [1, 2, 3]);
assert.deepEqual(decode(bytes("010c02ff00")), { bytes: "ff00" });

// What the form does not take is refused.
for (const value of [1.5, {}, { pid: 1 }, { atom: "" }, { atom: "x".repeat(256) }, { map: [] }, { integer: "9223372036854775808" }]) {
  assert.throws(() => encode(value), JSON.stringify(value));
}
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
