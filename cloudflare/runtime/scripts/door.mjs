// What the scripts of this folder share: the door of the Worker, the
// example of `ravm-wasmtime` that says what to do, and a result kept.
import { execFileSync } from "node:child_process";
import { writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const { RUNTIME_URL, RUNTIME_TOKEN } = process.env;
if (!RUNTIME_URL || !RUNTIME_TOKEN) {
  console.error("RUNTIME_URL and RUNTIME_TOKEN must be set: see docs/ravm/platform.md §12");
  process.exit(2);
}

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");

/** What `cargo run -p ravm-wasmtime --example transcript -- WORDS` prints. */
export function transcript(...words) {
  return JSON.parse(
    execFileSync(
      "cargo",
      ["run", "--quiet", "--locked", "--release", "-p", "ravm-wasmtime", "--example", "transcript", "--", ...words],
      { cwd: root, encoding: "utf8", maxBuffer: 256 << 20, stdio: ["ignore", "pipe", "inherit"] },
    ),
  );
}

/** One request to the door: the answer, or an error that says what it
 *  answered instead. `body` is bytes, or text that is JSON. */
export async function ask(path, body) {
  const response = await fetch(new URL(path, RUNTIME_URL), {
    method: path === "/" ? "GET" : "POST",
    headers: { Authorization: `Bearer ${RUNTIME_TOKEN}` },
    body,
  });
  const text = await response.text();
  if (!response.ok) throw new Error(`${path}: ${response.status} ${text}`);
  return JSON.parse(text);
}

export const bytes = (hex) => Uint8Array.from(hex.match(/../g) ?? [], (pair) => Number.parseInt(pair, 16));

/** A name for a shard of one run alone. */
export const shard = (of) => `/shard/${of}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;

/** `--save` or `--save=AS` among the words of the command: the name to
 *  keep a result under, or nothing. */
export function saving(words, otherwise) {
  const word = words.find((word) => word === "--save" || word.startsWith("--save="));
  if (word === undefined) return undefined;
  const as = word === "--save" ? otherwise : word.slice("--save=".length);
  if (!/^[a-z0-9_-]+$/.test(as)) {
    console.error("--save=AS: AS is lower-case letters, digits, - and _");
    process.exit(2);
  }
  return as;
}

/** Keeps `result` as results/AS.json, if there is a name. */
export async function keep(as, result) {
  if (as === undefined) return;
  await writeFile(new URL(`../results/${as}.json`, import.meta.url), `${JSON.stringify(result, null, 2)}\n`);
  console.error(`saved results/${as}.json`);
}

/** What every result begins with. */
export async function about() {
  const { compatibility_date, version } = await ask("/");
  return { ran_at: new Date().toISOString(), compatibility_date, version };
}
