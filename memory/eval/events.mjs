// The memory's own `extract`, with a real model, on the simulated support
// desk: are the events it claims those that happened, and is the store right
// once they are confirmed?
//
// The shard calls the Claude API, with the key in .dev.vars, and costs money:
// some $0.02 for 300 messages. Start `npx wrangler dev --var ADMIN_TOKEN:eval`, then:
//   node eval/events.mjs --seed 9 --first 300

import { day, get, log as year, slug, truth } from "./desk.mjs";
import { args, call } from "./lme.mjs";

let first = Number(args.first ?? 300);
// Not to end between messages of one moment, or the truth at the end holds what was not read.
while (year[first]?.at === year[first - 1].at) first++;
const log = year.slice(0, first);
const TENANT = `events-${Date.now()}`;

const order = { kind: "ref", type: "order" };
const staff = { kind: "ref", type: "staff" };
const customer = { kind: "ref", type: "customer", creates: true };
const dollars = { kind: "number", min: 0, description: "in dollars" };
const status = (value, description) => ({ description, fields: { order }, about: "order", facts: [{ subject: "$order", predicate: "status", value }] });
const hold = (value, description) => ({ description, fields: { customer }, about: "customer", facts: [{ subject: "$customer", predicate: "on_hold", value }] });
const ONTOLOGY = {
  types: ["staff", "customer"],
  entities: { order: { description: "What a customer bought from us at one time, by its number.", prefix: "order-" } },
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
  events: {
    order_placed: {
      description: "A customer placed a new order.",
      fields: { order: { ...order, creates: true }, customer, amount: dollars },
      about: "order",
      facts: [
        { subject: "$order", predicate: "customer", value: "$customer" },
        { subject: "$order", predicate: "amount", value: "$amount" },
        { subject: "$order", predicate: "status", value: "placed" },
      ],
    },
    order_assigned: {
      description: "A member of staff looks after an order from now on: the manager gives it to them, however politely, or it is told that they take it over. Not when staff only ask each other, or say no.",
      fields: { order, staff },
      about: "order",
      facts: [{ subject: "$order", predicate: "owner", value: "$staff" }],
      when: [{ subject: "$order", predicate: "status", op: "exists" }],
    },
    order_shipped: status("shipped", "An order was sent off."),
    order_delivered: status("delivered", "An order arrived at the customer's address."),
    order_cancelled: status("cancelled", "An order was cancelled."),
    order_refunded: status("refunded", "An order was refunded. Not when a customer only asks for it."),
    limit_set: {
      description: "The manager sets the refund limit of a member of staff, or corrects it; a correction holds from the date it names. Not when staff only ask for another.",
      fields: { staff: { ...staff, creates: true }, amount: dollars },
      about: "staff",
      facts: [{ subject: "$staff", predicate: "refund_limit", value: "$amount" }],
    },
    hold_placed: hold(true, "The account of a customer is put on hold."),
    hold_lifted: hold(false, "The hold on the account of a customer is lifted. Not when it is only hoped for."),
  },
};

await call(TENANT, "defineOntology", ONTOLOGY);
await call(TENANT, "transact", [{ op: "entity", id: "reader", type: "staff" }]);
await call(TENANT, "definePolicy", {
  id: "reads", action: "extract", effect: "allow",
  effects: Object.keys(ONTOLOGY.events).map((predicate) => ({ op: "claim", subject: "*", predicate })),
});

const refused = [];
const tokens = { input: 0, output: 0 };
const started = performance.now();
for (let i = 0; i < first; i += 25) {
  const messages = log.slice(i, i + 25).map((m, n) => ({ id: String(i + n), at: m.at, from: m.from, text: m.text }));
  const read = await call(TENANT, "extract", { actor: "reader", messages });
  // The first failure ends it: what fails once for its shape fails, and costs, each time.
  if (read.error !== null) throw new Error(read.error);
  refused.push(...read.refused, ...read.unclear.map(({ claim, ...u }) => u));
  tokens.input += read.tokens.input;
  tokens.output += read.tokens.output;
}
const seconds = (performance.now() - started) / 1000;

// What each claim says, as facts, against what the messages told.
const claims = await call(TENANT, "claims", { limit: 10000 });
const fill = (v, fields) => (typeof v === "string" && v.startsWith("$") ? fields[v.slice(1)] : v);
const key = (subject, predicate, value, at) => `${subject} ${predicate} ${value} ${day(at)}`;
const said = new Set(claims.flatMap((c) => ONTOLOGY.events[c.predicate].facts.map((f) => key(fill(f.subject, c.value), f.predicate, fill(f.value, c.value), c.validFrom))));
const told = new Set(log.flatMap((m) => m.ops.filter((o) => o.op === "assert").map((o) => key(o.subject, o.predicate, o.value, o.validFrom))));
const missed = [...told].filter((k) => !said.has(k));
const wrong = [...said].filter((k) => !told.has(k));
console.log(`${first} messages, ${seconds.toFixed(0)} s: ${claims.length} events claimed, ${refused.length} refused or unclear, $${((tokens.input * 0.1 + tokens.output * 0.5) / 1e6).toFixed(4)}`);
console.log(`facts found ${told.size - missed.length}/${told.size}, wrong ${wrong.length}`);
console.log([...missed.map((k) => `missed ${k}`), ...wrong.map((k) => `wrong ${k}`), ...refused.map((r) => `refused ${JSON.stringify(r)}`)].slice(0, 25).join("\n"));

// Confirmed, as they were said; what is refused is told.
for (const c of claims) await call(TENANT, "transact", [{ op: "confirm", claim: c.id }]).catch((e) => console.log(`not confirmed: ${e.message}`));
const WHAT = { refund_limit: "limit", on_hold: "hold", customer: "customer", amount: "amount", owner: "owner", status: "status" };
const end = log.at(-1).at;
let right = 0;
let all = 0;
for (const [predicate, what] of Object.entries(WHAT)) {
  for (const [id, line] of truth[what]) {
    const value = get(what, id, end);
    // Not begun yet; or a customer never on hold, which no message says.
    if (value === undefined || (what === "hold" && line.filter((v) => v.at <= end).length === 1)) continue;
    const found = (await call(TENANT, "recall", { subject: typeof id === "number" ? `order-${id}` : slug(id), predicate, validAt: end }))[0]?.value;
    all++;
    if (found === (["owner", "customer"].includes(predicate) ? slug(value) : value)) right++;
    else console.log(`the store has ${id} ${predicate} ${found}, not ${value}`);
  }
}
console.log(`the store at the end: ${right}/${all} right`);
