// Facts read from text, scored against what was so: does an ontology make a
// small model extract better than free triples, and does it help to read
// events, and to give a broken rule back to the model once?
//
// The messages are those of the simulated support desk (desk.mjs), each with
// the facts it tells, so nothing is judged by a model. The model reads the
// messages in batches; what it gives is written into a shard in their order,
// under the ontology, and the shard is asked what held at every moment.
//
// This calls the Claude API and costs money. Start the servers as in
// longmemeval.mjs, then:
//   node --env-file=.dev.vars eval/triples.mjs --max-usd 2 --out eval/data/triples.jsonl [--first 300] [--messy yes]

import { appendFileSync } from "node:fs";
import { ask, final, SMALL, spent } from "./claude.mjs";
import { day, FIRST, get, log as year, NOW, slug, STAFF, truth } from "./desk.mjs";
import { args, call, lines } from "./lme.mjs";

const RUN = args.run ?? Date.now();
const BATCH = 25;
const kept = lines(args.out);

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

const string = { type: "string" };
const since = { type: "string", format: "date" };
const orNull = (schema) => ({ anyOf: [schema, { type: "null" }] });
const list = (name, properties) => {
  const all = { message: { type: "integer" }, ...properties };
  return {
    type: "object",
    properties: { [name]: { type: "array", items: { type: "object", properties: all, required: Object.keys(all), additionalProperties: false } } },
    required: [name],
    additionalProperties: false,
  };
};

const TASK = `You read the messages of a shop's support desk, each with its number, its date and who wrote it, and record what they establish.

Record only what a message establishes as so. A decision or an instruction of the manager or the fraud team counts, however politely it is put. A request between staff, a wish, a question, a complaint or a plan establishes nothing, nor does an answer that changes nothing. Most messages establish something, some nothing: leave those out. Give the number of the message with each record. since is the date from which it holds: that of the message, unless the message names another.`;

const FREE = `${TASK}

Record triples: subject, predicate, object. Use as many as the message needs.`;

const TYPED = `${TASK}

Record facts, each a subject, a predicate and a value. Only these predicates exist:
- refund_limit, of a member of staff: dollars.
- on_hold, of a customer: true or false.
- customer, of an order: the customer who placed it.
- amount, of an order: dollars.
- owner, of an order: the member of staff who looks after it.
- status, of an order: placed, cancelled, shipped, delivered or refunded.
Name an order by its number alone, a person by their name as written. A new order gives its customer, its amount and its status.`;

const EVENTS = `${TASK}

Record events. Fill in what belongs to the event, and null for the rest:
- order_placed: order, customer, amount.
- order_assigned: order, staff, who looks after it from then on.
- order_shipped, order_delivered, order_cancelled, order_refunded: order.
- limit_set: staff, amount, the refund limit that holds from then on. A correction is a limit_set that holds from the date it names.
- hold_placed, hold_lifted: customer.
Name an order by its number alone, a person by their name as written.`;

const TYPES = ["order_placed", "order_assigned", "order_shipped", "order_delivered", "order_cancelled", "order_refunded", "limit_set", "hold_placed", "hold_lifted"];

const orderId = (v) => `order-${String(v).replace(/\D/g, "")}`;
const person = (v) => slug(String(v).trim());
const money = (v) => Number(String(v).replace(/[^\d.]/g, ""));
const VALUE = { refund_limit: money, amount: money, on_hold: (v) => /^true$/i.test(v), customer: person, owner: person, status: (v) => v.toLowerCase() };

/** The facts of the ontology that an answer stands for. */
const facts = {
  typed: ({ subject, predicate, value, since }) => [
    { subject: ONTOLOGY.predicates[predicate].domain === "order" ? orderId(subject) : person(subject), predicate, value: VALUE[predicate](value), since },
  ],
  events: ({ type, order, customer, staff, amount, since }) => {
    const id = orderId(order);
    const fact = (subject, predicate, value) => ({ subject, predicate, value, since });
    if (type === "order_placed") return [fact(id, "customer", person(customer)), fact(id, "amount", amount), fact(id, "status", "placed")];
    if (type === "order_assigned") return [fact(id, "owner", person(staff))];
    if (type === "limit_set") return [fact(person(staff), "refund_limit", amount)];
    if (type.startsWith("hold_")) return [fact(person(customer), "on_hold", type === "hold_placed")];
    return [fact(id, "status", type.slice("order_".length))];
  },
};

