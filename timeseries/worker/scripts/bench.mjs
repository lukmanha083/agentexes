// Runs `bench/` in `wrangler dev` and holds it against the marks of
// timeseries/research.md §9: `npm run bench`. Nothing leaves the computer.

import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const MINUTE = 60_000;
const DAY = 1440 * MINUTE;
const START = 1_793_491_200_000;
const DAYS = 7;
const LOADS = {
  Device: { devices: 1, sensors: ["temperature", "humidity", "pressure", "co2", "light", "battery", "signal", "dew"], every: 10_000 },
  Site: { devices: 50, sensors: ["temperature", "humidity", "weight", "battery"], every: MINUTE },
};
/** Each length, and how often a request asks for its 100 ranges. */
const LENGTHS = [
  ["10 minutes", 10 * MINUTE, 20],
  ["1 hour", 60 * MINUTE, 10],
  ["1 day", DAY, 2],
  ["7 days", DAYS * DAY, 1],
];
const PLACES = 100;
const TURNS = 11;

const port = 8799;
const state = mkdtempSync(join(tmpdir(), "timeseries-bench-"));
const dev = spawn("npx", ["wrangler", "dev", "-c", "bench/wrangler.jsonc", "--port", port, "--persist-to", state, "--show-interactive-dev-session=false"], {
  cwd: join(import.meta.dirname, ".."),
  stdio: ["ignore", "pipe", "inherit"],
  detached: true,
});

async function ready() {
  for await (const text of dev.stdout) if (String(text).includes("Ready on")) return;
  throw new Error("wrangler dev ended");
}

async function call(name, call, ...args) {
  const response = await fetch(`http://localhost:${port}`, { method: "POST", body: JSON.stringify({ name, call, args }) });
  if (!response.ok) throw new Error(`${call}: ${await response.text()}`);
  return response.json();
}

const median = (all) => all.toSorted((a, b) => a - b)[all.length >> 1];

async function timed(...args) {
  const start = performance.now();
  await call(...args);
  return performance.now() - start;
}

async function run(name, load) {
  const total = await call(name, "begin", load);
  let count;
  let arrivals = 0;
  for (let day = 0; day < DAYS; day += 1) {
    count = await call(name, "day", day);
    arrivals += count.arrivals;
  }
  const fewer = count.rows / count.packed;
  console.log(`\n## ${name}: ${total} readings, ${arrivals} arrivals\n`);
  console.log(`rows written, as the object counts them: ${count.rows} and ${count.packed} packed, ${fewer.toFixed(1)} times fewer\n`);
  if (count.rows !== total) throw new Error("not every reading is a row");
  let passed = fewer >= 10;

  console.log("| Range | Where | Rows, µs | Packed | Packed / rows | |\n|---|---|---|---|---|---|");
  for (const [length, millis, times] of LENGTHS) {
    for (const where of ["random", "the end"]) {
      const last = START + DAYS * DAY - millis;
      const ranges = Array.from({ length: PLACES }, () => {
        const from = where === "random" ? START + Math.floor(Math.random() * (last - START)) : last;
        return [Math.floor(Math.random() * load.devices * load.sensors.length), from, from + millis - 1];
      });
      const wrong = await call(name, "check", ranges);
      if (wrong !== 0) throw new Error(`${wrong} wrong answers of ${length}`);
      const [empty, rows, packed] = [[], [], []];
      for (let turn = 0; turn < TURNS; turn += 1) {
        empty.push(await timed(name, "ask", true, ranges, 0));
        const order = turn % 2 === 0 ? [rows, packed] : [packed, rows];
        for (const layout of order) layout.push(await timed(name, "ask", layout === packed, ranges, times));
      }
      const [a, b] = [rows, packed].map((all) => ((median(all) - median(empty)) * 1000) / (PLACES * times));
      passed &&= b <= a;
      console.log(`| ${length} | ${where} | ${a.toFixed(1)} | ${b.toFixed(1)} | ${(b / a).toFixed(2)} | ${b <= a ? "ok" : "SLOWER"} |`);
    }
  }
  return passed;
}

try {
  await ready();
  let passed = true;
  for (const [name, load] of Object.entries(LOADS)) passed = (await run(name, load)) && passed;
  console.log(`\n${passed ? "PASSED" : "FAILED"}`);
  if (!passed) process.exitCode = 1;
} finally {
  rmSync(state, { recursive: true, force: true });
  try {
    process.kill(-dev.pid);
  } catch (error) {
    // It may have ended by itself.
    if (error.code !== "ESRCH") throw error;
  }
}
