// The same on Cloudflare as at home? Run against a shard deployed with
// Workers AI and Vectorize, and against one at home with the same embedding
// model and an exact search, this measures:
//   - retrieval on LongMemEval, one question of each type;
//   - the time of a call, next to that of a call that does nothing;
//   - how long a fact just written waits until the vector search finds it.
//
//   CLOUD_ADMIN_TOKEN=... node eval/cloud.mjs --url https://... --data <file> --out <file>
// At home the token is "eval", as in longmemeval.mjs; the embedding server
// takes the model as its second argument: BAAI/bge-base-en-v1.5.

import { writeFileSync } from "node:fs";
import { args, call, choose, fillOnce, flush, time } from "./lme.mjs";

const RUN = args.run ?? "a";
const DAY = 86_400_000;
const LAG_TRIES = Number(args.lag ?? 8);
const VARIANTS = { keyword: ["keyword"], vector: ["vector"], both: ["keyword", "vector"] };
const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const timed = async (work) => {
  const started = performance.now();
  const value = await work();
  return { value, ms: performance.now() - started };
};
const quantile = (values, q) => [...values].sort((a, b) => a - b)[Math.min(values.length - 1, Math.floor(q * values.length))];
const ONTOLOGY = { types: ["turn"], predicates: { text: { domain: "turn", kind: "string", search: true } } };

/** Asks the vector search for a text by its own words until it finds the fact. Returns the wait. */
async function untilFound(tenant, subject, query, validAt, most = 600_000) {
  const started = performance.now();
  for (;;) {
    const found = await call(tenant, "compile", { query, validAt, k: 20, budget: 100_000, sources: ["vector"], hop: false });
    const waited = performance.now() - started;
    if (found.items.some((i) => i.subject === subject)) return waited;
    if (waited > most) return null;
    await wait(1000);
  }
}

const chosen = choose(args.data, 6).chosen.slice(0, Number(args.first ?? 6));
const writes = [];
const corpora = [];
for (const q of chosen) {
  const tenant = `cloud-${RUN}-${q.question_id}`;
  const sessionOf = new Map();
  const ops = q.haystack_sessions.flatMap((turns, s) =>
    turns.flatMap((turn, t) => {
      const id = `s${s}t${t}`;
      sessionOf.set(id, q.haystack_session_ids[s]);
      return [
        { op: "entity", id, type: "turn" },
        { op: "assert", subject: id, predicate: "text", value: turn.content || "(empty)", validFrom: time(q.haystack_dates[s]) },
      ];
    }),
  );
  await fillOnce(tenant, async () => {
    await call(tenant, "defineOntology", ONTOLOGY);
    for (let i = 0; i < ops.length; i += 100) writes.push((await timed(() => call(tenant, "transact", ops.slice(i, i + 100)))).ms);
  });
  const { ms } = await timed(() => flush(tenant));
  corpora.push({ q, tenant, sessionOf, last: ops.at(-1) });
  console.error(`${q.question_type}: ${sessionOf.size} turns written, embedded and sent in ${(ms / 1000).toFixed(1)} s`);
}

for (const { q, tenant, last } of corpora) {
  const waited = await untilFound(tenant, last.subject, last.value.slice(0, 200), time(q.question_date) + DAY);
  console.error(`${q.question_type}: the last turn is found after ${waited === null ? "more than 600" : (waited / 1000).toFixed(1)} s more`);
}

