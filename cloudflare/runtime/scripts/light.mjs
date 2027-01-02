// Which parts of the remote suite a change does not call for
// (docs/engineering_setup.md §7): `git diff --name-only … | node
// scripts/light.mjs preview|staging [--since-passed] [--previewed]
// [--later=FILE]`
// prints the words for a release (`--without=PART,…`, `--sample=N`), or
// nothing when the whole suite is to run.
//
// A run of the suite writes some 570,000 rows in Durable Objects, of
// which the conformance run writes six of ten and the channels three
// (`platform.md` §32), and rows written are what a deployment is billed
// for first. So:
//   - a preview runs those two only for a change to what they hold, and
//     of the conformance run a sample of its cases: every case runs
//     through the same module in Wasmtime in CI, and staging runs all;
//   - a preview whose paths are those since the last commit of the pull
//     request that passed one (`--since-passed`) runs what that change
//     calls for, and no suite when it is nothing of the runtime;
//   - staging runs no suite for a merge that changed nothing of the
//     runtime, and for a merge whose tree a preview passed
//     (`--previewed`) the conformance run alone, which the preview had
//     a sample of;
//   - a pull request has two previews by itself (the job
//     `preview-limit` of the deploy workflow), so the preview that
//     passed may be that of an earlier commit: staging then runs beside
//     the conformance run what the paths since that commit (`--later=`,
//     a file of them) call for, as a preview of them would have.
import { readFileSync } from "node:fs";

/** How the module is built: the manifest of the workspace has its
 *  profile, and the toolchain and the configuration of Cargo their say. */
const BUILD = /^(Cargo\.(toml|lock)|rust-toolchain(\.toml)?|\.cargo\/.*)$/;

/** What the runtime on Cloudflare is made of: the paths of the deploy
 *  workflow, and how the module is built. */
const RUNTIME = [/^crates\/ravm-(cf|core|format|std|wasmtime)\//, /^crates\/ravm-host\/examples\//, BUILD, /^cloudflare\/runtime\//, /^\.github\/workflows\/deploy\.yml$/];

/** What both the conformance run and the channels go through: the
 *  crates, how the module is built, the object of a shard and its door,
 *  and how the Worker is made. Since staging does not run again what a
 *  preview passed, these lists alone say whether a part is run: a path
 *  a part goes through that is not here is run by neither. */
const SHARD = [
  /^crates\//,
  BUILD,
  /^cloudflare\/runtime\/src\/(shard|module|store|index)\.ts$/,
  // The door of the scripts, and what builds the module and puts the
  // Worker there.
  /^cloudflare\/runtime\/scripts\/(door|module|release|remote)\.mjs$/,
  /^cloudflare\/runtime\/(wrangler\.jsonc|package(-lock)?\.json|deployment\.json)$/,
  /^\.github\/workflows\/deploy\.yml$/,
];

/** What the conformance run holds: the runtime behind the boundary, the
 *  suites and the library, and how an object gives it its store. */
const CONFORMANCE = [...SHARD, /^cloudflare\/runtime\/src\/terms\.ts$/, /^cloudflare\/runtime\/scripts\/conformance\.mjs$/];

/** What the channels hold: the records and the shard, the calls of the
 *  boundary, and how the object carries a channel. */
const CHANNELS = [...SHARD, /^cloudflare\/runtime\/modules\/far\.rasm$/, /^cloudflare\/runtime\/scripts\/channels\.mjs$/];

/** The parts of the suite, in the order `remote.mjs` runs them. */
export const PARTS = ["conformance", "replay", "sim", "plans", "pump", "clients", "clients-lose", "clients-upgrade", "names", "place", "channels", "hosts", "releases", "follow", "keys", "quotas", "overload", "trace", "sandbox", "containers", "sandbox-real", "handover", "losses"];

/** The parts a word `--without=PART,…` names, or null for one that
 *  names none or one that is none. */
export function named(word) {
  const parts = word.slice("--without=".length).split(",");
  return parts.every((part) => part === "all" || PARTS.includes(part)) ? parts : null;
}

/** How many cases of the conformance run a preview runs. */
export const SAMPLE = 50;

/** The parts left out for the paths that changed; with `previewed`,
 *  for a merge whose tree a preview passed, or with `later`, the paths
 *  since, one of whose commits a preview passed. */
export function without(kind, changed, previewed = false, later = null) {
  if (later !== null && later.length > 0) {
    // What either calls for is run: the merge as one that was
    // previewed, and the paths since as a preview of them.
    const all = (parts) => (parts.includes("all") ? PARTS : parts);
    const since = all(without("preview", later));
    return all(without(kind, changed, previewed)).filter((part) => since.includes(part));
  }
  const touches = (patterns) => changed.some((path) => patterns.some((pattern) => pattern.test(path)));
  if (!touches(RUNTIME)) return ["all"];
  const conformance = touches(CONFORMANCE) ? [] : ["conformance"];
  if (kind === "preview") return [...conformance, ...(touches(CHANNELS) ? [] : ["channels"])];
  if (!previewed) return [];
  return conformance.length > 0 ? ["all"] : PARTS.filter((part) => part !== "conformance");
}

/** The words of a release for the paths that changed. `since`: the
 *  paths are those since a commit that passed, so none is no change. */
export function words(kind, changed, { since = false, previewed = false, later = null } = {}) {
  // No list is no knowledge of the change: the whole suite.
  if (changed.length === 0 && !since) return [];
  const every = without(kind, changed, previewed, later);
  const left = PARTS.every((part) => every.includes(part)) ? ["all"] : every;
  const sampled = kind === "preview" && !left.includes("all") && !left.includes("conformance");
  return [...(left.length > 0 ? [`--without=${left.join(",")}`] : []), ...(sampled ? [`--sample=${SAMPLE}`] : [])];
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const [kind, ...flags] = process.argv.slice(2);
  const lines = (text) => text.split("\n").filter((line) => line !== "");
  const file = flags.find((flag) => flag.startsWith("--later="))?.slice("--later=".length);
  if ((kind !== "preview" && kind !== "staging") || flags.some((flag) => flag !== "--since-passed" && flag !== "--previewed" && !flag.startsWith("--later="))) {
    console.error("usage: git diff --name-only … | node scripts/light.mjs preview|staging [--since-passed] [--previewed] [--later=FILE]");
    process.exit(2);
  }
  const later = file === undefined ? null : lines(readFileSync(file, "utf8"));
  console.log(words(kind, lines(readFileSync(0, "utf8")), { since: flags.includes("--since-passed"), previewed: flags.includes("--previewed"), later }).join(" "));
}
