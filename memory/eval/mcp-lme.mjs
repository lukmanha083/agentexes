// LongMemEval through MCP: does the tool search_memory, asked by the official
// client with the question as it is, return what holds the answer? It is scored
// on the text a model would be given. With `--ask yes` a model answers from that
// text alone, and is judged: some $0.002 a question with Haiku, the key as for
// answer.mjs. Without it nothing is paid.
//
// Set up as longmemeval.mjs says at its top, with `--var TOKEN_SECRET:...` too
// (32 characters or more), then:
//   node eval/mcp-lme.mjs --url http://127.0.0.1:8787 --data eval/data/longmemeval_s_cleaned.json --n 90 --out <file>
// Some 25 seconds a question. On Cloudflare fill several at once, and wait for
// Vectorize before the first is asked: `--at-once 4 --settle 240`. A line that is not as it was said is counted, as the memory changed it.

import { appendFileSync } from "node:fs";
import { Client, StreamableHTTPClientTransport } from "@modelcontextprotocol/client";
import { args, call, choose, flush, lines, time } from "./lme.mjs";

if (!args.out || !args.url) throw new Error("--out and --url are needed");
const { chosen, types } = choose(args.data, Number(args.n ?? 60));
const done = new Set(lines(args.out).map((r) => r.id));
const model = args.ask ? await import("./claude.mjs") : undefined;
const small = { model: model?.SMALL, max_tokens: 6000 };
const dayOf = (at) => new Date(at).toISOString().slice(0, 10);

/** Each of a list, so many at a time. One that fails is told, and is done by the next run; the exit code says that it is not all. */
async function each(list, most, run) {
  const queue = [...list];
  const kept = [];
  await Promise.all(Array.from({ length: most }, async () => {
    for (let q; (q = queue.shift()); ) await run(q).then((x) => kept.push(x), (e) => { process.exitCode = 1; console.error(`${q.question_id ?? q.q.question_id}: ${e.message}`); });
  }));
  return kept;
}

async function fill(q) {
  const tenant = `mcplme-${crypto.randomUUID()}-${q.question_id}`;
  await call(tenant, "defineOntology", { types: ["agent"], predicates: {} });
  const turnsOf = new Map(); // text -> [{ key, s, day }]
  const evidence = new Set();
  const began = performance.now();
  let stored = 0;
  for (const [s, turns] of q.haystack_sessions.entries()) {
    const at = time(q.haystack_dates[s]);
    turns.forEach((t, i) => {
      const text = t.content || "(empty)", key = `s${s}:${i + 1}`;
      turnsOf.set(text, [...(turnsOf.get(text) ?? []), { key, s: `s${s}`, day: dayOf(at) }]);
      if (t.has_answer) evidence.add(key);
    });
    for (let i = 0; i < turns.length; i += 100)
      await call(tenant, "addMessages", { actor: "bot", session: `s${s}`, messages: turns.slice(i, i + 100).map((t) => ({ role: t.role, text: t.content || "(empty)", at })) });
    stored += turns.length;
  }
  await flush(tenant);
  const fillMs = performance.now() - began;
  console.error(`filled ${q.question_id} in ${(fillMs / 1000).toFixed(0)} s`);
  return { q, tenant, turnsOf, evidence, stored, fillMs };
}

