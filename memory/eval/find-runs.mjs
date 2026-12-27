// Does an agent that asks for past runs miss the right ones? The plan, and
// what counts as often, is in research.md §25. No model that costs money.
//   uv run --with fastembed eval/embed_server.py 8901 BAAI/bge-base-en-v1.5
//   npx esbuild src/search.ts --bundle --format=esm --outfile=eval/data/search.mjs
//   node eval/find-runs.mjs [--logs 20] [--seed 201] [--paid rows.jsonl] [--list]
//
// `--paid`: rows of `drafts.mjs --ask`, to see whether tasks failed where the right runs were not given.

import { DatabaseSync } from "node:sqlite";
import { job, makeLog, RULED } from "./drafts.mjs";
import { args, lines } from "./lme.mjs";
import { random } from "./office.mjs";

const { fuse, matching } = await import("./data/search.mjs");
const SHOWN = 3;
// As NEAREST in layers.ts.
const NEAREST = 3;
const WAYS = ["words", "meaning", "both"];

async function embed(texts) {
  const r = await fetch("http://127.0.0.1:8901/v1/embeddings", { method: "POST", body: JSON.stringify({ input: texts }) });
  return (await r.json()).data.map((d) => d.embedding);
}
const dot = (a, b) => a.reduce((s, x, i) => s + x * b[i], 0);

/** For each goal the runs of a log that each way finds, the likest first; with a verdict only those that have it. `also`: goals that are in the index too, and are not given. */
async function search(log, goals, also = []) {
  const db = new DatabaseSync(":memory:");
  db.exec("CREATE VIRTUAL TABLE run_text USING fts5(text, tokenize = 'porter unicode61')");
  const add = db.prepare("INSERT INTO run_text (rowid, text) VALUES (?, ?)");
  [...log.map((x) => x.goal), ...also].forEach((goal, i) => add.run(i + 1, goal));
  const get = db.prepare("SELECT rowid AS row FROM run_text WHERE run_text MATCH ? ORDER BY bm25(run_text), rowid DESC");
  const [of, asked] = [await embed(log.map((x) => x.goal)), await embed(goals)];
  return goals.map((goal, g) => (reached) => {
    const fits = (x) => reached === undefined || x.verdict.reached === reached;
    const match = matching(goal);
    const words = (match === null ? [] : get.all(match).flatMap((r) => log[r.row - 1] ?? [])).filter(fits);
    const meaning = log.map((x, i) => [dot(of[i], asked[g]), x]).sort((a, b) => b[0] - a[0]).map(([, x]) => x).filter(fits);
    return { words, meaning, both: fuse([words, meaning.slice(0, NEAREST)], (x) => x.id) };
  });
}

const rows = [];
const first = Number(args.seed ?? 201);
for (let seed = first; seed < first + Number(args.logs ?? 20); seed++) {
  const log = makeLog(seed, true);
  const tasks = RULED.flatMap((kind, k) => [0, 1, 2, 3, 4, 5].map((words) => ({
    seed, kind, put: words, other: !log.some((x) => x.kind === kind && x.words === words), goal: job(kind, 800_000 + seed * 1000 + k * 100 + words, words).goal,
  })));
  const found = await search(log, tasks.map((t) => t.goal));
  tasks.forEach((t, i) => {
    const all = found[i](), [right, wrong] = [found[i](true), found[i](false)];
    const of = (list) => list.filter((x) => x.kind === t.kind).length;
    rows.push({ ...t, ...Object.fromEntries(WAYS.map((w) => [w, { hits: of(all[w].slice(0, SHOWN)), right: of(right[w].slice(0, 2)), wrong: of(wrong[w].slice(0, 2)), top: all[w].slice(0, SHOWN).map((x) => x.goal) }])) });
  });
}

const percent = (l, test) => (100 * l.filter(test).length) / l.length;
const show = (l, test) => `${l.filter(test).length} of ${l.length} (${percent(l, test).toFixed(1)}%)`;
const [other, same] = [rows.filter((x) => x.other), rows.filter((x) => !x.other)];
console.log(`| | ${WAYS.join(" | ")} |\n|---|---|---|---|`);
const line = (name, l, test) => console.log(`| ${name} | ${WAYS.map((w) => show(l, (x) => test(x[w]))).join(" | ")} |`);
const missed = (f) => f.hits === 0;
line("missed, in other words", other, missed);
line("missed, in words of the log", same, missed);
line("all three of the kind, in other words", other, (f) => f.hits === SHOWN);
line("all three of the kind, in words of the log", same, (f) => f.hits === SHOWN);
line("of 2 right and 2 wrong runs none of the kind, in other words", other, (f) => f.right + f.wrong === 0);
line("the same, no right run of the kind", other, (f) => f.right === 0);
for (const kind of RULED) line(`missed in other words: ${kind}`, other.filter((x) => x.kind === kind), missed);

const draw = random(4711);
const logs = [...Map.groupBy(other, (x) => x.seed).values()];
for (const way of ["meaning", "both"]) {
  const drawn = Array.from({ length: 10_000 }, () => logs.map(() => logs[draw(logs.length)]).flat()).map((l) => percent(l, (x) => missed(x.words)) - percent(l, (x) => missed(x[way]))).sort((a, b) => a - b);
  console.log(`${way}: ${(percent(other, (x) => missed(x.words)) - percent(other, (x) => missed(x[way]))).toFixed(1)} points fewer missed than words, in other words (95%: ${drawn[250].toFixed(1)} to ${drawn[9750].toFixed(1)})`);
}
if (args.list) for (const [text, l] of Map.groupBy(other.filter((x) => missed(x.words) || missed(x.both)), (x) => `${x.kind} ${x.put}`)) {
  console.log(`\n${text}: ${l.length} times, as "${l[0].goal}"`);
  for (const w of WAYS) console.log(`  ${w}: ${l[0][w].top.join(" | ")}`);
}

if (args.paid) {
  // Those rows do not say which runs were given. The goals of the tasks before were in the index too, which
  // changes the weight of words; so this is worked out with none of them there, and with all.
  const all = lines(args.paid).filter((x) => x.goal && x.arm === "runs");
  const paid = all.filter((x) => RULED.includes(x.kind));
  for (const others of [false, true]) {
    const seen = [];
    for (const [round, l] of Map.groupBy(paid, (x) => x.round)) {
      const found = await search(makeLog(round), l.map((x) => x.goal), others ? all.filter((x) => x.round === round).map((x) => x.goal) : []);
      l.forEach((x, i) => { const all = found[i](); seen.push({ ...x, ...Object.fromEntries(WAYS.map((w) => [w, all[w].slice(0, SHOWN).filter((y) => y.kind === x.kind).length])) }); });
    }
    console.log(`\nThe paid tasks that were given the three likest runs, by how many of these were of the kind. Worked out, not kept; with ${others ? "all" : "none"} of the tasks in the index:`);
    for (let hits = 0; hits <= SHOWN; hits++) { const l = seen.filter((x) => x.words === hits); if (l.length > 0) console.log(`  ${hits}: right in ${show(l, (x) => x.right)}`); }
    for (const o of [false, true]) for (const [name, test] of [["all three", (x) => x.words === SHOWN], ["fewer", (x) => x.words < SHOWN]]) console.log(`  ${o ? "in other words" : "in words of the log"}, ${name}: right in ${show(seen.filter((x) => x.other === o && test(x)), (x) => x.right)}`);
    for (const w of WAYS) console.log(`  ${w}: missed ${show(seen, (x) => x[w] === 0)}`);
  }
}