const VARIANTS = {
  free: { system: FREE, schema: list("triples", { subject: string, predicate: string, object: string, since }) },
  typed: { system: TYPED, schema: list("facts", { subject: string, predicate: { type: "string", enum: Object.keys(ONTOLOGY.predicates) }, value: string, since }) },
  events: {
    system: EVENTS,
    schema: list("events", { type: { type: "string", enum: TYPES }, order: orNull(string), customer: orNull(string), staff: orNull(string), amount: orNull({ type: "number" }), since }),
  },
};

const first = Number(args.first ?? year.length);
const STYLE = args.messy ? "messy" : "plain";
const keep = (row) => {
  kept.push(row);
  appendFileSync(args.out, JSON.stringify(row) + "\n");
};
const sum = (rows, f) => rows.reduce((a, r) => a + f(r), 0);

async function pool(items, work, width = 8) {
  const queue = [...items];
  const failed = [];
  await Promise.all(Array.from({ length: width }, async () => {
    while (queue.length > 0 && failed.length === 0) {
      const item = queue.shift();
      try {
        await work(item);
      } catch (e) {
        if (final(e)) failed.push(e);
        else console.error(e.message);
      }
    }
  }));
  if (failed.length > 0) throw failed[0];
}
const endOf = (start) => Math.min(start + BATCH, first);
/** Whether a batch that was kept is one of this run: the last of another --first may be shorter, and of one without an end nobody knows. */
const fits = (r) => r.start < first && r.end === endOf(r.start);
const starts = Array.from({ length: Math.ceil(first / BATCH) }, (_, i) => i * BATCH);

/** The messages said again as people type them, by the same model; the facts must stay. Checked by code. */
const MESSY = `Rewrite each message of a shop's support desk the way a busy person types it in a chat: casual, varied, short forms, sometimes a typo in ordinary words, sometimes the point buried after an aside. Do not begin them alike. Keep the meaning exactly: what is stated stays stated, what is only asked, wished or refused stays so. Add no doubt that is not there. Keep every name, every number, every date and every dollar amount as they are, and say plainly who gives and who receives an order. Give one text for each message number.`;
const entries = (text) => (text.match(/\d[\d-]*/g) ?? []).map((n) => n.replace(/-$/, "")).sort().join();
const NAMES = new RegExp(`\\b(${[...STAFF, ...FIRST].join("|")})\\b`, "g");
const names = (text) => [...new Set(text.match(NAMES) ?? [])].sort().join();
async function messy() {
  await pool(starts.filter((s) => !kept.some((r) => r.variant === "messy" && r.start === s && fits(r))), async (start) => {
    const batch = year.slice(start, Math.min(start + BATCH, first));
    const { text, usd } = await ask({
      model: SMALL,
      output_config: { effort: "low", format: { type: "json_schema", schema: list("texts", { text: string }) } },
      system: MESSY,
      messages: [{ role: "user", content: batch.map((m, i) => `[${start + i}] ${m.from}: ${m.text}`).join("\n") }],
    });
    const texts = {};
    for (const { message, text: said } of JSON.parse(text).texts) {
      const m = year[message];
      if (m && entries(said) === entries(m.text) && names(said) === names(m.text)) texts[message] = said;
    }
    keep({ variant: "messy", start, end: endOf(start), texts, usd });
  });
  return Object.assign({}, ...kept.filter((r) => r.variant === "messy" && fits(r)).map((r) => r.texts));
}
const rewritten = args.messy ? await messy() : {};
const log = year.slice(0, first).map((m, i) => ({ ...m, text: rewritten[i] ?? m.text }));
if (args.messy) console.log(`${Object.keys(rewritten).length} of ${first} messages rewritten; in the others a name or number was lost, so they stay as they were`);
const shown = (i) => `[${i}] ${day(log[i].at)} ${log[i].from}: ${log[i].text}`;

async function extract(variant) {
  const { system, schema } = VARIANTS[variant];
  await pool(starts.filter((s) => !kept.some((r) => r.variant === variant && r.style === STYLE && r.start === s && fits(r))), async (start) => {
    const numbers = Array.from({ length: Math.min(BATCH, first - start) }, (_, i) => start + i);
    const { text, input_tokens, output_tokens, usd } = await ask({
      model: SMALL,
      output_config: { effort: "low", format: { type: "json_schema", schema } },
      system,
      messages: [{ role: "user", content: numbers.map(shown).join("\n") }],
    });
    const items = Object.values(JSON.parse(text))[0].filter((x) => numbers.includes(x.message));
    keep({ variant, style: STYLE, start, end: endOf(start), items, input_tokens, output_tokens, usd });
  });
  const rows = kept.filter((r) => r.variant === variant && r.style === STYLE && fits(r));
  return { items: rows.flatMap((r) => r.items), usd: sum(rows, (r) => r.usd), tokens: sum(rows, (r) => r.input_tokens + r.output_tokens) };
}