async function measure({ q, tenant, turnsOf, evidence, stored, fillMs }) {
  const { token } = await call(tenant, "createToken", { name: "eval", actor: "bot", reads: "all", methods: ["context"] });
  const seen = {};
  for (const mode of ["auto", "legacy"]) {
    const client = new Client({ name: "lme", version: "1" }, { versionNegotiation: { mode } });
    await client.connect(new StreamableHTTPClientTransport(new URL(`${args.url}/t/${tenant}/mcp`), { requestInit: { headers: { Authorization: `Bearer ${token}` } } }));
    const start = performance.now();
    const r = await client.callTool({ name: "search_memory", arguments: { query: q.question } });
    const ms = performance.now() - start;
    if (r.isError) throw new Error(`${q.question_id}: ${r.content[0].text}`);
    seen[mode] = { text: r.content[0].text, ms, version: client.getNegotiatedProtocolVersion() };
    await client.close();
  }
  const text = seen.auto.text;
  if (/vector search failed/.test(text)) throw new Error(`${q.question_id}: ${text.slice(-200)}`);
  let unknown = 0;
  /** The turns a line is a part of, if it was cut; none if it may be of more than one text. */
  const cut = (said) => {
    const part = said.replace(/^\[…\] | \[…\]$/g, "");
    const wholes = part === said ? [] : [...turnsOf].filter(([whole]) => whole.includes(part));
    return wholes.length === 1 ? wholes[0][1] : [];
  };
  const found = text.split("\n").filter((l) => l.startsWith('{"at"')).map((l) => {
    const m = JSON.parse(l), all = turnsOf.get(m.text) ?? cut(m.text);
    const hit = all.find((t) => String(m.at).startsWith(t.day)) ?? all[0];
    if (hit === undefined) unknown++;
    return hit;
  }).filter(Boolean);
  const wanted = new Set(q.answer_session_ids.map((id) => `s${q.haystack_session_ids.indexOf(id)}`));
  const order = [...new Set(found.map((t) => t.s))];
  const recall = (k) => order.slice(0, k).filter((s) => wanted.has(s)).length / wanted.size;
  const keys = new Set(found.map((t) => t.key));
  const row = {
    id: q.question_id, type: q.question_type, stored, fillMs, shown: found.length, sessions: order.length, unknown, tokens: Math.ceil(text.length / 4),
    r5: recall(5), r10: recall(10), any: [...wanted].some((s) => order.includes(s)), all: [...wanted].every((s) => order.includes(s)),
    turns: evidence.size === 0 ? null : [...evidence].filter((k) => keys.has(k)).length / evidence.size,
    ms: seen.auto.ms, msLegacy: seen.legacy.ms, sameByBoth: seen.auto.text === seen.legacy.text, versions: [seen.auto.version, seen.legacy.version],
    missed: [...wanted].filter((s) => !order.includes(s)).length, wanted: wanted.size, question: q.question,
  };
  if (args.ask) {
    const reply = await model.answer(q, text, undefined, small);
    Object.assign(row, { said: reply.text, right: (await model.judge(q, reply.text, small)).correct });
  }
  appendFileSync(args.out, `${JSON.stringify(row)}\n`);
  console.error(`${lines(args.out).length} ${q.question_type} ${q.question_id}: all ${row.all}, turns ${row.turns}, shown ${row.shown}, unknown ${unknown}${args.ask ? `, right ${row.right}, $${model.spent.toFixed(3)} so far` : ""}`);
}

const filled = await each(chosen.filter((q) => !done.has(q.question_id)), Number(args["at-once"] ?? 1), fill);
if (args.settle && filled.length > 0) await new Promise((go) => setTimeout(go, Number(args.settle) * 1000));
await each(filled, 1, measure);

const rows = lines(args.out);
const mean = (l, f) => { const v = l.map(f).filter((x) => x !== null); return v.length ? v.reduce((a, b) => a + Number(b), 0) / v.length : NaN; };
console.log("| type | n | R@5 | R@10 | any session | all sessions | answer turns | tokens | answered right |\n|---|---|---|---|---|---|---|---|---|");
for (const t of ["all", ...types]) {
  const l = rows.filter((r) => t === "all" || r.type === t);
  console.log(`| ${t} | ${l.length} | ${mean(l, (r) => r.r5).toFixed(3)} | ${mean(l, (r) => r.r10).toFixed(3)} | ${l.filter((r) => r.any).length} | ${l.filter((r) => r.all).length} | ${mean(l, (r) => r.turns).toFixed(3)} | ${mean(l, (r) => r.tokens).toFixed(0)} | ${args.ask ? l.filter((r) => r.right).length : "-"} |`);
}
const ms = rows.map((r) => r.ms).sort((a, b) => a - b);
console.log(`search ms: median ${ms[ms.length >> 1].toFixed(0)}, p95 ${ms[Math.floor(ms.length * 0.95)].toFixed(0)}; the same by both versions: ${rows.filter((r) => r.sameByBoth).length} of ${rows.length}; lines not as they were said: ${rows.reduce((n, r) => n + r.unknown, 0)}`);
for (const r of rows.filter((r) => !r.all)) console.log(`missed ${r.missed} of ${r.wanted}: ${r.type} ${r.id} ${r.question}`);
