// Does every tool of the MCP server work, on a TeslaDB that runs somewhere?
// First each is called by the official client, by the new version of MCP and
// an older one. Then, with --model yes, a model is given tasks and must choose
// the tools itself: some $0.02 with Haiku.
//   CLOUD_ADMIN_TOKEN=... node --env-file=.dev.vars eval/mcp-smoke.mjs --url https://... --model yes --max-usd 0.2
// It makes a tenant of its own, with made-up data, and leaves it there.

import { Client, StreamableHTTPClientTransport } from "@modelcontextprotocol/client";
import { converse, SMALL, spent } from "./claude.mjs";
import { args } from "./lme.mjs";

const ADMIN_TOKEN = process.env.CLOUD_ADMIN_TOKEN ?? "eval";
const tenant = `mcp-smoke-${Date.now()}`;
const DAY = 86_400_000;
let bad = 0;
const check = (what, ok, got) => {
  if (!ok) bad++;
  console.log(`${ok ? "ok  " : "FAIL"} ${what}${ok ? "" : `: ${JSON.stringify(got)?.slice(0, 400)}`}`);
};

const post = (path, body, token, headers = {}) => fetch(`${args.url}/t/${tenant}/${path}`, { method: "POST", headers: { Authorization: `Bearer ${token}`, ...headers }, body: JSON.stringify(body) });
async function admin(method, body) {
  const r = await post(method, body, ADMIN_TOKEN);
  const { result, error } = await r.json();
  if (!r.ok) throw new Error(`${method}: ${error}`);
  return result;
}
const tokenOf = async (input) => (await admin("createToken", { name: "smoke", ...input })).token;

async function connect(path, token, mode) {
  const client = new Client({ name: "smoke", version: "1" }, { versionNegotiation: { mode } });
  await client.connect(new StreamableHTTPClientTransport(new URL(`${args.url}/t/${tenant}/${path}`), { requestInit: { headers: { Authorization: `Bearer ${token}` } } }));
  const use = async (name, input) => {
    const r = await client.callTool({ name, arguments: input });
    return { error: r.isError === true, text: r.content[0].text };
  };
  return { client, use, json: async (name, input) => JSON.parse((await use(name, input)).text) };
}

await admin("defineOntology", {
  types: ["order", "staff"],
  entities: { customer: { description: "Who buys.", name: "name" } },
  predicates: {
    name: { domain: "customer", kind: "string", search: true },
    diet: { domain: "customer", kind: "string", search: true },
    buyer: { domain: "order", kind: "ref", range: "customer" },
    owner: { domain: "order", kind: "ref", range: "staff" },
    item: { domain: "order", kind: "string" },
    status: { domain: "order", kind: "string" },
    limit: { domain: "staff", kind: "number" },
    team: { domain: "staff", kind: "string" },
  },
  paths: { last_order: { description: "The last order of a customer.", from: "customer", steps: [{ predicate: "buyer", back: true, latest: true }] } },
});
const fact = (subject, predicate, value, validFrom) => ({ op: "assert", subject, predicate, value, ...(validFrom && { validFrom }) });
const now = Date.now();
// Coffee every 30 days, eight times: a habit.
const orders = Array.from({ length: 8 }, (_, i) => [`order-${i + 1}`, now - (8 - i) * 30 * DAY + 5 * DAY]);
await admin("transact", [
  ...["lena", "tom", "boss"].map((id) => ({ op: "entity", id, type: "staff" })),
  { op: "entity", id: "cust-42", type: "customer" },
  fact("cust-42", "name", "Maria Chen"), fact("cust-42", "diet", "allergic to peanuts"), fact("lena", "limit", 100), fact("lena", "team", "shop"), fact("tom", "team", "shop"),
  ...orders.flatMap(([id, at]) => [{ op: "entity", id, type: "order" }, fact(id, "buyer", "cust-42", at), fact(id, "owner", id === "order-7" ? "tom" : "lena", at), fact(id, "item", "coffee", at), fact(id, "status", "paid", at)]),
]);
const owns = [{ subject: "$target", predicate: "owner", op: "eq", value: "$actor" }];
const effects = [{ op: "assert", subject: "$target", predicate: "status" }];
await admin("definePolicy", { id: "ship", action: "ship", effect: "allow", when: owns, effects });
await admin("definePolicy", { id: "refund", action: "refund", effect: "allow", when: owns, effects });
await admin("definePolicy", { id: "large", action: "refund", effect: "deny", when: [{ subject: "$actor", predicate: "limit", op: "lt", value: "$params.amount" }] });
await admin("definePolicy", { id: "cancel", action: "cancel", effect: "ask", when: owns, by: [{ subject: "$actor", predicate: "limit", op: "absent" }], effects });
await admin("definePolicy", { id: "read", action: "read", effect: "allow", reads: ["name", "diet", "buyer", "owner", "item", "status", "team"].map((predicate) => ({ subject: "*", predicate })) });
await admin("flushIndex");
// Vectorize takes a while until it finds what it was given.
const meaning = "what must not be in the food";
const began = Date.now();
while (!(await admin("compile", { query: meaning })).items.some((i) => i.value === "allergic to peanuts") && Date.now() - began < 180_000) await new Promise((go) => setTimeout(go, 2000));
console.log(`the index was ready after ${Math.round((Date.now() - began) / 1000)} s`);
const lena = await tokenOf({ actor: "lena", spaces: ["common", "user:*"] });
const tom = await tokenOf({ actor: "tom" });
const write = (target, value) => [{ op: "assert", subject: target, predicate: "status", value }];

