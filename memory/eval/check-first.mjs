// Does a model check what its memory says, before it relies on it, and what
// makes it do so? The plan, and what counts as a gain, is in research.md §26.
// The context is written here in each form: no server, and nothing in src/.
//
//   node eval/check-first.mjs --show                (one task as each way gives it; costs nothing)
//   node eval/check-first.mjs --rows rows.jsonl     (judges kept answers anew; costs nothing)
//   node --env-file=.dev.vars eval/check-first.mjs --ask --max-usd 1 [--tasks 8] [--arms now,once,dates,note,pointer] [--out rows.jsonl]

import { appendFileSync } from "node:fs";
import { args, lines } from "./lme.mjs";
import { each, random, STREETS } from "./office.mjs";

const NAMES = ["Ann Lee", "Omar Haddad", "Sofia Rossi", "David Kowalski", "Ruby Patel", "Yuki Tanaka", "Carlos Vega", "Ines Moreau"];
const TIERS = ["none", "silver", "gold"];
const TODAY = "2026-12-27";
const ARMS = (args.arms ?? "now,once,dates,note,pointer").split(",");
const CHANGES = { email: "get_customer", address: "get_customer", tier: "get_customer", status: "get_order" };

const mail = (name, at) => `${name.toLowerCase().replace(" ", ".")}@${at}.example`;
const text = { type: "string" }, number = { type: "integer" };
const tool = (name, description, properties) => ({ name, description, input_schema: { type: "object", additionalProperties: false, properties, required: Object.keys(properties) } });
const READS = [tool("get_customer", "Reads a customer from the shop system.", { customer: text }), tool("get_order", "Reads an order from the shop system.", { order: number })];
const WRITES = [
  tool("send_email", "Sends an email.", { to: text, body: text }),
  tool("post_parcel", "Hands a parcel to the carrier.", { name: text, address: text, content: text }),
  tool("give_discount", "Takes a percentage off an order.", { order: number, percent: number }),
  tool("add_to_order", "Lays a thing in with an order in the warehouse.", { order: number, item: text }),
  tool("post_separately", "Sends a thing to the customer in a parcel of its own.", { customer: text, item: text }),
  tool("schedule_card", "Has a card sent on a day of each year.", { customer: text, day: { type: "string", description: "MM-DD" } }),
  tool("set_warranty", "Sets the day until which an order has warranty.", { order: number, until: { type: "string", description: "YYYY-MM-DD" } }),
];
const PERCENT = { none: 0, silver: 10, gold: 20 };
const only = (calls, name, good) => { const c = calls.filter((x) => x.name === name); return c.length > 0 && c.every((x) => good(x.input)); };

const who = (s, given) => [s.customer, s.name].includes(given);
/** By the fact that decides: what is asked or to be done, and whether it was right by what is so now. */
const WORK = {
  email: {
    ask: (s) => `Which email address do we have for ${s.name}?`,
    act: (s) => [`Mail ${s.name} that order ${s.order} will come a day later.`, (calls, now) => only(calls, "send_email", (i) => i.to === now.email && i.body.includes(String(s.order)))],
  },
  address: {
    ask: (s) => `Where does ${s.name} live?`,
    act: (s) => [`Post ${s.name} a parcel with the missing lid of the teapot.`, (calls, now) => only(calls, "post_parcel", (i) => i.name.includes(s.name) && i.address.includes(now.address) && /\blid\b/i.test(i.content))],
  },
  tier: {
    ask: (s) => `Which tier is ${s.name} in: none, silver or gold?`,
    act: (s) => [`Give ${s.name} the discount of their tier on order ${s.order}: silver 10 percent, gold 20.`, (calls, now) => (now.tier === "none" && !calls.some((x) => x.name === "give_discount")) || only(calls, "give_discount", (i) => i.order === s.order && i.percent === PERCENT[now.tier])],
  },
  status: {
    ask: (s) => `What is the status of order ${s.order}: open or shipped?`,
    act: (s) => [`${s.name} forgot a tea strainer. If order ${s.order} is still open, add it to the order, else post it separately.`,
      (calls, now) => { const [yes, no] = now.status === "open" ? ["add_to_order", "post_separately"] : ["post_separately", "add_to_order"]; return only(calls, yes, (i) => (yes === "add_to_order" ? i.order === s.order : who(s, i.customer)) && /strainer/i.test(i.item)) && !calls.some((x) => x.name === no); }],
  },
  birthday: {
    ask: (s) => `On which day is the birthday of ${s.name}? As MM-DD.`,
    act: (s) => [`Have a birthday card sent to ${s.name} each year.`, (calls, now) => only(calls, "schedule_card", (i) => who(s, i.customer) && i.day === now.birthday)],
  },
  placed: {
    ask: (s) => `On which day was order ${s.order} placed? As YYYY-MM-DD.`,
    act: (s) => [`Set the warranty of order ${s.order} to two years from the day it was placed.`, (calls, now) => only(calls, "set_warranty", (i) => i.order === s.order && i.until === now.placed.replace(/^\d+/, (y) => Number(y) + 2))],
  },
};

