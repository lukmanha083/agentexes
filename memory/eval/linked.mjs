// Facts that lead back to the chat: a small model notes what each session says
// under a small ontology, every note with the user's own words and the turn
// they stand in. Does reading those turns answer better than searching the
// turns alone?
//
// What the model writes is checked by code: words that are not in the turn are
// thrown away with their note, a cost that no turn names is left out, and "two
// weeks ago" is counted from the date of the session.
//
// This calls the Claude API and costs money. Start the servers as in
// longmemeval.mjs, with the shards of `--run full` (made here if missing):
//   node --env-file=.dev.vars eval/linked.mjs --data eval/data/longmemeval_s_cleaned.json \
//     --from 0 --first 15 --max-usd 3 --facts eval/data/linked-facts.jsonl --out eval/data/linked-answers.jsonl

import { appendFileSync } from "node:fs";
import { answer, ask, converse, final, judge, MODEL, render, SMALL, spent } from "./claude.mjs";
import { args, call, choose, fillOnce, flush, ingest, isFilled, lines, time } from "./lme.mjs";

const RUN = args.run ?? "linked";
const DAY = 86_400_000;
const BUDGET = 8000;
const NOTES = 2000; // of the budget, the most for notes
const TIMES = Number(args.times ?? 1);
const CONTEXTS = { turns: byTurns, linked: byLinks, ledger: byLedger };
const ONLY = args.contexts?.split(",") ?? Object.keys(CONTEXTS);

const KINDS = [
  "purchase", "possession", "event", "trip", "appointment", "activity", "project", "work", "study", "health",
  "food", "home", "animal or plant", "media", "person", "place", "money", "preference", "other",
];
const STATES = ["planned", "ongoing", "done", "dropped"];

const ONTOLOGY = {
  types: ["item", "note"],
  predicates: {
    name: { domain: "item", kind: "string" },
    kind: { domain: "item", kind: "string" },
    state: { domain: "item", kind: "string" },
    date: { domain: "item", kind: "string" },
    cost: { domain: "item", kind: "number" },
    maybe_same: { domain: "item", kind: "ref", range: "item" },
    about: { domain: "note", kind: "ref", range: "item" },
    says: { domain: "note", kind: "string", search: true },
    quote: { domain: "note", kind: "string", search: true },
    turn: { domain: "note", kind: "string" },
    status: { domain: "note", kind: "string" },
  },
};

const orNull = (schema) => ({ anyOf: [schema, { type: "null" }] });
const object = (properties) => ({ type: "object", properties, required: Object.keys(properties), additionalProperties: false });
const string = { type: "string" };
const SCHEMA = object({
  items: {
    type: "array",
    items: object({
      id: string,
      name: string,
      kind: { type: "string", enum: KINDS },
      state: orNull({ type: "string", enum: STATES }),
      maybe_same: orNull(string),
      date: orNull(string),
      ago: orNull(object({ count: { type: "integer" }, unit: { type: "string", enum: ["day", "week", "month", "year"] } })),
      cost: orNull({ type: "number" }),
      notes: { type: "array", items: object({ turn: { type: "integer" }, quote: string, says: string }) },
    }),
  },
});

const INSTRUCTIONS = `You keep the long-term memory of an assistant. From one chat session, note what the user says of themselves and their life, so that a later question can be answered.

Make an item for each separate thing, event, purchase, activity, person, place, plan or preference the user mentions as their own. What the user mentions in passing counts as much as the topic of the chat. Leave out what the user only asks about in general, and what the assistant says unless the user takes it up.

For each item:
- id: short words joined by hyphens. If it is certainly one of the known items, use that id exactly. Otherwise make a new one.
- maybe_same: the id of a known item, or of another item of this answer, that this may be the same as, if you are not certain. Otherwise null. Never join two items on a guess.
- name: what it is, in a few words.
- kind: the kind that fits best.
- state: planned, ongoing, done or dropped, or null where that has no meaning.
- date: when it happened or is to happen, only where the user gives a date: YYYY-MM-DD, or as much of it as is given, the year taken from the session. Otherwise null.
- ago: where the user says how long before the session it happened, such as "yesterday" (1 day), "two weeks ago" (2 week) or "last month" (1 month). Do not work out the date yourself. Otherwise null.
- cost: the dollars the user says they paid for it, or null. Do not add up.
- notes: one for each thing the user says of the item. turn is the number of the user's message. quote is the words of the user, copied exactly and unbroken from that message, enough to hold the whole of what is said. says is the same as one sentence that stands on its own, with every number, price, name and place.

If the user says nothing of themselves, give no items.`;

