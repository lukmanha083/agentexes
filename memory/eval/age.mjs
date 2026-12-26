// Should what is old rank lower? LongMemEval, by the messages of `context`:
// is all that holds the answer within the budget, if the rank of a message is
// lowered by its age? No model is asked, and nothing is paid.
//
// It asks once for a long list and ranks that anew for each way, so that all
// ways see the same search. Set up as longmemeval.mjs says at its top.
//
//   node eval/age.mjs --data eval/data/longmemeval_s_cleaned.json --n 60 --out <file>

import { appendFileSync } from "node:fs";
import { args, call, choose, flush, lines, time } from "./lme.mjs";

const DAY = 86_400_000;
const { chosen } = choose(args.data, Number(args.n ?? 60));
const done = new Set(lines(args.out).map((r) => r.id));

for (const q of chosen) {
  if (done.has(q.question_id)) continue;
  // Its own, as a run that stopped left some of the messages.
  const tenant = `age-${crypto.randomUUID()}-${q.question_id}`;
  await call(tenant, "defineOntology", { types: ["agent"], predicates: {} });
  const evidence = new Set();
  for (const [s, turns] of q.haystack_sessions.entries()) {
    const at = time(q.haystack_dates[s]);
    for (let i = 0; i < turns.length; i += 100) {
      await call(tenant, "addMessages", { actor: "bot", session: `s${s}`, messages: turns.slice(i, i + 100).map((t) => ({ role: t.role, text: t.content || "(empty)", at })) });
    }
    turns.forEach((t, i) => t.has_answer && evidence.add(`s${s}:${i + 1}`));
  }
  await flush(tenant);
  const { past } = await call(tenant, "context", { actor: "bot", query: q.question, budget: 1_000_000, shares: { past: 100, recent: 0, profile: 0, facts: 0, skills: 0, runs: 0 } });
  appendFileSync(args.out, `${JSON.stringify({
    id: q.question_id, type: q.question_type, evidence: [...evidence], sessions: q.answer_session_ids.map((id) => `s${q.haystack_session_ids.indexOf(id)}`),
    past: past.map((m) => ({ key: `${m.session}:${m.n}`, s: m.session, tokens: Math.ceil((m.text.length + 60) / 4), age: (time(q.question_date) - m.at) / DAY })),
  })}\n`);
  console.error(`${q.question_type} ${q.question_id}: ${past.length} found`);
}

const rows = lines(args.out);
// The rank says all of a message but its age: 1 / (60 + rank), as the lists were joined.
const WAYS = { "as it is": () => 1 };
for (const floor of [0.5, 0.8]) for (const half of [365, 90, 30]) WAYS[`half-life ${half} d, ${floor} at least`] = (age) => floor + (1 - floor) * 2 ** (-Math.max(age, 0) / half);
const types = [...new Set(rows.map((r) => r.type))].sort();
for (const budget of [2000, 8000]) {
  console.log(`\nAll sessions of the answer within ${budget} tokens, of ${rows.length}\n| Way | all | ${types.join(" | ")} | turns of the answer |\n|---|---|${types.map(() => "---|").join("")}---|`);
  for (const [name, of] of Object.entries(WAYS)) {
    const got = rows.map((r) => {
      const ranked = r.past.map((m, i) => ({ ...m, score: of(m.age) / (61 + i) })).sort((a, b) => b.score - a.score);
      let left = budget;
      const taken = ranked.filter((m) => m.tokens <= left && ((left -= m.tokens), true));
      const [ss, ks] = [new Set(taken.map((m) => m.s)), new Set(taken.map((m) => m.key))];
      return { type: r.type, all: r.sessions.every((s) => ss.has(s)), turns: r.evidence.length === 0 ? null : r.evidence.filter((k) => ks.has(k)).length / r.evidence.length };
    });
    const count = (l) => l.filter((g) => g.all).length;
    const t = got.map((g) => g.turns).filter((x) => x !== null);
    console.log(`| ${name} | ${count(got)} | ${types.map((ty) => count(got.filter((g) => g.type === ty))).join(" | ")} | ${(t.reduce((a, b) => a + b, 0) / t.length).toFixed(3)} |`);
  }
}