const results = [];
for (const { q, tenant, sessionOf } of corpora) {
  const wanted = new Set(q.answer_session_ids);
  const row = { id: q.question_id, type: q.question_type };
  for (const [name, sources] of Object.entries(VARIANTS)) {
    const ask = (more) => call(tenant, "compile", { query: q.question, validAt: time(q.question_date) + DAY, k: 50, hop: false, sources, ...more });
    const sessions = ({ items }) => [...new Set(items.map((i) => sessionOf.get(i.subject)))];
    const found = sessions(await ask({ budget: 1_000_000 }));
    const times = [];
    let given;
    for (let i = 0; i < 5; i++) {
      const { value, ms } = await timed(() => ask({ budget: 8000 }));
      given = value;
      times.push(ms);
    }
    const inBudget = new Set(sessions(given));
    row[name] = {
      "R@5": found.slice(0, 5).filter((s) => wanted.has(s)).length / wanted.size,
      "all@10": Number([...wanted].every((s) => found.slice(0, 10).includes(s))),
      "all@8000tok": Number([...wanted].every((s) => inBudget.has(s))),
      times,
      top: given.items.slice(0, 10).map((i) => i.subject),
      notes: given.notes,
    };
  }
  results.push(row);
}

const nothing = [];
for (let i = 0; i < 20; i++) nothing.push((await timed(() => call(corpora[0].tenant, "head"))).ms);

const lags = [];
const lagTenant = `cloud-${RUN}-lag`;
if (LAG_TRIES > 0 && (await call(lagTenant, "head")) === 0) await call(lagTenant, "defineOntology", ONTOLOGY);
const THINGS = ["a violin repair in Lisbon", "the price of saffron", "a broken ski lift", "beekeeping on the roof", "a lost passport in Osaka", "the marathon training plan", "a leaking aquarium", "learning Icelandic verbs", "an old typewriter ribbon", "a meteor shower in August"];
for (let i = 0; i < LAG_TRIES; i++) {
  const id = `n${Date.now()}`;
  const value = `Note ${id}: ${THINGS[i % THINGS.length]}`;
  await call(lagTenant, "transact", [{ op: "entity", id, type: "turn" }, { op: "assert", subject: id, predicate: "text", value, validFrom: 1 }]);
  const byKeyword = await call(lagTenant, "compile", { query: id, sources: ["keyword"], hop: false });
  // Workers AI fails now and then; the fact waits in the outbox and is sent again.
  const { ms } = await timed(async () => {
    for (let tries = 1; ; tries++) {
      try {
        return await flush(lagTenant);
      } catch (e) {
        if (tries === 60) throw e;
        console.error(e.message);
        await wait(1000);
      }
    }
  });
  lags.push({ keywordAtOnce: byKeyword.items.some((x) => x.subject === id), send: ms, found: await untilFound(lagTenant, id, value, Date.now() + DAY) });
}

const mean = (values) => values.reduce((a, b) => a + b, 0) / values.length;
console.log("search\tR@5\tall@10\tall@8000tok\tmedian ms\tp95 ms");
for (const name of Object.keys(VARIANTS)) {
  const times = results.flatMap((r) => r[name].times);
  console.log([name, ...["R@5", "all@10", "all@8000tok"].map((m) => mean(results.map((r) => r[name][m])).toFixed(3)), quantile(times, 0.5).toFixed(0), quantile(times, 0.95).toFixed(0)].join("\t"));
}
console.log(`a call that does nothing: median ${quantile(nothing, 0.5).toFixed(0)} ms, p95 ${quantile(nothing, 0.95).toFixed(0)} ms`);
if (writes.length > 0) console.log(`a write of 50 turns: median ${quantile(writes, 0.5).toFixed(0)} ms, p95 ${quantile(writes, 0.95).toFixed(0)} ms`);
if (lags.length > 0) {
  console.log(`a fact just written: found by keyword at once ${lags.filter((l) => l.keywordAtOnce).length} of ${lags.length} times;`);
  console.log(`embedded and sent in ${quantile(lags.map((l) => l.send), 0.5).toFixed(0)} ms (median), then found by vector after ${lags.map((l) => ((l.found ?? Infinity) / 1000).toFixed(1)).join(", ")} s`);
}
if (args.out) writeFileSync(args.out, JSON.stringify({ results, nothing, writes, lags }, null, 1));