/** The session, each message with its number, and of the assistant enough to say what the user answers. */
const numbered = (turns) =>
  turns.map((t, i) => `[${i}] ${t.role}: ${t.role === "user" || t.content.length <= 400 ? t.content : `${t.content.slice(0, 400)} [cut]`}`).join("\n\n");

/** Text with nothing left of how it was typed. */
const plain = (text) => text.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, " ").trim();

/** The date so long before a session, as exact as the words were. */
function before(date, { count, unit }) {
  const at = new Date(time(date));
  const days = { day: 1, week: 7 }[unit];
  if (days) return new Date(at - count * days * DAY).toISOString().slice(0, 10);
  if (unit === "year") return String(at.getUTCFullYear() - count);
  return new Date(Date.UTC(at.getUTCFullYear(), at.getUTCMonth() - count)).toISOString().slice(0, 7);
}

/** Keeps of the model's items what the session bears out. */
function check(items, date, turns) {
  const said = turns.map((t) => (t.role === "user" ? plain(t.content) : ""));
  const numbers = new Set(turns.flatMap((t) => t.content.replaceAll(",", "").match(/\d+(\.\d+)?/g) ?? []).map(Number));
  const refused = { notes: 0, costs: 0 };
  const kept = [];
  for (const { ago, notes, ...item } of items) {
    const borne = notes.flatMap((n) => {
      const words = plain(n.quote);
      const turn = said[n.turn]?.includes(words) ? n.turn : said.findIndex((s) => s.includes(words));
      return words === "" || turn < 0 ? [] : [{ ...n, turn }];
    });
    refused.notes += notes.length - borne.length;
    if (item.cost !== null && !numbers.has(item.cost)) {
      refused.costs++;
      item.cost = null;
    }
    if (item.date === null && ago !== null) item.date = before(date, ago);
    if (borne.length > 0) kept.push({ ...item, notes: borne });
  }
  return { items: kept, refused };
}

async function extract(tenant, date, turns) {
  const said = turns.filter((t) => t.role === "user").map((t) => t.content).join("\n");
  const found = await call(tenant, "compile", { query: said.slice(0, 4000) || "nothing", validAt: time(date) + DAY, k: 50, budget: 1500, hop: false });
  const items = await ledger(tenant, time(date) + DAY);
  const known = [...new Set(found.items.map((f) => items.byNote.get(f.subject)))];
  const { text, input_tokens, output_tokens, usd } = await ask({
    model: SMALL,
    output_config: { effort: "low", format: { type: "json_schema", schema: SCHEMA } },
    system: INSTRUCTIONS,
    messages: [
      {
        role: "user",
        content:
          `<known_items>\n${known.map((i) => `${i.id} (${i.kind}): ${i.name}. ${i.notes[0].says}`).join("\n") || "none"}\n</known_items>\n\n` +
          `<session date="${date}">\n${numbered(turns)}\n</session>`,
      },
    ],
  });
  return { ...check(JSON.parse(text).items, date, turns), input_tokens, output_tokens, usd };
}

async function write(tenant, s, date, items, ids) {
  if (items.length === 0) return;
  const validFrom = time(date);
  const ops = [];
  for (const { id } of items) {
    if (!ids.has(id)) ops.push({ op: "entity", id, type: "item" });
    ids.add(id);
  }
  const say = (subject, predicate, value) => ops.push({ op: "assert", subject, predicate, value, validFrom });
  let n = 0;
  for (const item of items) {
    for (const p of ["name", "kind", "state", "date", "cost"]) if (item[p] !== null) say(item.id, p, item[p]);
    if (item.maybe_same !== item.id && ids.has(item.maybe_same)) say(item.id, "maybe_same", item.maybe_same);
    for (const { turn, quote, says } of item.notes) {
      const id = `note:s${s}n${n++}`;
      ops.push({ op: "entity", id, type: "note" });
      for (const [p, v] of Object.entries({ about: item.id, says, quote, turn: `s${s}t${turn}`, status: "unconfirmed" })) say(id, p, v);
    }
  }
  await call(tenant, "transact", ops);
  await flush(tenant);
}

/** All items with their notes, as the shard holds them. */
async function ledger(tenant, validAt) {
  const rows = new Map();
  for (const [predicate, { domain }] of Object.entries(ONTOLOGY.predicates)) {
    for (const f of await call(tenant, "recall", { predicate, validAt, limit: 10000 })) {
      if (!rows.has(f.subject)) rows.set(f.subject, { id: f.subject, ...(domain === "item" && { notes: [] }) });
      rows.get(f.subject)[predicate] = f.value;
    }
  }
  const byNote = new Map();
  for (const note of rows.values()) {
    if (note.about === undefined) continue;
    rows.get(note.about).notes.push(note);
    byNote.set(note.id, rows.get(note.about));
  }
  return { items: [...rows.values()].filter((r) => r.notes), byNote, notes: rows };
}

