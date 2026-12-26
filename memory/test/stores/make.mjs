// Writes test/stores/<version>.json: what a released version left in its
// store, and what it answered. test/schema.test.ts opens it with the version
// of now. Made once for each version of the store, by the code of that version:
//
//   npx wrangler dev --port 8790 --persist-to <dir> --var ADMIN_TOKEN:make --var TOKEN_SECRET:<32 letters> --var ANTHROPIC_API_KEY:
//   node test/stores/make.mjs http://127.0.0.1:8790 <dir> test/stores/<version>.json

import { globSync, writeFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";

const [url, dir, file] = process.argv.slice(2);
const call = async (path, method, arg, headers) => {
  const response = await fetch(`${url}/t/${path}/${method}`, { method: "POST", headers: { Authorization: "Bearer make", ...headers }, body: JSON.stringify(arg) });
  const { result, error } = await response.json();
  if (error) throw new Error(`${path} ${method}: ${error}`);
  return result;
};
const shop = (method, arg, headers) => call("old", method, arg, headers);
const ana = (method, arg, headers) => call("old/s/user:ana", method, arg, headers);
const JAN = Date.UTC(2026, 0, 5);

await shop("defineOntology", {
  types: ["agent"],
  entities: {
    customer: { description: "A person who buys from us.", name: "full_name" },
    staff: { description: "A person who works for us." },
    order: { description: "What a customer bought.", prefix: "order-" },
  },
  predicates: {
    full_name: { domain: "customer", kind: "string" },
    email: { domain: "customer", kind: "string" },
    customer: { domain: "order", kind: "ref", range: "customer" },
    amount: { domain: "order", kind: "number" },
    refunded: { domain: "order", kind: "number" },
    status: { domain: "order", kind: "string" },
    note: { domain: "order", kind: "string", cardinality: "many", search: true },
    role: { domain: "staff", kind: "string" },
  },
  lifecycles: { status: [[null, "placed"], ["placed", "shipped"]] },
  paths: { last_order: { description: "The order placed last.", from: "customer", steps: [{ predicate: "customer", back: true, latest: true }] } },
  events: { shipped: { description: "An order was sent.", fields: { order: { kind: "ref", type: "order" } }, about: "order", facts: [{ subject: "$order", predicate: "status", value: "shipped" }] } },
});
await shop("share", [{ op: "entity", id: "mia", type: "staff" }, { op: "assert", subject: "mia", predicate: "role", value: "manager" }, { op: "entity", id: "bot", type: "agent" }]);
const orders = (c, o, name) => [
  { op: "entity", id: c, type: "customer" },
  { op: "assert", subject: c, predicate: "full_name", value: name },
  { op: "assert", subject: c, predicate: "email", value: "maria@example.com" },
  { op: "entity", id: o, type: "order" },
  { op: "assert", subject: o, predicate: "customer", value: c },
  { op: "assert", subject: o, predicate: "amount", value: 80, validFrom: JAN },
  { op: "assert", subject: o, predicate: "status", value: "placed", validFrom: JAN },
  { op: "assert", subject: o, predicate: "note", value: "Gift wrap, please." },
];
await shop("transact", [...orders("c1", "order-1", "Maria Chen"), ...orders("c2", "order-2", "M. Chen")]);
await shop("transact", [{ op: "assert", subject: "order-1", predicate: "amount", value: 90, validFrom: JAN }]);
const manager = [{ subject: "$actor", predicate: "role", op: "eq", value: "manager" }];
await shop("definePolicy", { id: "ask", action: "refund", effect: "ask", when: [], by: manager, effects: [{ op: "assert", subject: "$target", predicate: "refunded" }] });
await shop("definePolicy", { id: "bot-reads", action: "read", effect: "allow", reads: [{ subject: "*", predicate: "note" }] });
for (const action of ["merge", "judgeRun", "reviewSkill"]) await shop("definePolicy", { id: action, action, effect: "allow", when: manager });
const { token } = await shop("createToken", { name: "of the bot", actor: "bot" });
if (!token) throw new Error("no token");

const refund = (target, amount) => ({ actor: "bot", action: "refund", target, params: { amount }, effects: [{ op: "assert", subject: target, predicate: "refunded", value: amount }] });
const first = await shop("act", refund("order-1", 20), { "Idempotency-Key": "once" });
await shop("decide", { actor: "mia", actions: [first.actionId], approve: true, standing: { until: 4_000_000_000_000, any: ["$target"], atMost: { amount: 20 } } });
const second = await shop("act", refund("order-1", 50));
await shop("merge", { actor: "mia", from: "c2", into: "c1", reason: "the same email" });
await shop("transact", [{ op: "claim", subject: "order-1", predicate: "shipped", value: { order: "order-1" }, evidence: "It is on its way." }]);
const { id: run } = await shop("startRun", { actor: "bot", goal: "Pack the order" });
await shop("addStep", { actor: "bot", run, tool: "pack", input: { order: 1 }, output: "done", tokens: { input: 5, output: 7 } });
const skill = await shop("proposeSkill", { actor: "bot", name: "pack", when: "an order is to be packed", how: "Wrap it.", for: ["*"] });
await shop("useSkill", { actor: "bot", run, id: skill.id });
await shop("endRun", { actor: "bot", run, result: "reached" });
await shop("judgeRun", { actor: "mia", run, reached: true });
await shop("reviewSkill", { actor: "mia", id: skill.id, approve: true });
await shop("addMessages", { actor: "bot", session: "s1", with: "c1", messages: [{ role: "user", text: "Where is my parcel?", at: JAN }, { role: "assistant", text: "On its way.", at: JAN + 1 }] });
await shop("summarize", { actor: "bot", session: "s1", upTo: 1, text: "Asked for the parcel." });
await ana("transact", [{ op: "entity", id: "c9", type: "customer" }, { op: "assert", subject: "c9", predicate: "full_name", value: "Ana Diaz" }]);
await ana("addMessages", { actor: "bot", session: "a1", with: "c9", messages: [{ role: "user", text: "I like jasmine tea.", at: JAN }] });
await shop("flushIndex");
await ana("flushIndex");

const asBot = { "X-Actor": "bot" };
// None that changes with time, as `inbox`, from which an action is gone after 7 days.
const reads = [];
const keep = async (path, method, arg, headers) => reads.push({ path, method, arg, headers, answer: await call(path, method, arg, headers) });
for (const subject of ["order-1", "order-2", "c1", "c2", "mia"]) await keep("old", "recall", { subject });
await keep("old", "recall", { subject: "c2", asOfTx: 4 });
await keep("old", "recall", { subject: "order-1" }, asBot);
await keep("old", "history", { subject: "order-1", predicate: "amount" });
await keep("old", "claims", {});
await keep("old", "resolve", { type: "order", name: "M. Chen", path: "last_order" });
await keep("old", "graph", { from: "c2", hops: 2 });
await keep("old", "explain", first.actionId);
await keep("old", "explain", second.actionId);
await keep("old", "approvals");
await keep("old", "run", { id: run });
await keep("old", "skills", { state: "any" });
await keep("old", "session", { id: "s1", actor: "bot" });
await keep("old", "tokens");
await keep("old", "compile", { query: "gift wrap" });
await keep("old", "context", { actor: "bot", query: "parcel", session: "s2", with: "c1" });
await keep("old/s/user:ana", "recall", { subject: "c9" });
await keep("old/s/user:ana", "context", { actor: "bot", query: "tea", session: "a2", with: "c9" });

// What the files hold. The tables that fts5 keeps for itself are made anew from the text.
const stores = {};
for (const path of globSync(`${dir}/**/*.sqlite`)) {
  const db = new DatabaseSync(path, { readOnly: true });
  const tables = db.prepare("SELECT name, sql FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '\\_cf\\_%' ESCAPE '\\'").all();
  if (!tables.some((t) => t.name === "txs")) continue;
  const own = tables.filter((t) => !/_text_(data|idx|content|docsize|config)$/.test(t.name));
  const place = db.prepare("SELECT value FROM about WHERE name = 'place'").get();
  stores[place ? `${JSON.parse(place.value).tenant}/${JSON.parse(place.value).space}` : "old"] = {
    schema: db.prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL").all().map((r) => r.sql).filter((s) => !/_cf_|_text_(data|idx|content|docsize|config)/.test(s)),
    rows: Object.fromEntries(own.map(({ name }) => [name, db.prepare(`SELECT ${name.endsWith("_text") ? "rowid, " : ""}* FROM ${name}`).all().map((row) => Object.fromEntries(Object.entries(row).map(([k, v]) => [k, v instanceof Uint8Array ? { bytes: Buffer.from(v).toString("base64") } : v])))])),
  };
}
writeFileSync(file, `${JSON.stringify({ stores, reads }, null, 1)}\n`);
console.log(Object.entries(stores).map(([name, s]) => `${name}: ${Object.values(s.rows).flat().length} rows, empty: ${Object.entries(s.rows).filter(([, r]) => r.length === 0).map(([t]) => t).join(" ")}`).join("\n"), `\n${reads.length} reads`);
