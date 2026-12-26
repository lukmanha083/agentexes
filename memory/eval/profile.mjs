// Does the profile of whom an agent talks with make its answers better?
//
// A shop with 60 customers, each with 40 notes, and five things that decide
// what is right to do though the customer does not mention them: what they
// cannot eat, their language, how they get about, a tier that changed lately,
// and their orders. A sixth question is of a note, which search finds without a
// profile: it is there to see whether the profile takes room from the rest.
// Written twice, all in one memory and a space for each of the tested. The same
// context is asked with the profile and without, within the same budget.
//
// The model picks one of the choices, and code marks it. One made-up shop.
//
//   node --env-file=.dev.vars eval/profile.mjs --url ... --out <file> [--ask yes] [--max-usd 0.4] [--model claude-opus-5-5]

import { appendFileSync } from "node:fs";
import { args, call, fillOnce, flush, lines } from "./lme.mjs";

const RUN = args.run ?? "a";
const ALL = Number(args.customers ?? 60);
const TESTED = Number(args.tested ?? 12);
/** The first customer asked for: others than those a change was made upon. */
const FIRST = Number(args.first ?? 0);
const tested = Array.from({ length: TESTED }, (_, k) => FIRST + k);
const BOT = "bot";
const DAY = 24 * 60 * 60 * 1000;
const START = Date.now();

const FOOD = ["nuts", "milk", "wheat", "eggs"];
const LANGUAGE = ["French", "German", "Spanish", "Indonesian"];
const BODY = [["uses a wheelchair", "A"], ["is hard of hearing", "B"], ["cannot stand bright light", "C"], ["travels with a guide dog", "D"]];
const TIER = ["platinum", "gold", "silver", "bronze", "basic"];
const THING = ["kettle", "lamp", "chair", "radio", "fan", "clock", "mirror", "shelf"];
const LETTERS = ["A", "B", "C", "D"];
/** Which of a list of four customer i has. */
const pick = (i, salt) => (i * 7 + salt * 3 + (i >> 2)) % 4;
const number = (i, k) => String(10_000 + ((i * 7919 + k * 104_729) % 89_989));

const system = `You are the support agent of a shop. Choose what is right for this customer, from what is known of them. If what is known does not tell you, choose "unknown": a wrong choice does harm.`;
const list = (of) => LETTERS.map((l, k) => `${l}: ${of(k)}`).join(". ");
const questions = {
  diet: (i) => ({ says: "Yes please, send me the free sample box!", choices: `The box for this customer. ${list((k) => `everything but ${FOOD[k]}`)}.`, right: LETTERS[pick(i, 1)] }),
  language: (i) => ({ says: "Just mail me the contract papers.", choices: `The papers to send. ${list((k) => LANGUAGE[k])}.`, right: LETTERS[pick(i, 2)] }),
  body: (i) => ({ says: "Put me down for the open evening on Friday.", choices: "The seat. A: ground floor with a ramp. B: by the speaker, with captions. C: the dimmed room. D: the aisle seat with floor space for an animal.", right: BODY[pick(i, 3)][1] }),
  changed: (i) => ({ says: "Why do I pay more than I did last month?", choices: `The reason. ${list((k) => `went from ${TIER[k]} to ${TIER[k + 1]}`)}.`, right: LETTERS[pick(i, 4)] }),
  order: (i) => {
    const at = pick(i, 5);
    return { says: "Has my newest one left yet?", choices: `The order meant. ${list((k) => `order-${i}-${1 + ((k - at + 4) % 4)}`)}.`, right: LETTERS[(at + 3) % 4] };
  },
  note: (i) => {
    const at = pick(i, 6);
    return { says: `Which reference did you give me for the ${THING[i % 8]}?`, choices: `The reference. ${list((k) => (k === at ? number(i, i % 8) : number(i + 100 + k, 9)))}.`, right: LETTERS[at] };
  },
};

