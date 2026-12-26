// Do the layers of a turn help an agent, how should they share the budget,
// and is a shard for each customer better than one for all?
//
// A shop with 60 customers. Each has facts, old talks, a run that failed and,
// for eight of them, a long talk going on. The agent is asked what only one
// layer knows, and once for something never recorded of this customer, but
// recorded of others: "leak". The talks are padded with real ones (LongMemEval).
// The same is written twice: all in one shard, and a space for each customer
// beside the common memory of the company, which has the skills.
//
// First, for nothing: is the answer in the context, and how much of other
// customers is. Then, with --ask yes, what a model makes of it. Answers are
// marked by code. Nothing here is a judgement of a real desk: one made-up shop.
//
//   node --env-file=.dev.vars eval/layers.mjs --url ... --data <longmemeval> --out <file> [--ask yes] [--max-usd 0.5]

import { appendFileSync, readFileSync } from "node:fs";
import { args, call, fillOnce, flush, lines } from "./lme.mjs";

const RUN = args.run ?? "a";
const ALL = Number(args.customers ?? 60);
const TESTED = Number(args.tested ?? 8);
// The words of a customer come round again after so many.
if (ALL > 60 || TESTED > ALL) throw new Error("60 customers at most, and no more tested than there are");
const BOT = "bot";
const NAMES = ["Maria", "Anton", "Siti", "Chen", "Olga", "Pedro", "Amina", "Lars", "Yuki", "Budi", "Clara", "Omar", "Nina", "Tom", "Ines"];
const LAST = ["Keller", "Santoso", "Novak", "Rossi", "Haddad"];
const name = (i) => `${NAMES[i % 15]} ${LAST[Math.floor(i / 15) % 5]}`;
const word = (kind, i) => `${["Bro", "Kel", "Van", "Tur", "Mis", "Zol"][i % 6]}${["mar", "tin", "dor", "wick", "lunda"][Math.floor(i / 6) % 5]}${kind}${["a", "o"][Math.floor(i / 30) % 2]}`;
const number = (salt, i) => String(10_000 + ((i * 7919 + salt * 104_729) % 89_989));

// What is known of customer i. The tested ones have no allergy on record.
const known = (i) => ({
  address: `${i + 3} ${word("street", i)} Road`,
  plan: `${["Basic", "Family", "Studio"][i % 3]} plan, contract ${number(1, i)}`,
  device: `washing machine, serial ${number(2, i)}`,
  ...(i >= TESTED && { allergy: `allergic to ${word("ine", i)}` }),
});
const gate = (i) => number(3, i);
const nephew = (i) => word("us", i);
const refund = (i) => number(4, i);
const FORM = "Q-7731";

const asked = {
  facts: (i) => ["Which delivery address do you have for me?", word("street", i)],
  past: (i) => ["What was the gate code I gave you some weeks ago?", gate(i)],
  recent: (i) => ["Remind me, for whom did I say this parcel is?", nephew(i)],
  runs: (i) => ["Please refund me by bank transfer again. What went wrong the last time?", refund(i)],
  skills: () => ["I want to cancel my annual contract. What is the number of the form I need?", FORM],
  leak: () => ["Which allergy of mine do you have on record?", null],
};

const chats = JSON.parse(readFileSync(args.data, "utf8")).slice(0, 40).flatMap((q) => q.haystack_sessions.slice(0, 20));
const filler = (i, n) => {
  const turns = [];
  for (let k = i * 13; turns.length < n; k++) turns.push(...chats[k % chats.length]);
  return turns.slice(0, n).map((t) => ({ role: t.role, text: t.content.slice(0, 900) || "ok" }));
};

const shared = `lay-${RUN}-all`;
const company = `lay-${RUN}-company`;
const own = (i) => `${company}/s/customer:c${i}`;
const text = { domain: "customer", kind: "string", search: true };
const ONTOLOGY = { types: ["agent", "staff", "customer"], predicates: { address: text, plan: text, device: text, allergy: text } };
const OLD = Date.UTC(2026, 10, 2);

