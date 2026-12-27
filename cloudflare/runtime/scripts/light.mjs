// Which parts of the remote suite a change does not call for
// (docs/engineering_setup.md §7): `git diff --name-only … | node
// scripts/light.mjs preview|staging` prints the word for a release
// (`--without=PART,…`), or nothing when the whole suite is to run.
//
// A run of the suite writes some 570,000 rows in Durable Objects, of
// which the conformance run writes six of ten and the channels three
// (`platform.md` §32), and rows written are what a deployment is billed
// for first. So a preview runs those two only for a change to what they
// hold, and staging runs no suite for a merge that changed nothing of
// the runtime.
import { readFileSync } from "node:fs";

/** How the module is built: the manifest of the workspace has its
 *  profile, and the toolchain and the configuration of Cargo their say. */
const BUILD = /^(Cargo\.(toml|lock)|rust-toolchain(\.toml)?|\.cargo\/.*)$/;

/** What the runtime on Cloudflare is made of: the paths of the deploy
 *  workflow, and how the module is built. */
const RUNTIME = [/^crates\/ravm-(cf|core|format|std|wasmtime)\//, /^crates\/ravm-host\/examples\//, BUILD, /^cloudflare\/runtime\//, /^\.github\/workflows\/deploy\.yml$/];

/** What the conformance run holds: the runtime behind the boundary, the
 *  suites and the library, and how an object gives it its store. */
const CONFORMANCE = [
  /^crates\//,
  BUILD,
  /^cloudflare\/runtime\/src\/(module|store|terms)\.ts$/,
  /^cloudflare\/runtime\/scripts\/conformance\.mjs$/,
];

/** What the channels hold: the records and the shard, the calls of the
 *  boundary, and how the object carries a channel. */
const CHANNELS = [
  /^crates\/ravm-core\/src\/(channel|shard|store|pending)\.rs$/,
  /^crates\/ravm-cf\//,
  BUILD,
  /^cloudflare\/runtime\/src\/(shard|module|store)\.ts$/,
  /^cloudflare\/runtime\/modules\/far\.rasm$/,
  /^cloudflare\/runtime\/scripts\/channels\.mjs$/,
];

/** The parts of the suite, in the order `remote.mjs` runs them. */
export const PARTS = ["conformance", "replay", "sim", "plans", "pump", "clients", "clients-lose", "names", "place", "channels", "hosts", "releases", "keys", "sandbox", "containers", "sandbox-real", "handover", "losses"];

/** The parts a word `--without=PART,…` names, or null for one that
 *  names none or one that is none. */
export function named(word) {
  const parts = word.slice("--without=".length).split(",");
  return parts.every((part) => part === "all" || PARTS.includes(part)) ? parts : null;
}

/** The parts left out for the paths that changed. */
export function without(kind, changed) {
  const touches = (patterns) => changed.some((path) => patterns.some((pattern) => pattern.test(path)));
  if (kind === "staging") return touches(RUNTIME) ? [] : ["all"];
  return [...(touches(CONFORMANCE) ? [] : ["conformance"]), ...(touches(CHANNELS) ? [] : ["channels"])];
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const kind = process.argv[2];
  if (kind !== "preview" && kind !== "staging") {
    console.error("usage: git diff --name-only … | node scripts/light.mjs preview|staging");
    process.exit(2);
  }
  const changed = readFileSync(0, "utf8").split("\n").filter((line) => line !== "");
  // No list is no knowledge of the change: the whole suite.
  const left = changed.length === 0 ? [] : without(kind, changed);
  if (left.length > 0) console.log(`--without=${left.join(",")}`);
}
