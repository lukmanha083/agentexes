// Facts taken from chats: does a model that turns each session into entities
// and facts, before any question is known, make the questions over several
// sessions easier to answer than the turns themselves?
//
// This calls the Claude API and costs money. Every extraction and answer is
// kept (--facts, --out), so a run can be continued, and shards filled again
// without paying. Start the servers as in longmemeval.mjs, with the shards of
// `longmemeval.mjs --run full` for the turns, then:
//   node --env-file=.dev.vars eval/extract.mjs --data eval/data/longmemeval_s_cleaned.json \
//     --type multi-session --n 90 --max-usd 12 --facts eval/data/facts.jsonl --out eval/data/query-answers.jsonl

import { appendFileSync } from "node:fs";
import { answer, ask, converse, final, judge, MODEL, render, spent } from "./claude.mjs";
import { args, call, choose, flush, lines, time } from "./lme.mjs";

const RUN = args.run ?? "facts";
const DAY = 86_400_000;

// Each context: the budget of turns or of facts, whether to hop, and how often
// it is asked; or a query, where the model lists and searches the facts itself.
const CONTEXTS = {
  "turns 8000": { turns: 8000, times: 2 },
  "facts 2000, hop": { facts: 2000, hop: true, times: 2 },
  "facts 8000": { facts: 8000, hop: true, times: 2 },
  query: { query: true, times: 2 },
};

const ONTOLOGY = {
  types: ["item"],
  predicates: {
    name: { domain: "item", kind: "string", search: true },
    kind: { domain: "item", kind: "string" },
    statement: { domain: "item", kind: "string", cardinality: "many", search: true },
    state: { domain: "item", kind: "string" },
    date: { domain: "item", kind: "string" },
    cost: { domain: "item", kind: "number" },
    related: { domain: "item", kind: "ref", range: "item", cardinality: "many" },
  },
};

const nullable = (type) => ({ anyOf: [{ type }, { type: "null" }] });
const strings = { type: "array", items: { type: "string" } };
const properties = {
  id: { type: "string" },
  name: { type: "string" },
  kind: { type: "string" },
  statements: strings,
  state: { anyOf: [{ type: "string", enum: ["planned", "ongoing", "done", "dropped"] }, { type: "null" }] },
  date: nullable("string"),
  cost: nullable("number"),
  related: strings,
};
const SCHEMA = {
  type: "object",
  properties: {
    items: { type: "array", items: { type: "object", properties, required: Object.keys(properties), additionalProperties: false } },
  },
  required: ["items"],
  additionalProperties: false,
};

const INSTRUCTIONS = `You keep the long-term memory of an assistant. From one chat session, record what the user says of themselves and their life, so that any later question about it can be answered without the chat.

Record an item for each separate thing, event, purchase, activity, person, place, plan or preference the user mentions as their own. Things the user mentions in passing count as much as the topic of the chat. Do not record what the user only asks about in general, nor what the assistant says, unless the user takes it up.

For each item:
- id: short words joined by hyphens. If the item is one of the known items, use its id exactly; otherwise make a new one. Two things that are not the same get two ids.
- name: what it is, in a few words.
- kind: the general class of thing, in the singular, such as "purchase", "trip", "doctor visit".
- statements: what the user said of it, each a sentence that stands on its own, with every number, price, name, place and date given. Turn "yesterday" or "last month" into a date, from the date of the session. Do not repeat what the known items already state.
- state: planned, ongoing, done or dropped, or null where that has no meaning.
- date: when it happened or is to happen, as YYYY-MM-DD or as much of it as is known, or null.
- cost: what the user paid for it in dollars, or null.
- related: ids of other items, known or in this answer, that it belongs to or came from.

If the user says nothing of themselves, give no items.`;

/** The words of the user, and of the assistant enough to say what the user answers. */
const session = (turns) =>
  turns.map((t) => `${t.role}: ${t.role === "user" || t.content.length <= 400 ? t.content : `${t.content.slice(0, 400)} [cut]`}`).join("\n\n");