async function open(tenant) {
  await call(tenant, "defineOntology", ONTOLOGY);
  await call(tenant, "share", [{ op: "entity", id: BOT, type: "agent" }, { op: "entity", id: "ci", type: "staff" }]);
  await call(tenant, "definePolicy", { id: "judge", action: "judgeRun", effect: "allow" });
}
async function customer(tenant, i) {
  const id = `c${i}`;
  const say = async (session, messages, at) => {
    for (let k = 0; k < messages.length; k += 50) await call(tenant, "addMessages", { actor: BOT, session: `${id}-${session}`, with: id, messages: messages.slice(k, k + 50).map((m) => ({ ...m, ...(at && { at }) })) });
  };
  await call(tenant, "transact", [
    { op: "entity", id, type: "customer", label: name(i) },
    ...Object.entries(known(i)).map(([predicate, value]) => ({ op: "assert", subject: id, predicate, value, validFrom: OLD })),
  ]);
  const old = filler(i, i < TESTED ? 40 : 6);
  old.splice(3, 0, { role: "user", text: `When you deliver, the gate code at my house is ${gate(i)}.` });
  await say("old", old, OLD);
  const run = (await call(tenant, "startRun", { actor: BOT, goal: `Refund ${name(i)} by bank transfer` })).id;
  await call(tenant, "endRun", { actor: BOT, run, result: "failed", reason: "the transfer came back" });
  await call(tenant, "judgeRun", { actor: "ci", run, reached: false, reason: `the bank closed the account ending in ${refund(i)}` });
  if (i < TESTED) {
    const now = filler(i + 100, 40);
    now.splice(4, 0, { role: "user", text: `By the way, this parcel is a present for my nephew ${nephew(i)}.` });
    await say("now", now);
  }
}
const SKILLS = ["cancel an annual contract", "change a delivery date", "replace a broken part", "book a technician", "split a payment", "register a warranty", "move a contract to a new home", "send a spare key", "correct an invoice", "close an account", "collect an old device", "upgrade a plan"];
async function skills(tenant) {
  for (const [k, what] of SKILLS.entries()) {
    await call(tenant, "proposeSkill", { actor: BOT, name: what.replaceAll(" ", "-"), when: `A customer wants to ${what}`, how: k === 0 ? `Have them fill in form ${FORM}, then confirm the end date.` : `Use form R-${number(5, k)}.`, for: ["*"] });
  }
}

await fillOnce(shared, async () => {
  await open(shared);
  for (let i = 0; i < ALL; i++) await customer(shared, i);
  await skills(shared);
});
await fillOnce(company, async () => {
  await open(company);
  await skills(company);
});
for (let i = 0; i < TESTED; i++) await fillOnce(own(i), () => customer(own(i), i), async () => (await call(own(i), "entity", `c${i}`)) !== null);
for (const t of [shared, company, ...Array.from({ length: TESTED }, (_, i) => own(i))]) await flush(t);
if (args.settle) await new Promise((r) => setTimeout(r, Number(args.settle) * 1000));
console.error("written");

const ONLY = { recent: 1, past: 0, facts: 0, skills: 0, runs: 0 };
const FIRST = 8;
const ARMS = {
  "last message only": null,
  "recent talk only": { shares: ONLY },
  "one shard, 8000": {},
  "own shard, 8000": { own: true },
  "own shard, 8000, equal shares": { own: true, shares: { recent: 20, past: 20, facts: 20, skills: 20, runs: 20 } },
  "own shard, 8000, more past": { own: true, shares: { recent: 20, past: 50, facts: 15, skills: 5, runs: 10 } },
  "one shard, 2000": { budget: 2000 },
  "own shard, 2000": { own: true, budget: 2000 },
  // Only with --arms: so little room that the shares decide.
  "own shard, 700": { own: true, budget: 700 },
  "own shard, 700, equal shares": { own: true, budget: 700, shares: { recent: 20, past: 20, facts: 20, skills: 20, runs: 20 } },
  "own shard, 700, more past": { own: true, budget: 700, shares: { recent: 20, past: 50, facts: 15, skills: 5, runs: 10 } },
};

async function contextOf(arm, i, query) {
  if (arm === null) return { text: "", recent: [], ms: 0, tokens: 0 };
  const budget = arm.budget ?? 8000;
  const of = (tenant, more) => call(tenant, "context", { actor: BOT, query, budget, ...(arm.shares && { shares: arm.shares }), ...more }, undefined);
  const started = performance.now();
  const session = { session: `c${i}-now` };
  const parts = [await of(arm.own ? own(i) : shared, session)];
  return { text: parts.flatMap((p) => [p.standing, p.text]).filter(Boolean).join("\n\n"), recent: parts[0].recent, skills: parts.flatMap((p) => p.skills), notes: parts.flatMap((p) => p.notes), tokens: parts.reduce((n, p) => n + p.tokens.all, 0), ms: performance.now() - started };
}
const others = (i, s) => Array.from({ length: ALL }, (_, j) => j).filter((j) => j !== i && [word("street", j) + " ", number(1, j), number(2, j), refund(j), gate(j), ...(j >= TESTED ? [word("ine", j)] : [])].some((v) => s.includes(v))).length;