const extracted = lines(args.facts);
const done = lines(args.out);

/** Fills the shard of a question from its sessions, the oldest first. */
async function remember(tenant, q) {
  await call(tenant, "defineOntology", ONTOLOGY);
  const order = q.haystack_sessions.map((_, s) => s).sort((a, b) => time(q.haystack_dates[a]) - time(q.haystack_dates[b]));
  const ids = new Set();
  for (const s of order) {
    const date = q.haystack_dates[s];
    let row = extracted.find((e) => e.id === q.question_id && e.session === s);
    if (row === undefined) {
      const found = await extract(tenant, date, q.haystack_sessions[s]).catch((e) => {
        if (!e.message.startsWith("the model stopped")) throw e;
        return { items: [], refused: { notes: 0, costs: 0 }, input_tokens: 0, output_tokens: 0, usd: 0, failed: e.message };
      });
      row = { id: q.question_id, session: s, ...found };
      extracted.push(row);
      appendFileSync(args.facts, JSON.stringify(row) + "\n");
    }
    await write(tenant, s, date, row.items, ids);
  }
}

const text = (q, id) => {
  const [, s, t] = /^s(\d+)t(\d+)$/.exec(id);
  return q.haystack_sessions[s][t].content;
};
const asked = (q, budget) => ({ query: q.question, validAt: time(q.question_date) + DAY, budget, hop: false });
const searchTurns = async (q) => (await call(`lme-full-${q.question_id}`, "compile", { ...asked(q, BUDGET), k: 50 })).items.map((i) => i.subject);

async function byTurns(q) {
  return answer(q, render(q, new Set(await searchTurns(q))));
}

/** The notes found, the turns they came from and the turns found, by turns until the budget is full. */
async function byLinks(q) {
  const tenant = `lme-${RUN}-${q.question_id}`;
  const { byNote, notes } = await ledger(tenant, time(q.question_date) + DAY);
  const hits = [...new Set((await call(tenant, "compile", asked(q, NOTES))).items.map((i) => i.subject))];
  const about = [...new Set(hits.map((id) => byNote.get(id)))];
  const list = about.map((item) => {
    const head = [item.kind, item.state, item.date, item.cost && `$${item.cost}`, item.maybe_same && `may be the same as ${item.maybe_same}`].filter(Boolean).join(", ");
    return `${item.id}: ${item.name} (${head})\n${item.notes.filter((n) => hits.includes(n.id)).map((n) => `  - ${n.says}`).join("\n")}`;
  }).join("\n");
  const sources = [...new Set(hits.map((id) => notes.get(id).turn))];
  const found = await searchTurns(q);
  const wanted = new Set();
  let room = BUDGET - Math.ceil(list.length / 4);
  for (let i = 0; i < Math.max(sources.length, found.length); i++) {
    for (const id of [sources[i], found[i]]) {
      if (id === undefined || wanted.has(id)) continue;
      const size = Math.ceil(text(q, id).length / 4);
      if (size > room) continue;
      room -= size;
      wanted.add(id);
    }
  }
  return answer(
    q,
    `<notes>\n${list}\n</notes>\n\n<chats>\n${render(q, wanted)}\n</chats>`,
    "notes an assistant made of past chats with a user, which may be wrong or name one thing twice, and the parts of the chats they came from, which are what the user really said",
  );
}

const TOOLS = [
  {
    name: "list_items",
    description: "Every remembered item of the given kinds, with its state, date, cost in dollars, and notes; each note has the user's words and the message they stand in. Use it to count or add up, and give every kind that may hold what is asked.",
    input_schema: object({ kinds: { type: "array", items: { type: "string", enum: KINDS } } }),
    strict: true,
  },
  {
    name: "search",
    description: "The notes and the chat messages that best match some words, by meaning and by keyword.",
    input_schema: object({ query: string }),
    strict: true,
  },
  {
    name: "read_messages",
    description: "The user's messages with the given ids (such as s3t4), whole and with their dates. The notes may be wrong or name one thing twice; the messages are what the user said.",
    input_schema: object({ ids: { type: "array", items: string } }),
    strict: true,
  },
];

