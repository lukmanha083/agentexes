// What a long talk does to the context of a turn: how much of a prompt is the
// same as the one before, from its first letter (what a provider can take from
// its cache), how often a summary has to be written, and how many messages are
// in no part of it. No model is asked: a summary is a text as long as it may be.
//   node eval/window.mjs   (a TeslaDB at STORE, with ADMIN_TOKEN; PAST: another share of the layer `past`, as 0)
import { readFileSync } from "node:fs";

const TURNS = Number(process.env.TURNS ?? 150);
const [q] = JSON.parse(readFileSync(new URL("./data/longmemeval_s_cleaned.json", import.meta.url), "utf8")).slice(Number(process.env.Q ?? 0));
const talk = q.haystack_sessions.flat().filter((t) => t.content).map((t) => ({ role: t.role, text: t.content.slice(0, 10_000) }));
const tokens = (text) => Math.ceil(text.length / 4);

async function run(name, budget, when) {
  const call = async (method, body) => {
    const r = await fetch(`${process.env.STORE}/t/window-${process.pid}-${name.replace(/\W/g, "")}-${budget}/${method}`.replaceAll(" ", ""), { method: "POST", headers: { authorization: `Bearer ${process.env.ADMIN_TOKEN}`, "content-type": "application/json" }, body: JSON.stringify(body) });
    const { result, error } = await r.json();
    if (!r.ok) throw new Error(error);
    return result;
  };
  await call("defineOntology", { types: ["agent", "user"], predicates: { city: { domain: "user", kind: "string" }, diet: { domain: "user", kind: "string" }, language: { domain: "user", kind: "string" } } });
  await call("transact", [{ op: "entity", id: "bot", type: "agent" }, { op: "entity", id: "ana", type: "user" }, ...Object.entries({ city: "Bandung", diet: "no nuts", language: "Indonesian" }).map(([predicate, value]) => ({ op: "assert", subject: "ana", predicate, value }))]);
  let [before, same, all, summaries, missing, turns, n, covered] = ["", 0, 0, 0, 0, 0, 0, 0];
  const ask = { actor: "bot", session: "s", budget, ...(process.env.PAST !== undefined && { shares: { past: Number(process.env.PAST) } }) };
  for (const m of talk) {
    await call("addMessages", { actor: "bot", session: "s", with: "ana", messages: [m] });
    n++;
    if (m.role !== "user") continue;
    if (turns === TURNS) break;
    turns++;
    let c = await call("context", { ...ask, query: m.text });
    const upTo = when(c, n);
    if (upTo > covered) {
      covered = upTo;
      summaries++;
      await call("summarize", { actor: "bot", session: "s", upTo, text: `Summary ${summaries}. ${"What matters of the talk so far. ".repeat(Math.floor(((c.compact?.most ?? 550) * 4 - 40) / 33))}` });
      c = await call("context", { ...ask, query: m.text });
    }
    const line = (x) => `${x.role}: ${x.text}\n`;
    const prompt = `${c.standing}\n${c.recent.slice(0, -1).map(line).join("")}${c.text}\n${c.recent.slice(-1).map(line).join("")}`;
    let k = 0;
    while (k < prompt.length && prompt[k] === before[k]) k++;
    if (turns > 1) { same += tokens(prompt.slice(0, k)); all += tokens(prompt); }
    if (c.unsummarized > 0) missing++;
    before = prompt;
  }
  console.log(`| ${name} | ${budget} | ${Math.round((100 * same) / all)}% | ${summaries} | ${missing} | ${Math.round(all / (turns - 1))} |`);
}

const WAYS = {
  never: () => 0,
  "when some fell out": (c, n) => (c.unsummarized > 0 ? n - c.recent.length : 0),
  "as `compact` says": (c) => c.compact?.upTo ?? 0,
};
console.log(`${TURNS} turns of one talk\n| Way | Budget | The same as before | Summaries | Turns with messages in no part | Tokens |\n|---|---|---|---|---|---|`);
for (const budget of [8000, 32000]) for (const [name, when] of Object.entries(WAYS)) await run(name, budget, when);