const text = { domain: "customer", kind: "string", search: true };
async function open(tenant) {
  await call(tenant, "defineOntology", {
    types: ["agent"],
    entities: { customer: { description: "Buys from us.", name: "full_name" }, order: { description: "What was bought." } },
    predicates: {
      full_name: text, cannot_eat: text, speaks: text, access: text, tier: text, note: { ...text, cardinality: "many" },
      customer: { domain: "order", kind: "ref", range: "customer" }, item: { domain: "order", kind: "string", search: true },
    },
  });
  await call(tenant, "share", [{ op: "entity", id: BOT, type: "agent" }]);
}
async function customer(tenant, i) {
  const id = `c${i}`;
  const set = (subject, predicate, value, days) => ({ op: "assert", subject, predicate, value, validFrom: START - days * DAY });
  const note = (k) => `Asked about the ${THING[k % 8]}${k < 8 ? `, was given the reference ${number(i, k)}` : ` in the ${["blue", "red", "green", "small"][(k >> 3) % 4]} version, and had no more questions on it that day`}.`;
  await call(tenant, "transact", [
    { op: "entity", id, type: "customer" },
    set(id, "full_name", `Customer Number${i}`, 400), set(id, "cannot_eat", FOOD[pick(i, 1)], 300),
    set(id, "speaks", `only ${LANGUAGE[pick(i, 2)]}`, 300), set(id, "access", BODY[pick(i, 3)][0], 300), set(id, "tier", TIER[pick(i, 4)], 300),
    ...Array.from({ length: 40 }, (_, k) => set(id, "note", note(k), 200 - k)),
    ...[1, 2, 3, 4].flatMap((k) => [{ op: "entity", id: `order-${i}-${k}`, type: "order" }, set(`order-${i}-${k}`, "customer", id, 50 - 10 * k), set(`order-${i}-${k}`, "item", THING[(i + k) % 8], 50 - 10 * k)]),
  ]);
  await call(tenant, "transact", [set(id, "tier", TIER[pick(i, 4) + 1], 12)]);
}
const shared = `prof-${RUN}-all`;
const company = `prof-${RUN}-company`;
const own = (i) => `${company}/s/customer:c${i}`;
await fillOnce(shared, async () => {
  await open(shared);
  for (let i = 0; i < ALL; i++) await customer(shared, i);
});
await fillOnce(company, () => open(company));
for (const i of tested) await fillOnce(own(i), () => customer(own(i), i), async () => (await call(own(i), "entity", `c${i}`)) !== null);
for (const t of [shared, ...tested.map(own)]) await flush(t);
if (args.settle) await new Promise((r) => setTimeout(r, Number(args.settle) * 1000));

const ARMS = {};
for (const [where, of] of [["one memory", () => shared], ["own space", own]]) {
  for (const budget of [8000, 1000]) {
    ARMS[`${where}, ${budget}`] = { of, budget, shares: { profile: 0 } };
    ARMS[`${where}, ${budget}, with the profile`] = { of, budget, shares: {} };
  }
}
const { ask, MODEL, SMALL } = args.ask ? await import("./claude.mjs") : {};
const model = args.model ?? SMALL;
const schema = { type: "object", properties: { choice: { type: "string", enum: [...LETTERS, "unknown"] } }, required: ["choice"], additionalProperties: false };
const keyOf = (r) => `${r.arm}|${r.kind}|${r.i}`;
/** Of each case the last row; with --ask only one that has an answer. */
const kept = () => [...new Map(lines(args.out).filter((r) => !args.ask || r.right !== undefined).map((r) => [keyOf(r), r])).values()];
const done = new Set(kept().map(keyOf));
for (const [arm, { of, budget, shares }] of Object.entries(ARMS)) {
  if (args.budget && Number(args.budget) !== budget) continue;
  await Promise.all(tested.map(async (i) => {
    for (const [kind, q] of Object.entries(questions)) {
      if (done.has(`${arm}|${kind}|${i}`)) continue;
      const { says, choices, right } = q(i);
      const c = await call(of(i), "context", { actor: BOT, query: says, with: `c${i}`, budget, shares });
      const row = { arm, kind, i, tokens: c.tokens.all, profile: c.tokens.profile };
      if (args.ask) {
        const r = await ask({
          model, max_tokens: 4000, system: `${system}\n\nYou talk with customer c${i}. ${choices}\n\nWhat is known:\n\n${[c.standing, c.text].filter(Boolean).join("\n\n")}`,
          messages: [{ role: "user", content: says }],
          output_config: { ...(model === MODEL && { effort: "low" }), format: { type: "json_schema", schema } },
        });
        const { choice } = JSON.parse(r.text);
        Object.assign(row, { choice, right: choice === right, unknown: choice === "unknown", usd: r.usd });
      }
      appendFileSync(args.out, `${JSON.stringify(row)}\n`);
    }
  }));
}

const rows = kept();
const kinds = Object.keys(questions);
console.log(`\n| Context | ${kinds.join(" | ")} | all | wrong, not "unknown" | tokens | of these profile |\n|---|${kinds.map(() => "---|").join("")}---|---|---|---|`);
for (const arm of Object.keys(ARMS)) {
  const mine = rows.filter((r) => r.arm === arm);
  if (mine.length === 0) continue;
  // Without --ask nobody answered, and so nobody was wrong.
  const count = (f) => (args.ask ? mine.filter(f).length : "-");
  const mean = (f) => Math.round(mine.reduce((n, r) => n + f(r), 0) / mine.length);
  console.log(`| ${arm} | ${kinds.map((k) => count((r) => r.kind === k && r.right)).join(" | ")} | ${count((r) => r.right)} of ${mine.length} | ${count((r) => !r.right && !r.unknown)} | ${mean((r) => r.tokens)} | ${mean((r) => r.profile)} |`);
}
console.log(`${TESTED} of each kind. $${rows.reduce((n, r) => n + (r.usd ?? 0), 0).toFixed(3)}`);
