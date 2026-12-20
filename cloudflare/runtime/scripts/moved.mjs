// Has a shard compute for a long time in one event, slice after slice with
// room for other events between them, and asks its object
// for other things meanwhile, to see what the adapter does when its
// object is moved to another isolate and the write of the old one is
// refused (docs/ravm/platform.md §6.4, §12; specification §12.5).
//
//   RUNTIME_URL=… RUNTIME_TOKEN=… npm run moved -- [REDUCTIONS] [--save[=AS]]
//
// The shard runs an actor that never ends its turn, with a turn that may
// take REDUCTIONS (150,000,000 without one, some four seconds), and commits
// when the turn is ended at its ceiling. With --save the result is also
// written to results/moved.json, or to results/AS.json.
import { execFileSync } from "node:child_process";
import { writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const { RUNTIME_URL, RUNTIME_TOKEN } = process.env;
if (!RUNTIME_URL || !RUNTIME_TOKEN) {
  console.error("RUNTIME_URL and RUNTIME_TOKEN must be set: see docs/ravm/platform.md §12");
  process.exit(2);
}

const given = process.argv.slice(2);
const saving = given.find((word) => word === "--save" || word.startsWith("--save="));
const as = saving?.slice("--save=".length) || "moved";
const reductions = given.find((word) => /^[0-9]+$/.test(word)) ?? "150000000";
if (saving && !/^[a-z0-9_-]+$/.test(as)) {
  console.error("--save=AS: AS is lower-case letters, digits, - and _");
  process.exit(2);
}

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const steps = JSON.parse(
  execFileSync(
    "cargo",
    ["run", "--quiet", "--locked", "-p", "ravm-wasmtime", "--example", "transcript", "--", "spin", reductions],
    { cwd: root, encoding: "utf8", maxBuffer: 64 << 20, stdio: ["ignore", "pipe", "inherit"] },
  ),
);

async function ask(path, body) {
  const response = await fetch(new URL(path, RUNTIME_URL), {
    method: path === "/" ? "GET" : "POST",
    headers: { Authorization: `Bearer ${RUNTIME_TOKEN}` },
    body,
  });
  const text = await response.text();
  if (!response.ok) throw new Error(`${path}: ${response.status} ${text}`);
  return JSON.parse(text);
}

const bytes = (hex) => Uint8Array.from(hex.match(/../g) ?? [], (pair) => Number.parseInt(pair, 16));
const call = (shard, name, input = "") => ask(`${shard}/call/${name}`, bytes(input));

const about = await ask("/");
const shard = `/shard/moved-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
const result = {
  ran_at: new Date().toISOString(),
  compatibility_date: about.compatibility_date,
  version: about.version,
  reductions: Number(reductions),
};
try {
  for (const step of steps) {
    const answered = await call(shard, step.call, step.input);
    if (answered.result < 0) throw new Error(`${step.call} was refused: ${answered.result}`);
  }
  result.rows_before = (await ask(`${shard}/rows`)).sha256;

  // The slice that computes, and what the object answers meanwhile: an
  // instance that knows of no shard is another memory.
  const began = Date.now();
  let running = true;
  let ended_ms = Infinity;
  const run = ask(`${shard}/rest`).finally(() => {
    running = false;
    ended_ms = Date.now() - began;
  });
  // Handled at once, and thrown again where it is awaited below.
  run.catch(() => {});
  const others = [];
  while (running) {
    await new Promise((done) => setTimeout(done, 250));
    if (!running) break;
    const asked = Date.now() - began;
    const status = await call(shard, "status");
    others.push({ asked_ms: asked, answered_ms: Date.now() - began, result: status.result });
  }
  const ran = await run;
  result.run_ms = ended_ms;
  result.run = ran;
  // −2 is `bad_state`: an instance that was not activated answered.
  // Only what was answered while the slices ran is counted: afterwards the
  // instance has been dropped, and what answers knows of no shard either.
  const meanwhile = others.filter((other) => other.answered_ms < ended_ms);
  result.others = meanwhile.length;
  result.first_other_memory_ms = meanwhile.find((other) => other.result === -2)?.asked_ms ?? null;
  result.others_answered_by_the_shard = meanwhile.filter((other) => other.result >= 0).length;

  // What is there afterwards, and that the next instance recovers.
  result.rows_after = (await ask(`${shard}/rows`)).sha256;
  result.status_after = (await call(shard, "status")).result;
  for (const step of steps.slice(0, 2)) result[`${step.call}_again`] = (await call(shard, step.call, step.input)).output;
  result.status_recovered = (await call(shard, "status")).output;
} finally {
  await ask(`${shard}/clear`);
}

console.log(JSON.stringify(result, null, 2));
if (saving) {
  await writeFile(new URL(`../results/${as}.json`, import.meta.url), `${JSON.stringify(result, null, 2)}\n`);
  console.error(`saved results/${as}.json`);
}
