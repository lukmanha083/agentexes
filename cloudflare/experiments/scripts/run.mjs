// Runs one experiment of the deployed Worker and prints its result.
//
//   LAB_URL=https://… LAB_TOKEN=… npm run experiment -- NAME [key=value …] [--save[=AS]]
//
// With --save the result is also written to results/NAME.json, or to
// results/AS.json, which is kept in the repository (docs/ravm/platform.md
// §2). Without a NAME the experiments are listed.
import { writeFile } from "node:fs/promises";

const { LAB_URL, LAB_TOKEN } = process.env;
if (!LAB_URL || !LAB_TOKEN) {
  console.error("LAB_URL and LAB_TOKEN must be set: see docs/ravm/platform.md §3");
  process.exit(2);
}

const given = process.argv.slice(2);
const saving = given.find((word) => word === "--save" || word.startsWith("--save="));
const [name, ...pairs] = given.filter((word) => word !== saving);
const as = saving?.slice("--save=".length) || name;
if (saving && !/^[a-z0-9_-]+$/.test(as ?? "")) {
  console.error("--save=AS: AS is lower-case letters, digits, - and _");
  process.exit(2);
}

const url = new URL(name ? `/run/${name}` : "/", LAB_URL);
for (const pair of pairs) {
  const at = pair.indexOf("=");
  if (at < 1) {
    console.error(`not key=value: ${pair}`);
    process.exit(2);
  }
  url.searchParams.set(pair.slice(0, at), pair.slice(at + 1));
}

const response = await fetch(url, {
  method: name ? "POST" : "GET",
  headers: { Authorization: `Bearer ${LAB_TOKEN}` },
});
const text = await response.text();
process.stdout.write(text);
// A run the platform refused is kept too: its answer says what refused
// it. A request that was wrong (4xx) is not a result.
if (saving && name && ![400, 401, 404].includes(response.status)) {
  const file = new URL(`../results/${as}.json`, import.meta.url);
  await writeFile(file, text);
  console.error(`saved results/${as}.json`);
}
if (!response.ok) process.exit(1);