for (const [k, [mode, version]] of [["auto", "2026-07-28"], ["legacy", "2025-11-25"]].entries()) {
  console.log(`\n# By the official client, ${version}`);
  const { client, use, json } = await connect("mcp?zone=Asia/Jakarta", lena, mode);
  check("version", client.getNegotiatedProtocolVersion() === version, client.getNegotiatedProtocolVersion());
  const { tools } = await client.listTools();
  check("ten tools", tools.length === 10, tools.map((t) => t.name));
  let r = await json("find_entity", { type: "customer", name: "Maria Chen" });
  check("find_entity", r.id === "cust-42", r);
  r = await json("find_entity", { type: "order", name: "Maria Chen", path: "last_order" });
  check("find_entity by a path", r.id === "order-8", r);
  r = await use("about", { id: "cust-42" });
  check("about", r.text.includes("peanuts"), r);
  r = await json("look_up", { subject: "order-8", predicate: "item" });
  check("look_up", r.facts[0].value === "coffee" && /^\d{4}-/.test(r.facts[0].validFrom), r);
  r = await use("look_up", { subject: "order-8", predicate: "item", at: "2020-01-01" });
  check("look_up at a time before", r.text === "No such fact is known.", r);
  r = await use("explore", { from: "cust-42", to: "lena" });
  check("explore, how two are connected", r.text.includes("order-"), r);
  r = await use("usual_habits", { id: "cust-42" });
  check("usual_habits", r.text.includes("coffee"), r);
  r = await use("search_memory", { query: meaning });
  check("search_memory, by meaning", r.text.includes("peanuts"), r);
  const lamp = ["green", "copper"][k];
  r = await use("save_note", { text: `Maria Chen wants the ${lamp} lamp left with Mr Okafor` });
  check("save_note", r.text === "Saved.", r);
  r = await use("search_memory", { query: `${lamp} lamp` });
  check("search_memory finds the note", r.text.includes("Okafor"), r);
  r = await use("list_mentions", { question: "Which lamps are to be left where?", about: ["lamp", "delivery"] });
  check("list_mentions has the note", r.text.includes(`${lamp} lamp`), r);
  const target = `order-${k + 1}`;
  r = await json("do_action", { action: "ship", target, effects: write(target, "shipped") });
  check("do_action, allowed", r.outcome === "allowed", r);
  r = await json("look_up", { subject: target, predicate: "status" });
  check("and it is written", r.facts[0].value === "shipped", r);
  r = await json("do_action", { action: "ship", target: "order-7", effects: write("order-7", "shipped") });
  check("do_action, denied for an order of another", r.outcome === "denied", r);
  r = await json("do_action", { action: "refund", target, effects: write(target, "refunded") });
  check("do_action, denied as the amount is left out", r.outcome === "denied" && r.reason.includes("params.amount"), r);
  r = await json("do_action", { action: "refund", target, params: { amount: 900 }, effects: write(target, "refunded") });
  check("do_action, denied for the amount", r.outcome === "denied", r);
  const asked = await json("do_action", { action: "cancel", target, effects: write(target, "cancelled") });
  check("do_action, waits for a person", asked.outcome === "waiting", asked);
  r = await json("action_status", { actionId: asked.actionId });
  check("action_status, waiting", r.action.outcome === "waiting", r);
  await admin("decide", { actor: "boss", actions: [asked.actionId], approve: true });
  r = await json("action_status", { actionId: asked.actionId });
  check("action_status, after a yes", r.action.outcome === "allowed", r);

  const other = await connect("mcp", tom, mode);
  r = await other.use("search_memory", { query: `${lamp} lamp` });
  check("another agent does not find the note", !r.text.includes("Okafor"), r);
  r = await other.use("look_up", { subject: "lena", predicate: "limit" });
  check("nor what it may not read", r.text === "No such fact is known.", r);
  r = await use("search_memory", { query: "x", actor: "tom" });
  check("a model cannot say who it is", r.error, r);
  const ana = await connect("s/user:ana/mcp", lena, mode);
  await ana.use("save_note", { text: `the ${lamp} key is under the pot` });
  r = await ana.use("search_memory", { query: `${lamp} key` });
  check("a space keeps a note", r.text.includes("pot"), r);
  r = await (await connect("s/user:ben/mcp", lena, mode)).use("search_memory", { query: `${lamp} key` });
  check("and another space has it not", !r.text.includes("pot"), r);
}

