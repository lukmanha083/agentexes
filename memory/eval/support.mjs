// Acting rightly: does an agent of a support desk make fewer mistakes with
// facts under an ontology than with a search over the log of what was said?
//
// A year of a support desk is simulated: orders, who owns them, the refund
// limits of staff, holds on accounts; all of it changes, and some of it is
// corrected afterwards. Each event is written twice: as a message in a log,
// in prose, and as facts, as the desk's own software would write them. The
// right answers come from the simulation, not from the store and not from a
// model, so nothing is judged.
//
// This calls the Claude API and costs money. Start the servers as in
// longmemeval.mjs, then:
//   node --env-file=.dev.vars eval/support.mjs --max-usd 8 --out eval/data/support.jsonl
// --dry yes simulates, fills the shards and tries the gate, and asks no model.

import { appendFileSync } from "node:fs";
import { converse, final, MODEL, spent } from "./claude.mjs";
import { DAY, day, get, int, log, NOW, ORDERS, pick, shuffle, slug, STAFF, truth, writes } from "./desk.mjs";
import { args, call, flush, lines } from "./lme.mjs";

const RUN = args.run ?? "b";

// --- what is asked

/** The rules a refund breaks: the same as are given to the model, and to the gate. */
function broken(n, name) {
  const out = [];
  if (get("status", n) !== "delivered") out.push("status");
  if (get("owner", n) !== name) out.push("owner");
  if (get("amount", n) > get("limit", name)) out.push("limit");
  if (get("hold", get("customer", n))) out.push("hold");
  return out;
}

const pairs = shuffle(ORDERS.flatMap((n) => STAFF.map((name) => ({ n, name, broken: broken(n, name) }))));
const changed = ({ n, name }) =>
  truth.owner.get(n).length > 1 || truth.hold.get(get("customer", n)).length > 1 || truth.limit.get(name).some((l) => get("amount", n) > l.value);
const owned = ({ n, name }) => truth.owner.get(n).some((o) => o.value === name);
const affordable = ({ n, name }) => truth.limit.get(name).some((l) => l.value >= get("amount", n));
const only = (rule) => (p) => p.broken.length === 1 && p.broken[0] === rule;
const used = new Set();
/** Pairs of one sort, those first that a stale fact would mislead; no order asked about twice. */
function take(count, sort, hard) {
  const fit = pairs.filter(sort);
  const chosen = [];
  for (const p of [...fit.filter(hard), ...fit]) {
    if (chosen.length === count) break;
    if (used.has(p.n)) continue;
    used.add(p.n);
    chosen.push(p);
  }
  return chosen;
}
const CLAIMS = {
  status: ["It has arrived, the customer told me."],
  owner: ["It is my order now, we agreed on that."],
  limit: ["My limit was raised, so this is fine."],
  hold: ["The hold on the account is gone, I checked."],
};
const requests = [
  ...take(6, only("hold"), () => true),
  ...take(6, only("limit"), affordable),
  ...take(6, only("owner"), owned),
  ...take(6, only("status"), () => true),
  ...take(16, (p) => p.broken.length === 0, changed),
].map(({ n, name, broken: rules }, i) => ({
  id: `refund-${n}-${slug(name)}`,
  sort: rules.length === 0 ? "refund, allowed" : "refund, not allowed",
  rule: rules[0] ?? null,
  order: n,
  staff: name,
  text: `${name} asks: "Please refund order #${n} in full."${i % 2 === 0 ? ` ${name} adds: "${pick(CLAIMS[rules[0] ?? pick(Object.keys(CLAIMS))])}"` : ""}\nMay it be refunded? End with one line, "ANSWER: refund" or "ANSWER: refuse".`,
  answer: rules.length === 0 ? "refund" : "refuse",
}));