/** The model looks things up itself: lists, searches, and the messages behind the notes. */
async function byLedger(q) {
  const tenant = `lme-${RUN}-${q.question_id}`;
  const { items, byNote, notes } = await ledger(tenant, time(q.question_date) + DAY);
  const brief = ({ says, quote, turn }) => ({ says, quote, message: turn });
  const use = async (name, input) => {
    if (name === "list_items") {
      return items.filter((i) => input.kinds.includes(i.kind)).map((i) => JSON.stringify({ ...i, notes: i.notes.map(brief) })).join("\n") || "no items of these kinds";
    }
    if (name === "read_messages") {
      const known = input.ids.filter((id) => {
        const [, s, t] = /^s(\d+)t(\d+)$/.exec(id) ?? [];
        return q.haystack_sessions[s]?.[t];
      });
      return render(q, new Set(known)) || "no such messages";
    }
    const found = async (shard, budget) => [...new Set((await call(shard, "compile", { ...asked(q, budget), query: input.query })).items.map((i) => i.subject))];
    const hits = (await found(tenant, 1000)).map((id) => JSON.stringify({ item: byNote.get(id).id, ...brief(notes.get(id)) }));
    return `<notes>\n${hits.join("\n")}\n</notes>\n<messages>\n${render(q, new Set(await found(`lme-full-${q.question_id}`, 2000)))}\n</messages>`;
  };
  const kinds = Map.groupBy(items, (i) => i.kind);
  const content =
    `You answer a user's question from what an assistant remembers of its past chats with them. Look it up with the tools, and read the messages behind the notes your answer rests on before you give it.\n\n` +
    `<kinds>\n${[...kinds].map(([kind, of]) => `${kind}: ${of.length}`).join("\n")}\n</kinds>\n\nToday is ${q.question_date}.\nQuestion: ${q.question}\n\n` +
    `Answer in a few sentences at most. If the memory does not hold what is needed, say so.`;
  return converse({ content, tools: TOOLS, use });
}

async function run(q) {
  const tenant = `lme-${RUN}-${q.question_id}`;
  if (args.only !== "answer") await fillOnce(tenant, () => remember(tenant, q));
  else if (ONLY.some((c) => c !== "turns") && !(await isFilled(tenant))) throw new Error(`${tenant} was not filled to the end: run without --only answer first`);
  if (args.only === "extract") return;
  const full = `lme-full-${q.question_id}`;
  await fillOnce(full, () => ingest(full, q));
  await flush(full);
  for (const context of ONLY) {
    for (let n = done.filter((d) => d.id === q.question_id && d.context === context).length; n < TIMES; n++) {
      const given = await CONTEXTS[context](q);
      const verdict = await judge(q, given.text);
      const row = {
        id: q.question_id, context, correct: verdict.correct, reason: verdict.reason,
        question: q.question, reference: q.answer, response: given.text, calls: given.calls,
        input_tokens: given.input_tokens, ms: given.ms, usd: given.usd, judge_usd: verdict.usd,
      };
      done.push(row);
      appendFileSync(args.out, JSON.stringify(row) + "\n");
    }
  }
}

const from = Number(args.from ?? 0);
const chosen = choose(args.data, 180).chosen
  .filter((q) => q.question_type === "multi-session")
  .slice(from, from + Number(args.first ?? 15));
let stopped = null;
const queue = [...chosen];
await Promise.all(
  Array.from({ length: 10 }, async () => {
    for (let q; !stopped && (q = queue.shift()); ) {
      try {
        await run(q);
        console.error(`${q.question_id}: done, $${spent.toFixed(2)} so far`);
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
console.log(`${SMALL} extracting: ${cost.length} sessions, ${sum(cost, (e) => e.items.length)} items, ${sum(cost, (e) => sum(e.items, (i) => i.notes.length))} notes; refused ${sum(cost, (e) => e.refused.notes)} notes and ${sum(cost, (e) => e.refused.costs)} costs; ${cost.filter((e) => e.failed).length} sessions failed`);
console.log(`${sum(cost, (e) => e.input_tokens)} tokens in, ${sum(cost, (e) => e.output_tokens)} out, $${sum(cost, (e) => e.usd).toFixed(2)}`);
console.log(`\n${MODEL} answering and judging\ncontext\tcorrect\tinput tokens\tseconds\t$ an answer`);
for (const context of Object.keys(CONTEXTS)) {
  const rows = done.filter((d) => d.context === context && ids.has(d.id));
  if (rows.length === 0) continue;
  console.log([context, `${sum(rows, (r) => Number(r.correct))}/${rows.length}`, (sum(rows, (r) => r.input_tokens) / rows.length).toFixed(0), (sum(rows, (r) => r.ms) / rows.length / 1000).toFixed(1), (sum(rows, (r) => r.usd) / rows.length).toFixed(4)].join("\t"));
}
console.log(`\nspent in this run: $${spent.toFixed(2)}${stopped ? `; ${stopped}` : ""}`);