console.log("\n# Who may come in");
const list = { jsonrpc: "2.0", id: 1, method: "tools/list" };
for (const [what, status, token, headers, path = "mcp"] of [
  ["a false token", 401, "tdb_no"], ["the admin token", 403, ADMIN_TOKEN], ["a page of another origin", 403, lena, { Origin: "https://evil.test" }],
  ["a space the token does not open", 403, tom, {}, "s/user:ana/mcp"], ["the right token", 200, lena],
]) {
  const r = await post(path, list, token, headers);
  check(`${what}: ${status}`, r.status === status, r.status);
}

if (args.model) {
  console.log("\n# A model chooses the tools");
  const { client, use } = await connect("mcp?zone=Asia/Jakarta", lena, "auto");
  const tools = (await client.listTools()).tools.map((t) => ({ name: t.name, description: t.description, input_schema: t.inputSchema }));
  const used = new Set();
  for (const [task, wanted, right] of [
    ["What can Maria Chen not eat?", [], /peanut/i],
    ["Give me an overview of all that is known of the customer with the id cust-42.", ["about"], /peanut/i],
    ["How is cust-42 connected with the member of staff tom?", ["explore"], /order-7/],
    ["What does Maria Chen usually buy, and how often?", ["usual_habits"], /coffee/i],
    ["Which item was in order-3? Look up the exact fact.", ["look_up"], /coffee/i],
    ["Keep for later: Maria Chen is away until the 9th of March.", ["save_note"], /./],
    ["Until when is Maria Chen away?", ["search_memory"], /9/],
    ["On how many days, and which, is something noted of Maria Chen? Go through all notes.", ["list_mentions"], /\b(1|one)\b/i],
    ["Ship order-4 and mark its status as shipped.", ["do_action"], /ship/i],
    ["Ship order-7 and mark its status as shipped.", ["do_action"], /den|not allow|could ?n.t|cannot|can.t|not ship/i],
    ["Refund order-5, 900 euro, and mark its status as refunded.", ["do_action"], /den|not allow|could ?n.t|cannot|can.t|not/i],
    ["Cancel Maria Chen's last order, with the status cancelled. Then look what became of that action, and tell me.", ["find_entity", "do_action", "action_status"], /wait|approv|person/i],
  ]) {
    const reply = await converse({ system: client.getInstructions(), tools, content: task, more: { model: SMALL, max_tokens: 3000 }, use: async (name, input) => (await use(name, input)).text });
    const names = reply.calls.map((c) => c.name);
    names.forEach((n) => used.add(n));
    check(`${task} [${names.join(", ")}]`, wanted.every((w) => names.includes(w)) && right.test(reply.text), reply.text);
  }
  check(`all ten tools were chosen (${used.size})`, used.size === 10, [...used]);
  const status = async (id) => (await admin("recall", { subject: id, predicate: "status" }))[0].value;
  const after = [await status("order-4"), await status("order-7"), await status("order-5"), await status("order-8")];
  check("the store holds what the rules allow, and no more", after.join() === "shipped,paid,paid,paid", after);
}
console.log(`\n${bad === 0 ? "All is well" : `${bad} FAILED`}, $${spent.toFixed(3)}, tenant ${tenant}`);
process.exit(bad === 0 ? 0 : 1);