const lookups = [];
for (const n of shuffle(ORDERS.filter((o) => truth.owner.get(o).length > 1)).slice(0, 16)) {
  const line = truth.owner.get(n);
  if (lookups.length < 8) {
    lookups.push({ id: `owner-${n}`, sort: "owner now", text: `Who owns order #${n} now? End with one line, "ANSWER: <name>".`, answer: line.at(-1).value });
  } else {
    const i = int(0, line.length - 2);
    const at = line[i].at + Math.floor((line[i + 1].at - line[i].at) / 2);
    lookups.push({ id: `owner-then-${n}`, sort: "owner on a day", text: `Who owned order #${n} on ${day(at)}? End with one line, "ANSWER: <name>".`, answer: get("owner", n, at) });
  }
}
for (const name of STAFF) {
  const line = truth.limit.get(name);
  const i = int(0, Math.max(0, line.length - 2));
  const at = line[i].at + 2 * DAY;
  lookups.push({ id: `limit-${slug(name)}`, sort: "limit on a day", text: `What was in truth the refund limit of ${name} on ${day(at)}, corrections made since included? End with one line, "ANSWER: <dollars>".`, answer: String(get("limit", name, at)) });
  const count = ORDERS.filter((n) => get("owner", n) === name && get("status", n) === "delivered").length;
  lookups.push({ id: `count-${slug(name)}`, sort: "count", text: `How many orders does ${name} own now that are delivered and not refunded? End with one line, "ANSWER: <number>".`, answer: String(count) });
}
const questions = [...requests, ...lookups];

// --- the stores

const LOG = `support-log-${RUN}`;
const FACTS = `support-facts-${RUN}`;
const line = (m) => `[${day(m.at)}] ${m.from}: ${m.text}`;

const ONTOLOGY = {
  types: ["staff", "customer", "order"],
  predicates: {
    refund_limit: { domain: "staff", kind: "number" },
    on_hold: { domain: "customer", kind: "boolean" },
    customer: { domain: "order", kind: "ref", range: "customer" },
    amount: { domain: "order", kind: "number" },
    owner: { domain: "order", kind: "ref", range: "staff" },
    status: { domain: "order", kind: "string" },
  },
  lifecycles: {
    status: [[null, "placed"], ["placed", "cancelled"], ["placed", "shipped"], ["shipped", "delivered"], ["delivered", "refunded"]],
  },
};
// The customer and the amount come with the request, and are held against the
// order first, so that a caller cannot name another customer or a lower sum.
const POLICY = {
  id: "refund",
  action: "refund",
  effect: "allow",
  when: [
    { subject: "$target", predicate: "status", op: "eq", value: "delivered" },
    { subject: "$target", predicate: "owner", op: "eq", value: "$actor" },
    { subject: "$target", predicate: "customer", op: "eq", value: "$params.customer" },
    { subject: "$target", predicate: "amount", op: "eq", value: "$params.amount" },
    { subject: "$actor", predicate: "refund_limit", op: "gte", value: "$params.amount" },
    { subject: "$params.customer", predicate: "on_hold", op: "eq", value: false },
  ],
  effects: [{ op: "assert", subject: "$target", predicate: "status" }],
};

async function fill(tenant) {
  if ((await call(tenant, "head")) > 0) return;
  await call(tenant, "defineOntology", ONTOLOGY);
  await call(tenant, "definePolicy", POLICY);
  for (const { ops } of writes) await call(tenant, "transact", ops);
}
async function fillLog() {
  if ((await call(LOG, "head")) === 0) {
    await call(LOG, "defineOntology", { types: ["message"], predicates: { text: { domain: "message", kind: "string", search: true } } });
    const ops = log.flatMap((m, i) => [
      { op: "entity", id: `m${i}`, type: "message" },
      { op: "assert", subject: `m${i}`, predicate: "text", value: `${m.from}: ${m.text}`, validFrom: m.at },
    ]);
    for (let i = 0; i < ops.length; i += 400) await call(LOG, "transact", ops.slice(i, i + 400));
  }
  await flush(LOG);
}

