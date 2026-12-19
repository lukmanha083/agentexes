// Asks the deployed Worker for the same run again and again, and says
// what changed between the answers: what requests that are new see while
// something happens, a deploy for one.
//
//   LAB_URL=https://… LAB_TOKEN=… node scripts/repeat.mjs SECONDS EVERY_MS NAME [key=value …] [--save=AS]
//
// What it prints has the form of a result. Of the version of the Worker
// and of each thing a run measured, it holds every value with the time at
// which it was first answered so, from the first request. With --save=AS
// it is kept as results/AS.json.
import { writeFile } from "node:fs/promises";

const { LAB_URL, LAB_TOKEN } = process.env;
if (!LAB_URL || !LAB_TOKEN) {
  console.error("LAB_URL and LAB_TOKEN must be set: see docs/ravm/platform.md §3");
  process.exit(2);
}

const given = process.argv.slice(2);
const saving = given.find((word) => word.startsWith("--save="));
const [seconds, every, name, ...pairs] = given.filter((word) => word !== saving);
const as = saving?.slice("--save=".length);
if (!(Number(seconds) > 0) || !(Number(every) > 0) || !name || (saving && !/^[a-z0-9_-]+$/.test(as))) {
  console.error("repeat.mjs SECONDS EVERY_MS NAME [key=value …] [--save=AS]");
  process.exit(2);
}
const url = new URL(`/run/${name}`, LAB_URL);
const params = {};
for (const pair of pairs) {
  const at = pair.indexOf("=");
  if (at < 1) {
    console.error(`not key=value: ${pair}`);
    process.exit(2);
  }
  const key = pair.slice(0, at);
  const value = pair.slice(at + 1);
  url.searchParams.set(key, value);
  params[key] = value;
}

const began = Date.now();
const last = {};
const told = {};
let requests = 0;
let about = "";
let fact = null;
const note = (key, value, at) => {
  if (last[key] === value) return;
  last[key] = value;
  (told[key] ??= []).push(`${value} at ${at} ms`);
};
while (Date.now() - began < Number(seconds) * 1000) {
  const at = Date.now() - began;
  requests += 1;
  try {
    const response = await fetch(url, { method: "POST", headers: { Authorization: `Bearer ${LAB_TOKEN}` } });
    const result = await response.json();
    about = result.about ?? about;
    fact = result.fact ?? fact;
    note("the Worker", String(result.version ?? `no version, status ${response.status}`).slice(0, 8), at);
    if (result.error !== undefined) note("the run", `failed: ${result.error}`, at);
    for (const [key, value] of Object.entries(result.measured ?? {})) note(key, String(value), at);
  } catch (thrown) {
    note("the request", `failed: ${thrown.message}`, at);
  }
  await new Promise((resolve) => setTimeout(resolve, Number(every)));
}

const measured = { requests, every_ms: Number(every) };
for (const [key, changes] of Object.entries(told)) measured[key] = changes.join("; ");
const result = {
  experiment: name,
  fact,
  about,
  ran_at: new Date(began).toISOString(),
  params: { ...params, repeated_for_seconds: seconds },
  measured,
};
const text = `${JSON.stringify(result, null, 2)}\n`;
process.stdout.write(text);
if (saving) await writeFile(new URL(`../results/${as}.json`, import.meta.url), text);
