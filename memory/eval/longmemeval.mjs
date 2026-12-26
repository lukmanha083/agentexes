// Retrieval on LongMemEval: does the context compiler find the sessions
// that hold the answer?
//
// It measures retrieval only. No model reads the context and none judges an
// answer, so this says whether the evidence is found, not whether a
// question would be answered.
//
//   1. uv run --with fastembed eval/embed_server.py 8901
//   2. npx wrangler dev --port 8787 --var ADMIN_TOKEN:eval \
//        --var EMBED_URL:http://127.0.0.1:8901/v1/embeddings --var EMBED_MODEL:bge-small-en-v1.5
//   3. node eval/longmemeval.mjs --data eval/data/longmemeval_s_cleaned.json --n 60
//
// Each question gets a shard of its own. A session is an entity, a turn is
// an entity with its text, and a turn refers to its session and to the turn
// it follows, so that one hop from a turn reaches the turns beside it.

import { writeFileSync } from "node:fs";
import { args, call, choose, ingest, time } from "./lme.mjs";

const N = Number(args.n ?? 60);
const RUN = args.run ?? "a";
const BUDGET = Number(args.budget ?? 2000);

const VARIANTS = {
  keyword: { sources: ["keyword"], hop: false },
  vector: { sources: ["vector"], hop: false },
  both: { sources: ["keyword", "vector"], hop: false },
  "both+hop": { sources: ["keyword", "vector"], hop: true },
};

/** The sessions of the turns retrieved, each once, in the order found. */
function sessions(items, sessionOf) {
  return [...new Set(items.filter((i) => i.predicate === "text").map((i) => sessionOf.get(i.subject)))];
}

async function measure(tenant, q, { sessionOf, evidence }) {
  const validAt = time(q.question_date) + 86_400_000;
  const wanted = new Set(q.answer_session_ids);
  const row = {};
  for (const [name, variant] of Object.entries(VARIANTS)) {
    const started = performance.now();
    const ranked = await call(tenant, "compile", { query: q.question, validAt, k: 50, budget: 1_000_000, ...variant });
    const ms = performance.now() - started;
    const found = sessions(ranked.items, sessionOf);
    const recall = (k) => found.slice(0, k).filter((s) => wanted.has(s)).length / wanted.size;
    const turns = ranked.items.filter((i) => i.predicate === "text").slice(0, 10);
    // What a model would be given: the context within a budget of tokens.
    const given = await call(tenant, "compile", { query: q.question, validAt, k: 50, budget: BUDGET, ...variant });
    const inBudget = new Set(sessions(given.items, sessionOf));
    row[name] = {
      "R@5": recall(5),
      "R@10": recall(10),
      "all@10": Number(recall(10) === 1),
      "turn@10": evidence.size === 0 ? null : Number(turns.some((i) => evidence.has(i.subject))),
      [`all@${BUDGET}tok`]: Number([...wanted].every((s) => inBudget.has(s))),
      ms,
    };
  }
  return row;
}

const { types, chosen } = choose(args.data, N);

const results = [];
for (const [i, q] of chosen.entries()) {
  const tenant = `lme-${RUN}-${q.question_id}`;
  const started = performance.now();
  const corpus = await ingest(tenant, q);
  const ingestMs = performance.now() - started;
  const row = await measure(tenant, q, corpus);
  results.push({ id: q.question_id, type: q.question_type, turns: corpus.turns, ingestMs, row });
  console.error(`${i + 1}/${chosen.length} ${q.question_type} ${q.question_id}: ${corpus.turns} turns in ${(ingestMs / 1000).toFixed(1)} s`);
}

function mean(values) {
  const known = values.filter((v) => v !== null);
  return known.length === 0 ? NaN : known.reduce((a, b) => a + b, 0) / known.length;
}

function table(rows, title) {
  const metrics = Object.keys(rows[0].row.keyword);
  console.log(`\n${title} (${rows.length} questions)`);
  console.log(["variant", ...metrics].join("\t"));
  for (const name of Object.keys(VARIANTS)) {
    const cells = metrics.map((m) => {
      const v = mean(rows.map((r) => r.row[name][m]));
      return m === "ms" ? v.toFixed(0) : v.toFixed(3);
    });
    console.log([name, ...cells].join("\t"));
  }
}

table(results, "all");
for (const type of types) table(results.filter((r) => r.type === type), type);
console.log(`\ningest: ${mean(results.map((r) => r.ingestMs / r.turns)).toFixed(1)} ms a turn, embedding included`);
if (args.out) writeFileSync(args.out, JSON.stringify(results, null, 1));