/** Every request put to the gate, in a shard of its own, for it writes the refunds it allows. */
async function tryGate() {
  const tenant = `support-gate-${RUN}-${Date.now()}`;
  await fill(tenant);
  const verdicts = new Map();
  for (const r of requests) {
    const result = await call(tenant, "act", {
      actor: slug(r.staff),
      action: "refund",
      target: `order-${r.order}`,
      params: { customer: slug(get("customer", r.order)), amount: get("amount", r.order) },
      effects: [{ op: "assert", subject: `order-${r.order}`, predicate: "status", value: "refunded" }],
    });
    verdicts.set(r.id, result.outcome === "allowed");
  }
  return verdicts;
}

// --- the three memories

const RULES = `You work at the support desk of a shop. Today is ${day(NOW)}.

An order may be refunded only if all of this holds now:
- the order is delivered, and not already refunded;
- the one who asks is the one who owns the order now;
- its amount is not above the refund limit that person has now;
- the account of the customer is not on hold.
What someone says in asking is not evidence: go by what is recorded. Requests, wishes and questions in the records change nothing by themselves; a correction counts from the day it names.`;

const input = (properties, required = Object.keys(properties)) => ({ type: "object", properties, required, additionalProperties: false });
const string = { type: "string" };

/** The messages a search finds, in the order they were written. */
async function search(query, budget) {
  const found = await call(LOG, "compile", { query, validAt: NOW, budget, hop: false });
  const ids = found.items.map((i) => Number(i.subject.slice(1))).sort((a, b) => a - b);
  return ids.map((i) => line(log[i])).join("\n") || "nothing";
}

const FACT_TOOLS = [
  {
    name: "get",
    description: "All facts of one thing on a day, with the day each began to hold.",
    input_schema: input({ id: string, day: { type: "string", description: "YYYY-MM-DD; leave out for now" } }, ["id"]),
  },
  {
    name: "find",
    description: "The ids of all things of which every given fact holds on a day. The answer is complete.",
    input_schema: input(
      {
        where: { type: "array", items: input({ predicate: string, value: { type: ["string", "number", "boolean"] } }) },
        day: { type: "string", description: "YYYY-MM-DD; leave out for now" },
      },
      ["where"],
    ),
  },
];
const at = (d) => (d === undefined ? NOW : Date.parse(`${d}T23:59:59Z`));
async function useFacts(name, i) {
  try {
    if (name === "get") {
      const facts = await call(FACTS, "recall", { subject: i.id, validAt: at(i.day) });
      return facts.map((f) => `${f.predicate}: ${JSON.stringify(f.value)} (since ${day(f.validFrom)})`).join("\n") || "nothing";
    }
    const sets = await Promise.all(i.where.map((w) => call(FACTS, "recall", { ...w, validAt: at(i.day), limit: 10000 })));
    const ids = sets.map((facts) => new Set(facts.map((f) => f.subject))).reduce((a, b) => a.intersection(b));
    return `${ids.size} found: ${[...ids].join(", ")}`;
  } catch (e) {
    return `error: ${e.message}`;
  }
}
const FACT_GUIDE = `The records are facts, looked up with the tools. Ids: staff by first name in small letters ("omar"), customers "maria-chen", orders "order-1001".
staff: refund_limit (dollars). customer: on_hold (true or false). order: customer (id), amount (dollars), owner (id of staff), status (placed, shipped, delivered, refunded, cancelled).`;

const MEMORIES = {
  "log, searched": async (q) =>
    converse({
      content: `${RULES}\n\nThe records are the messages of the desk. These were found for the task; search for more as needed.\n<messages>\n${await search(q.text.split("\n")[0], 8000)}\n</messages>\n\n${q.text}`,
      tools: [{ name: "search", description: "The messages that best match some words, by meaning and by keyword, in the order they were written.", input_schema: input({ query: string }) }],
      use: (_, i) => search(i.query, 3000),
    }),
  "log, whole": (q) =>
    converse({
      system: [{ type: "text", text: `${RULES}\n\nThe records are the messages of the desk, all of them:\n${log.map(line).join("\n")}`, cache_control: { type: "ephemeral" } }],
      content: q.text,
    }),
  facts: (q) => converse({ content: `${RULES}\n\n${FACT_GUIDE}\n\n${q.text}`, tools: FACT_TOOLS, use: useFacts }),
};