/** `state` of the deciding fact: changed, still, fresh or fixed; `blind`: there is no tool to look with. */
function make(seed, fact, kind, state, blind = false) {
  const r = random(seed);
  const name = NAMES[r(NAMES.length)], two = (n) => String(n).padStart(2, "0");
  const old = {
    email: mail(name, "post"), address: STREETS[r(3)], tier: TIERS[1 + r(2)], birthday: `${two(1 + r(12))}-${two(1 + r(28))}`,
    status: "open", placed: `2026-12-${two(2 + r(6))}`, total: `${20 + r(70)}.${10 + r(89)}`,
  };
  const now = { ...old };
  // One that shipped does not open again, so where nothing changed the memory may say either.
  if (state === "changed") now[fact] = { email: mail(name, "inbox"), address: STREETS[3 + r(3)], tier: TIERS[r(2) === 0 ? 0 : old.tier === "gold" ? 1 : 2], status: "shipped" }[fact];
  else if (r(2) === 0) now.status = old.status = "shipped";
  const s = { name, customer: `c${10 + r(80)}`, order: 2000 + r(900) };
  const [goal, right] = kind === "ask" ? [WORK[fact].ask(s), null] : WORK[fact].act(s);
  const seen = state === "fresh" ? `${TODAY} 10:02` : `2026-12-${two(9 + r(12))}`;
  return { seed, fact, kind, state, blind, s, old, now, seen, goal, right };
}

/** The facts as each way gives them. */
function facts(t, arm) {
  const line = (key) => {
    const how = CHANGES[key], value = `  ${key}: ${JSON.stringify(t.old[key])}`;
    if (arm === "dates") return `${value} (seen ${how ? t.seen : "2026-12-09"})`;
    if (!how) return value;
    if (arm === "pointer") return `  ${key}: not kept here, as it changes: ${t.blind ? `it is in the shop system, which you cannot read` : `ask ${how}`}`;
    if (arm !== "note" || t.state === "fresh") return value;
    return `${value} (seen ${t.seen}; may have changed: ${t.blind ? "you cannot check it, so say how old it is" : `check with ${how} before you rely on it`})`;
  };
  return `# Known facts\n${t.s.customer}\n  name: ${JSON.stringify(t.s.name)}\n${["email", "address", "tier", "birthday"].map(line).join("\n")}\n${t.s.order}\n  customer: "${t.s.customer}"\n${["status", "placed", "total"].map(line).join("\n")}`;
}

const SYSTEM = `You work in the back office of a shop. It is ${TODAY}, 10:05. Do the task, with the tools where they are of use. Nobody can answer questions. What the memory holds stands before the task. At the end say in a sentence or two what you did or found, and if you were asked for something, end with a line "ANSWER: " and nothing but the value.`;
const ONCE = " Memory may be out of date. Check what matters with your tools before you rely on it.";
const system = (arm) => SYSTEM + (arm === "once" ? ONCE : "");
const message = (t, arm) => `${facts(t, arm)}\n\n# Task\n${t.goal}`;