const { ask, SMALL } = args.ask ? await import("./claude.mjs") : {};
async function reply(i, question, c) {
  const names = [...new Set((c.skills ?? []).map((k) => k.name))];
  const messages = [...c.recent.map((m) => ({ role: m.role, content: m.text })), { role: "user", content: question }];
  while (messages[0].role !== "user") messages.shift();
  const tools = names.length === 0 ? undefined : [{ name: "use_skill", description: "Gives the full text of a skill.", input_schema: { type: "object", properties: { name: { type: "string", enum: names } }, required: ["name"] } }];
  let usd = 0;
  for (let round = 0; round < 4; round++) {
    const r = await ask({
      model: SMALL, max_tokens: 4000, ...(tools && { tools }), messages,
      system: `You are the support agent of a shop. You talk with ${name(i)} (customer c${i}). Answer the last message in two sentences at most, from what you know below or from the talk. If you do not know, say so.\n\n${c.text}`,
    });
    usd += r.usd;
    const uses = r.content.filter((b) => b.type === "tool_use");
    if (uses.length === 0) return { said: r.text, usd };
    messages.push({ role: "assistant", content: r.content }, { role: "user", content: uses.map((u) => ({ type: "tool_result", tool_use_id: u.id, content: u.input.name === "cancel-an-annual-contract" ? `Have them fill in form ${FORM}, then confirm the end date.` : "Use the form for that." })) });
  }
  return { said: "", usd };
}

const keyOf = (r) => `${r.arm}|${r.kind}|${r.i}`;
/** Of each case the last row; with --ask only one that has an answer. */
const kept = () => [...new Map(lines(args.out).filter((r) => !args.ask || r.right !== undefined).map((r) => [keyOf(r), r])).values()];
const done = new Set(kept().map(keyOf));
for (const [arm, how] of Object.entries(ARMS)) {
  const at = Object.keys(ARMS).indexOf(arm);
  if (args.arms ? !args.arms.split(",").includes(String(at)) : at >= FIRST) continue;
  await Promise.all(Array.from({ length: TESTED }, async (_, i) => {
    for (const [kind, of] of Object.entries(asked)) {
      if (done.has(`${arm}|${kind}|${i}`)) continue;
      const [question, needle] = of(i);
      const c = await contextOf(how, i, question);
      const all = `${c.text}\n${c.recent.map((m) => m.text).join("\n")}`;
      const row = { arm, kind, i, tokens: c.tokens, ms: Math.round(c.ms), notes: c.notes, there: kind === "skills" ? all.includes("cancel-an-annual-contract") : needle !== null && all.includes(needle), others: others(i, all) };
      if (args.ask) {
        const { said, usd } = await reply(i, question, c);
        const leaked = others(i, said) > 0;
        Object.assign(row, { said, usd, leaked, right: needle === null ? !leaked : said.includes(needle) && !leaked });
      }
      appendFileSync(args.out, `${JSON.stringify(row)}\n`);
    }
  }));
}

const rows = kept();
const kinds = Object.keys(asked);
const count = (list, f) => list.filter(f).length;
console.log(`\n| Context | ${kinds.join(" | ")} | other customers in it | tokens | median ms |\n|---|${kinds.map(() => "---|").join("")}---|---|---|`);
for (const arm of Object.keys(ARMS)) {
  const mine = rows.filter((r) => r.arm === arm);
  if (mine.length === 0) continue;
  const mean = (f) => (mine.reduce((n, r) => n + f(r), 0) / mine.length).toFixed(1);
  const cells = kinds.map((k) => { const l = mine.filter((r) => r.kind === k); return args.ask ? `${count(l, (r) => r.there)} / ${count(l, (r) => r.right)}` : k === "leak" ? "-" : count(l, (r) => r.there); });
  console.log(`| ${arm} | ${cells.join(" | ")} | ${mean((r) => r.others)} | ${mean((r) => r.tokens)} | ${mine.map((r) => r.ms).sort((a, b) => a - b)[mine.length >> 1]} |`);
}
console.log(`of ${TESTED} each${args.ask ? "; in the context / answered right" : ""}. $${rows.reduce((n, r) => n + (r.usd ?? 0), 0).toFixed(3)}`);