async function extract(tenant, date, turns) {
  const said = turns.filter((t) => t.role === "user").map((t) => t.content).join("\n");
  const known = await call(tenant, "compile", { query: said.slice(0, 4000) || "nothing", validAt: time(date) + DAY, k: 50, budget: 1200, hop: false });
  const { text, input_tokens, output_tokens, usd } = await ask({
    output_config: { effort: "low", format: { type: "json_schema", schema: SCHEMA } },
    system: INSTRUCTIONS,
    messages: [
      {
        role: "user",
        content: `<known_items>\n${known.text || "none"}\n</known_items>\n\n<session date="${date}">\n${session(turns)}\n</session>`,
      },
    ],
  });
  return { items: JSON.parse(text).items, input_tokens, output_tokens, usd };
}

/** Writes the items of one session, true from its date on. Returns how many references named nothing. */
async function write(tenant, date, items, ids) {
  const validFrom = time(date);
  const facts = [];
  let dangling = 0;
  for (const item of items) ids.add(item.id);
  for (const item of items) {
    const say = (predicate, value) => facts.push({ op: "assert", subject: item.id, predicate, value, validFrom });
    say("name", item.name);
    say("kind", item.kind);
    for (const s of item.statements) say("statement", s);
    for (const p of ["state", "date", "cost"]) if (item[p] !== null) say(p, item[p]);
    for (const r of item.related) {
      if (r === item.id) continue;
      if (ids.has(r)) say("related", r);
      else dangling++;
    }
  }
  if (items.length > 0) await call(tenant, "transact", [...items.map(({ id }) => ({ op: "entity", id, type: "item" })), ...facts]);
  await flush(tenant);
  return dangling;
}

const extracted = lines(args.facts);
const done = lines(args.out);

/** Fills the shard of a question from its sessions, the oldest first. */
async function remember(tenant, q) {
  const order = q.haystack_sessions.map((_, s) => s).sort((a, b) => time(q.haystack_dates[a]) - time(q.haystack_dates[b]));
  if ((await call(tenant, "head")) === 0) await call(tenant, "defineOntology", ONTOLOGY);
  const ids = new Set();
  let dangling = 0;
  for (const [n, s] of order.entries()) {
    const date = q.haystack_dates[s];
    let row = extracted.find((e) => e.id === q.question_id && e.session === s);
    if (row === undefined) {
      row = { id: q.question_id, session: s, ...(await extract(tenant, date, q.haystack_sessions[s])) };
      extracted.push(row);
      appendFileSync(args.facts, JSON.stringify(row) + "\n");
    }
    dangling += await write(tenant, date, row.items, ids);
    if ((n + 1) % 10 === 0) console.error(`${q.question_id}: ${n + 1}/${order.length} sessions, ${ids.size} items, $${spent.toFixed(2)} so far`);
  }
  return { items: ids.size, dangling };
}

async function context(q, c) {
  const input = { query: q.question, validAt: time(q.question_date) + DAY };
  const parts = [];
  if (c.facts) {
    const found = await call(`lme-${RUN}-${q.question_id}`, "compile", { ...input, budget: c.facts, hop: c.hop });
    parts.push(`<facts>\n${found.text}\n</facts>`);
  }
  if (c.turns) {
    const found = await call(`lme-full-${q.question_id}`, "compile", { ...input, k: 50, budget: c.turns, hop: false });
    parts.push(render(q, new Set(found.items.map((i) => i.subject))));
  }
  return parts.join("\n\n");
}

const WHAT = "what an assistant remembers of its past chats with a user: facts it noted under the thing they are about, or parts of the chats, or both";

const TOOLS = [
  {
    name: "list_items",
    description: "Every remembered item of the given kinds, complete: its name, state, date, cost in dollars, and all that was noted of it. Use it to count or add up. Kinds were named freely, so give every kind that may hold what is asked.",
    input_schema: { type: "object", properties: { kinds: strings }, required: ["kinds"], additionalProperties: false },
    strict: true,
  },
  {
    name: "search",
    description: "The remembered facts that best match some words, by meaning and by keyword, whatever their kind. Use it to find items whose kind does not show them.",
    input_schema: { type: "object", properties: { query: { type: "string" } }, required: ["query"], additionalProperties: false },
    strict: true,
  },
];

