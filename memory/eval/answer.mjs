// Answers on LongMemEval: given what the context compiler found, does a
// model answer the question, and how does that compare with giving it the
// whole history?
//
// This calls the Claude API and costs money. It stops when --max-usd is
// reached, and keeps every answer in --out, so a run can be continued.
//
// Start the servers as in longmemeval.mjs, then:
//   node --env-file=.dev.vars eval/answer.mjs --data eval/data/longmemeval_s_cleaned.json \
//     --n 12 --max-usd 10 --out eval/data/answers.jsonl [--reuse full] [--only compiled]
//
// --reuse <run> takes the shards an earlier longmemeval.mjs --run <run> filled.

import { appendFileSync } from "node:fs";
import { answer, final, judge, MODEL, render, spent } from "./claude.mjs";
import { args, call, choose, ingest, lines, time } from "./lme.mjs";

const COMPILED = { "2000 tokens": 2000, "8000 tokens": 8000 };
const ALL = { ...COMPILED, "whole history": null };
// --only compiled leaves out the whole history, which costs some 40 times as much.
const CONTEXTS = args.only === "compiled" ? COMPILED : ALL;

const same = (id, context) => (d) => d.id === id && d.context === context;
// An answer is kept before it is judged, and again with the verdict.
const done = [...new Map(lines(args.out).map((r) => [`${r.id} ${r.context}`, r])).values()];
const judged = done.filter((d) => d.correct !== undefined);
const { chosen } = choose(args.data, Number(args.n ?? 12));
let stopped = null;

for (const [i, q] of chosen.entries()) {
  const todo = Object.keys(CONTEXTS).filter((c) => !judged.some(same(q.question_id, c)));
  if (todo.length === 0 || stopped) continue;
  try {
    const tenant = `lme-${args.reuse ?? "answer"}-${q.question_id}`;
    if (todo.some((c) => !done.some(same(q.question_id, c)))) await ingest(tenant, q, args.reuse !== undefined);
    for (const context of todo) {
      const budget = CONTEXTS[context];
      let row = done.find(same(q.question_id, context));
      if (row === undefined) {
        let wanted = null;
        if (budget !== null) {
          const validAt = time(q.question_date) + 86_400_000;
          const c = await call(tenant, "compile", { query: q.question, validAt, k: 50, budget, hop: false });
          wanted = new Set(c.items.map((item) => item.subject));
        }
        const given = await answer(q, render(q, wanted));
        row = {
          id: q.question_id, type: q.question_type, context, question: q.question, reference: q.answer, response: given.text,
          input_tokens: given.input_tokens, ms: given.ms, usd: given.usd,
        };
        done.push(row);
        appendFileSync(args.out, JSON.stringify(row) + "\n");
      }
      const { correct, reason, usd } = await judge(q, row.response);
      Object.assign(row, { correct, reason, judge_usd: usd });
      judged.push(row);
      appendFileSync(args.out, JSON.stringify(row) + "\n");
    }
    console.error(`${i + 1}/${chosen.length} ${q.question_type} ${q.question_id}: $${spent.toFixed(2)} so far`);
  } catch (e) {
    console.error(`${q.question_id}: ${e.message}`);
    if (final(e)) stopped = e.message;
  }
}

const mean = (rows, f) => rows.reduce((a, r) => a + f(r), 0) / rows.length;
function table(title, contexts, questions) {
  // Only the questions answered from each of these contexts, so that the rows compare.
  const ids = questions.map((q) => q.question_id).filter((id) => contexts.every((c) => judged.some(same(id, c))));
  if (ids.length === 0) return;
  console.log(`\n${title} (${ids.length} questions)\ncontext\tcorrect\tinput tokens\tseconds\t$ an answer`);
  for (const context of contexts) {
    const rows = judged.filter((d) => d.context === context && ids.includes(d.id));
    const right = rows.filter((r) => r.correct).length;
    console.log([context, `${right}/${rows.length}`, mean(rows, (r) => r.input_tokens).toFixed(0), (mean(rows, (r) => r.ms) / 1000).toFixed(1), mean(rows, (r) => r.usd).toFixed(4)].join("\t"));
  }
}

console.log(`${MODEL} answering and judging`);
table("every context", Object.keys(ALL), chosen);
if (args.only === "compiled") {
  table("compiled", Object.keys(CONTEXTS), chosen);
  for (const type of new Set(chosen.map((q) => q.question_type))) table(type, Object.keys(CONTEXTS), chosen.filter((q) => q.question_type === type));
}
console.log(`\nspent in this run, judging included: $${spent.toFixed(2)}${stopped ? `; ${stopped}` : ""}`);