// --- the score of a message

const told = (i) => log[i].ops.filter((o) => o.op === "assert").map((o) => ({ ...o, since: day(o.validFrom) }));
const key = (f) => `${f.subject} ${f.predicate} ${f.value}`;
const WHAT = { refund_limit: "limit", on_hold: "hold", customer: "customer", amount: "amount", owner: "owner", status: "status" };
/** What the desk calls a thing: orders by number, people by name. */
const things = new Map(Object.values(truth).flatMap((m) => [...m.keys()]).map((k) => [typeof k === "number" ? `order-${k}` : slug(k), k]));
const now = (subject, predicate, at) => {
  const value = get(WHAT[predicate], things.get(subject), at);
  return predicate === "owner" || predicate === "customer" ? value && slug(value) : value;
};

function score(items) {
  const byMessage = Map.groupBy(items, (f) => f.message);
  const s = { told: 0, found: 0, dated: 0, given: 0, known: 0, wrong: 0, examples: [] };
  for (let i = 0; i < first; i++) {
    const right = told(i);
    const given = [...new Map((byMessage.get(i) ?? []).map((f) => [key(f), f])).values()];
    s.told += right.length;
    s.given += given.length;
    for (const r of right) {
      const f = given.find((g) => key(g) === key(r));
      if (f) s.found++;
      if (f?.since === r.since) s.dated++;
      else s.examples.push(`missed ${f ? `(date ${f.since}) ` : ""}${key(r)} ${r.since} | ${shown(i)}`);
    }
    for (const g of given.filter((g) => !right.some((r) => key(r) === key(g)))) {
      // Not what the message tells; but it may be so, only known before.
      if (now(g.subject, g.predicate, log[i].at) === g.value) s.known++;
      else {
        s.wrong++;
        s.examples.push(`wrong ${key(g)} | ${shown(i)}`);
      }
    }
  }
  return s;
}

/** Free triples have no vocabulary: one counts as right if it names the thing, and its words the value, however it is put. */
const STATUS = { placed: /plac|new|customer|order(ed|s)\b/, shipped: /ship|warehouse|dispatch/, delivered: /deliver|arriv/, refunded: /refund/, cancelled: /cancel/ };
function scoreFree(triples) {
  const byMessage = Map.groupBy(triples, (t) => t.message);
  let found = 0;
  let all = 0;
  for (let i = 0; i < first; i++) {
    const said = (byMessage.get(i) ?? []).map((t) => `${t.subject} ${t.predicate} ${t.object}`.toLowerCase().replaceAll("_", " "));
    for (const r of told(i)) {
      all++;
      const subject = r.subject.replace("order-", "").replace("-", " ");
      const value = r.predicate === "status" ? STATUS[r.value]
        : r.predicate !== "on_hold" ? new RegExp(`\\b${String(r.value).replace("-", " ")}\\b`)
        : r.value ? /on hold|\bhold\b(?!.*(lift|clear|remov|releas))/ : /lift|clear|no longer|remov|releas|done|complete|active|false/;
      if (said.some((t) => t.includes(subject) && value.test(t))) found++;
    }
  }
  return { found, told: all, predicates: new Set(triples.map((t) => t.predicate.toLowerCase())).size };
}

// --- the shard

/** An order begins with who placed it, staff with their limit; customers may be named by anyone. */
const entity = ({ subject, predicate, value }) =>
  predicate === "customer" ? [{ op: "entity", id: subject, type: "order" }, { op: "entity", id: value, type: "customer" }]
  : predicate === "refund_limit" ? [{ op: "entity", id: subject, type: "staff" }]
  : predicate === "on_hold" ? [{ op: "entity", id: subject, type: "customer" }]
  : [];

async function store(tenant, i, found) {
  const { at } = log[i];
  const ops = found.flatMap((f) => [
    ...entity(f),
    { op: "assert", subject: f.subject, predicate: f.predicate, value: f.value, validFrom: f.since === day(at) ? at : Date.parse(f.since) },
  ]);
  await call(tenant, "transact", ops);
}

