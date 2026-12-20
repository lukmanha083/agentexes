// The JSON form of terms (contract 02 §10) against the conformance vectors of
// contract 02 §3.2, in both directions. Runs without the Worker:
//
//   node scripts/terms.mjs
import assert from "node:assert/strict";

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
console.log("terms: the vectors of contract 02 §3.2 hold in both directions");