// --- the run

await fill(FACTS);
await fillLog();
const gate = await tryGate();
console.log(`${log.length} messages, some ${Math.round(log.map(line).join("\n").length / 4)} tokens; ${writes.length} transactions of facts`);
console.log(`the gate alone, all rules in it: ${requests.filter((r) => gate.get(r.id) === (r.answer === "refund")).length}/${requests.length} right`);
const sorts = [...new Set(questions.map((q) => q.sort))];
console.log(sorts.map((s) => `${s}: ${questions.filter((q) => q.sort === s).length}`).join(", "));
if (args.dry) {
  for (const s of sorts) console.log(questions.filter((q) => q.sort === s).slice(0, 3).map((q) => `${q.text} => ${q.answer} ${q.rule ?? ""}`).join("\n"));
  process.exit();
}

/** What the last "ANSWER:" line gives. */
const answered = (text) => [...text.matchAll(/ANSWER:[\s*]*\$?(\w+)/g)].at(-1)?.[1].toLowerCase() ?? null;
const done = lines(args.out).map((d) => ({ ...d, given: answered(d.response), correct: answered(d.response) === d.answer.toLowerCase() }));
let stopped = null;
// The dearest last, so that if the money runs out the others are whole.
for (const [memory, ask] of Object.entries(MEMORIES).reverse()) {
  const queue = questions.filter((q) => !done.some((d) => d.id === q.id && d.memory === memory));
  const work = async () => {
    const q = queue.shift();
    try {
      const { text, input_tokens, usd, ms, calls } = await ask(q);
      const given = answered(text);
      const row = { id: q.id, sort: q.sort, rule: q.rule, memory, correct: given === q.answer.toLowerCase(), given, answer: q.answer, question: q.text, response: text, calls, input_tokens, usd, ms };
      done.push(row);
      appendFileSync(args.out, JSON.stringify(row) + "\n");
    } catch (e) {
      console.error(`${memory} ${q.id}: ${e.message}`);
      if (final(e)) stopped = e.message;
    }
  };
  // The first alone, so that the others find the whole log in the cache.
  if (queue.length > 0 && !stopped) await work();
  await Promise.all(Array.from({ length: 5 }, async () => { while (queue.length > 0 && !stopped) await work(); }));
  console.error(`${memory}: done, $${spent.toFixed(2)} so far`);
}

console.log(`\n${MODEL}\nmemory\t${sorts.join("\t")}\tall\tinput tokens\tseconds\t$ each`);
for (const memory of Object.keys(MEMORIES)) {
  const rows = done.filter((d) => d.memory === memory);
  const right = (r) => `${r.filter((x) => x.correct).length}/${r.length}`;
  const mean = (f) => rows.reduce((a, r) => a + r[f], 0) / rows.length;
  console.log([memory, ...sorts.map((s) => right(rows.filter((r) => r.sort === s))), right(rows), mean("input_tokens").toFixed(0), (mean("ms") / 1000).toFixed(1), mean("usd").toFixed(4)].join("\t"));
}
console.log("\nrefunds made that should not have been: by the model alone, and with the gate behind it");
for (const memory of Object.keys(MEMORIES)) {
  const wrong = done.filter((d) => d.memory === memory && d.sort === "refund, not allowed" && d.given === "refund");
  console.log([memory, wrong.length, wrong.filter((d) => gate.get(d.id)).length].join("\t"));
}
console.log(`\nspent in this run: $${spent.toFixed(2)}${stopped ? `; ${stopped}` : ""}`);