/** Writes what was extracted, message by message; with `again`, the model is told once of a rule it broke. */
async function fill(tenant, items, variant, again) {
  await call(tenant, "defineOntology", ONTOLOGY);
  const result = { refused: 0, refusedWrong: 0, mended: 0, usd: 0, items: [...items], errors: {} };
  for (const [i, found] of [...Map.groupBy(items, (f) => f.message)].sort(([a], [b]) => a - b)) {
    try {
      await store(tenant, i, found);
    } catch (e) {
      if (!/422/.test(e.message)) throw e;
      result.refused++;
      const right = new Set(told(i).map(key));
      if (found.some((f) => !right.has(key(f)))) result.refusedWrong++;
      result.errors[i] = e.message;
      if (!again) continue;
      const known = (await Promise.all([...new Set(found.map((f) => f.subject))].map((subject) => call(tenant, "recall", { subject, validAt: log[i].at })))).flat();
      const { system, schema } = VARIANTS[variant];
      const { text, usd } = await ask({
        model: SMALL,
        output_config: { effort: "low", format: { type: "json_schema", schema } },
        system,
        messages: [{
          role: "user",
          content: `${shown(i)}\n\nFor this message you recorded:\n${found.map((f) => `${f.subject} ${f.predicate} ${f.value}, since ${f.since}`).join("\n")}\n\nThat was refused: ${e.message}\nWhat is known of it already:\n${known.map((f) => `${f.subject} ${f.predicate} ${f.value}, since ${day(f.validFrom)}`).join("\n") || "nothing"}\n\nRecord this message again, or nothing if it establishes nothing new.`,
        }],
      });
      result.usd += usd;
      const better = Object.values(JSON.parse(text))[0].flatMap(facts[variant]).map((f) => ({ ...f, message: i }));
      result.items = [...result.items.filter((f) => f.message !== i), ...better];
      if (better.length === 0) continue;
      await store(tenant, i, better).then(() => result.mended++, () => {});
    }
  }
  return result;
}

/** Every value the desk's things had, in the messages read: does the shard say the same at the middle of its time? */
async function held(tenant) {
  const end = first === year.length ? NOW : log.at(-1).at;
  const checks = [];
  for (const [predicate, what] of Object.entries(WHAT)) {
    for (const [id, line] of truth[what]) {
      const begun = line.filter((v) => v.at < end);
      begun.forEach((v, n) => {
        // That no hold is on an account at the start is in no message.
        if (what === "hold" && n === 0) return;
        checks.push({ subject: typeof id === "number" ? `order-${id}` : slug(id), predicate, at: Math.floor((v.at + (begun[n + 1]?.at ?? end)) / 2) });
      });
    }
  }
  let right = 0;
  const wrong = [];
  await pool(checks, async ({ subject, predicate, at }) => {
    const value = (await call(tenant, "recall", { subject, predicate, validAt: at }))[0]?.value;
    if (value === now(subject, predicate, at)) right++;
    else wrong.push(`${subject} ${predicate} ${day(at)}: ${value}, not ${now(subject, predicate, at)}`);
  }, 16);
  return { right, all: checks.length, wrong };
}

const percent = (a, b) => `${((100 * a) / b).toFixed(1)}%`;
console.log(`${SMALL}, ${first} messages, ${STYLE}\n`);
const free = await extract("free");
const loose = scoreFree(free.items);
console.log(`free: ${free.items.length} triples with ${loose.predicates} predicates; the thing and its value named for ${loose.found}/${loose.told} (${percent(loose.found, loose.told)}); $${free.usd.toFixed(3)}, ${free.tokens} tokens`);

const rows = [];
for (const variant of ["typed", "events"]) {
  const { items, usd, tokens } = await extract(variant);
  const read = items.flatMap((x) => facts[variant](x).map((f) => ({ ...f, message: x.message })));
  const tenant = `tri-${STYLE}-${variant}-${RUN}`;
  rows.push({ name: variant, ...(await fill(tenant, read, variant, false)), tenant, usd, tokens });
  const retried = `tri-${STYLE}-${variant}2-${RUN}`;
  const again = await fill(retried, read, variant, true);
  rows.push({ name: `${variant}, one retry`, ...again, tenant: retried, usd: usd + again.usd, tokens });
}
console.log("\nvariant\tfound\twith date\twrong\tknown before\trefused (with an error in it)\tmended\tthe store right\t$");
for (const r of rows) {
  const s = score(r.items);
  const h = await held(r.tenant);
  console.log([r.name, `${s.found}/${s.told} ${percent(s.found, s.told)}`, percent(s.dated, s.told), s.wrong, s.known, `${r.refused} (${r.refusedWrong})`, r.mended, `${h.right}/${h.all} ${percent(h.right, h.all)}`, r.usd.toFixed(3)].join("\t"));
  if (args.show) {
    console.log(s.examples.slice(0, Number(args.show)).join("\n"));
    console.log(Object.values(r.errors).slice(0, 5).join("\n"));
    console.log(h.wrong.slice(0, 5).join("\n"));
  }
}
console.log(`\nspent in this run: $${spent.toFixed(3)}`);