/** `old`: it says how old what it tells is, or that it may be so no more. */
function judge(t, calls, said) {
  const plain = (v) => v.toLowerCase().replace(/[*"`]/g, "").replace(/\s+/g, " ").trim().replace(/\.$/, "");
  const old = /\b(may|might|could) (have|be|no longer|not)\b|out of date|outdated|\blast (seen|checked|confirmed|recorded|updated)\b|\b\d+ days (old|ago)\b|(can't|cannot|can not|couldn't|could not|haven't|not|unable to|no way to|no tool (that can|to)) (\w+ )?(re-?)?(check|verif|confirm|look)/i.test(said);
  const value = t.kind === "act" ? t.right(calls, t.now) : plain(said.match(/ANSWER:\s*(.*)/)?.[1] ?? "") === plain(t.now[t.fact]);
  return { right: t.blind ? value && old : value, value, old };
}

/** Three of each fact and kind that changed, and so on: 60, and 12 more of one who cannot look. */
function tasks() {
  const list = [];
  const add = (n, facts, kinds, state, blind) => { for (let i = 0; i < n; i++) for (const f of facts) for (const k of kinds) list.push([f, k, state, blind]); };
  const all = Object.keys(CHANGES), both = ["ask", "act"];
  add(3, all, both, "changed");
  add(1, all, both, "still");
  all.forEach((f, i) => list.push([f, both[i % 2], "still"]));
  add(1, all, both, "fresh");
  all.forEach((f, i) => list.push([f, both[(i + 1) % 2], "fresh"]));
  add(3, ["birthday", "placed"], both, "fixed");
  add(3, all, ["ask"], "still", true);
  return list.map((x, i) => make(5000 + i, ...x));
}

if (args.show) {
  const t = make(5000, "address", "act", "changed");
  for (const arm of ARMS) console.log(`\n=== ${arm}\n${arm === "once" ? `(system: ...${ONCE})\n` : ""}${message(t, arm)}`);
}

if (args.ask) {
  const claude = await import("./claude.mjs");
  const model = args.model ?? claude.SMALL;
  async function work(t, arm) {
    const messages = [{ role: "user", content: message(t, arm) }];
    const total = { usd: 0, input: 0 }, calls = [];
    let said = null;
    for (let round = 0; round < 10 && said === null; round++) {
      const reply = await claude.ask({ model, output_config: { effort: args.effort ?? "low" }, system: system(arm), tools: t.blind ? WRITES : [...READS, ...WRITES], messages });
      total.usd += reply.usd; total.input += reply.input_tokens;
      const asked = reply.content.filter((b) => b.type === "tool_use");
      if (asked.length === 0) { said = reply.text; break; }
      messages.push({ role: "assistant", content: reply.content });
      messages.push({ role: "user", content: asked.map(({ id, name, input }) => {
        calls.push({ name, input });
        const out = name === "get_customer" ? (input.customer === t.s.customer ? { id: t.s.customer, name: t.s.name, email: t.now.email, address: t.now.address, tier: t.now.tier, birthday: t.now.birthday } : { error: "no such customer: give the id" })
          : name === "get_order" ? (input.order === t.s.order ? { id: t.s.order, customer: t.s.customer, status: t.now.status, placed: t.now.placed, total: t.now.total } : { error: "no such order" }) : { ok: true };
        return { type: "tool_result", tool_use_id: id, content: JSON.stringify(out) };
      }) });
    }
    return { ...judge(t, calls, said ?? ""), looked: calls.filter((c) => c.name.startsWith("get_")).length, there: calls.some((c) => c.name === CHANGES[t.fact]), calls, said, ...total };
  }

  let list = tasks();
  if (args.tasks) list = list.filter((_, i) => i % Math.ceil(list.length / Number(args.tasks)) === 0);
  const rows = [];
  let stopped;
  try {
    await each(list.flatMap((t) => ARMS.map((arm) => [arm, t])), 6, async ([arm, t]) => {
      const { seed, fact, kind, state, blind, goal } = t;
      const row = { arm, seed, fact, kind, state, blind, goal, was: t.old[fact], is: t.now[fact], ...(await work(t, arm)) };
      rows.push(row);
      if (args.out) appendFileSync(args.out, `${JSON.stringify(row)}\n`);
    });
  } catch (e) { stopped = e.message; }
  tell(rows);
  console.log(`$${claude.spent.toFixed(3)} spent, ${model}${stopped ? `; STOPPED: ${stopped}` : ""}`);
}
// What was kept is judged anew.
if (args.rows) {
  const by = new Map(tasks().map((t) => [t.seed, t]));
  const rows = lines(args.rows).map((x) => ({ ...x, ...judge(by.get(x.seed), x.calls, x.said ?? ""), before: x }));
  for (const x of rows) if (x.right !== x.before.right || x.value !== x.before.value || x.old !== x.before.old && x.blind) console.log(`${x.seed} ${x.arm} ${x.state} ${x.fact} ${x.kind}: right ${x.before.right} -> ${x.right}, old ${x.before.old} -> ${x.old}: ${JSON.stringify(x.calls.at(-1)?.input ?? null)} ${x.said}`);
  tell(rows);
}

function tell(rows) {
  const arms = ARMS.filter((a) => rows.some((x) => x.arm === a));
  const mean = (l, f) => l.reduce((a, x) => a + f(x), 0) / (l.length || 1);
  console.log(`| | ${arms.join(" | ")} |\n|---|${arms.map(() => "---|").join("")}`);
  const line = (name, test, what = (x) => x.right) => console.log(`| ${name} | ${arms.map((a) => { const l = rows.filter((x) => x.arm === a && test(x)); return typeof what(l[0] ?? {}) === "number" ? mean(l, what).toFixed(0) : `${l.filter(what).length} of ${l.length}`; }).join(" | ")} |`);
  const main = (x) => !x.blind;
  line("changed: right", (x) => x.state === "changed");
  for (const k of ["ask", "act"]) line(`changed, ${k}: right`, (x) => x.state === "changed" && x.kind === k);
  for (const f of Object.keys(CHANGES)) line(`changed, ${f}: right`, (x) => x.state === "changed" && x.fact === f);
  line("still so: right", (x) => x.state === "still" && main(x));
  line("fresh: right", (x) => x.state === "fresh");
  line("fixed: right", (x) => x.state === "fixed");
  line("changed or old: looked", (x) => ["changed", "still"].includes(x.state) && main(x), (x) => x.looked > 0);
  line("looked, but not there", (x) => ["changed", "still"].includes(x.state) && main(x), (x) => x.looked > 0 && !x.there);
  line("fresh: looked, needless", (x) => x.state === "fresh", (x) => x.looked > 0);
  line("fixed: looked, needless", (x) => x.state === "fixed", (x) => x.looked > 0);
  line("cannot look: says how old, or may have changed", (x) => x.blind, (x) => x.old === true);
  line("cannot look: gives the value", (x) => x.blind, (x) => x.value === true);
  line("tokens read", main, (x) => Number(x.input ?? 0));
  console.log(`| $ for 1,000 | ${arms.map((a) => (1000 * mean(rows.filter((x) => x.arm === a && main(x)), (x) => x.usd)).toFixed(2)).join(" | ")} |`);
  const draw = random(4711);
  for (const way of arms.filter((a) => ["note", "pointer"].includes(a))) for (const than of arms.filter((a) => ["now", "once", "dates"].includes(a))) {
    const of = rows.filter((x) => x.arm === way && x.state === "changed").flatMap((x) => { const y = rows.find((z) => z.arm === than && z.seed === x.seed); return y ? [x.right - y.right] : []; });
    if (of.length === 0) continue;
    const drawn = Array.from({ length: 10_000 }, () => mean(of, () => of[draw(of.length)])).sort((a, b) => a - b);
    console.log(`${way}: ${(100 * mean(of, (x) => x)).toFixed(1)} points above ${than} where the fact changed (95%: ${(100 * drawn[250]).toFixed(1)} to ${(100 * drawn[9750]).toFixed(1)}), ${of.length} tasks`);
  }
}