/** An answer by query: the model starts from the kinds of item there are. */
async function byQuery(q) {
  const tenant = `lme-${RUN}-${q.question_id}`;
  const validAt = time(q.question_date) + DAY;
  const items = new Map();
  for (const predicate of Object.keys(ONTOLOGY.predicates)) {
    for (const f of await call(tenant, "recall", { predicate, validAt, limit: 10000 })) {
      if (!items.has(f.subject)) items.set(f.subject, { id: f.subject, statement: [], related: [] });
      const item = items.get(f.subject);
      if (Array.isArray(item[predicate])) item[predicate].push(f.value);
      else item[predicate] = f.value;
    }
  }
  const all = [...items.values()];
  const kinds = Map.groupBy(all, (i) => i.kind);
  const use = async (name, input) => {
    if (name === "search") return (await call(tenant, "compile", { query: input.query, validAt, budget: 1500, hop: false })).text || "nothing";
    const found = all.filter((i) => input.kinds.includes(i.kind));
    return found.map((i) => JSON.stringify(i)).join("\n") || "no items of these kinds";
  };
  const start = `<kinds>\n${[...kinds].map(([kind, of]) => `${kind}: ${of.length}`).join("\n")}\n</kinds>`;
  const content =
    `You answer a user's question from what an assistant remembers of its past chats with them. Look it up with the tools.\n\n` +
    `${start}\n\nToday is ${q.question_date}.\nQuestion: ${q.question}\n\n` +
    `Answer in a few sentences at most. If the memory does not hold what is needed, say so.`;
  return converse({ content, tools: TOOLS, use });
}

async function run(q) {
  // --filled yes: the shards hold the facts already.
  const made = args.filled ? {} : await remember(`lme-${RUN}-${q.question_id}`, q);
  if (args.only === "extract") return made;
  for (const [name, c] of Object.entries(CONTEXTS)) {
    for (let n = done.filter((d) => d.id === q.question_id && d.context === name).length; n < c.times; n++) {
      const given = c.query ? await byQuery(q) : await answer(q, await context(q, c), WHAT);
      const verdict = await judge(q, given.text);
      const row = {
        id: q.question_id, context: name, correct: verdict.correct, reason: verdict.reason,
        question: q.question, reference: q.answer, response: given.text, calls: given.calls,
        input_tokens: given.input_tokens, ms: given.ms, usd: given.usd, judge_usd: verdict.usd,
      };
      done.push(row);
      appendFileSync(args.out, JSON.stringify(row) + "\n");
    }
  }
  return made;
}

const chosen = choose(args.data, Number(args.n ?? 90)).chosen
  .filter((q) => args.type === undefined || q.question_type === args.type)
  .slice(0, Number(args.first ?? Infinity));
let stopped = null;
const queue = [...chosen];
await Promise.all(
  Array.from({ length: 5 }, async () => {
    for (let q; (q = queue.shift()) && !stopped; ) {
      try {
        console.error(`${q.question_id}: done`, JSON.stringify(await run(q)));
      } catch (e) {
        console.error(`${q.question_id}: ${e.message}`);
        if (final(e)) stopped = e.message;
      }
    }
  }),
);

const sum = (rows, f) => rows.reduce((a, r) => a + f(r), 0);
const ids = new Set(chosen.map((q) => q.question_id));
const cost = extracted.filter((e) => ids.has(e.id));
console.log(`${MODEL} extracting, answering and judging`);
console.log(`extraction: ${cost.length} sessions, ${sum(cost, (e) => e.items.length)} items, ${sum(cost, (e) => e.input_tokens)} tokens in, ${sum(cost, (e) => e.output_tokens)} out, $${sum(cost, (e) => e.usd).toFixed(2)}`);
console.log("\ncontext\tcorrect\tinput tokens\t$ an answer");
for (const name of Object.keys(CONTEXTS)) {
  const rows = done.filter((d) => d.context === name && ids.has(d.id));
  if (rows.length === 0) continue;
  console.log([name, `${sum(rows, (r) => Number(r.correct))}/${rows.length}`, (sum(rows, (r) => r.input_tokens) / rows.length).toFixed(0), (sum(rows, (r) => r.usd) / rows.length).toFixed(4)].join("\t"));
}
console.log(`\nspent in this run: $${spent.toFixed(2)}${stopped ? `; ${stopped}` : ""}`);
