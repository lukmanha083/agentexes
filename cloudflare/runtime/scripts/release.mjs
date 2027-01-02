// Puts the runtime on one Worker and checks it through the gateway
// (docs/engineering_setup.md §7): `npm run release -- NAME [--suite [--without=PART,…] [--sample=N]]`.
// With --suite the remote suite is run against it too (`scripts/remote.mjs`).
// With --rehearsal, for a Worker whose name ends in `-rehearsal` and that
// is removed afterwards, the upgrade of the runtime is rehearsed on it
// (`scripts/upgrade.mjs`), which leaves its level raised.
//
// Needs CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID (the pipeline's
// secrets, or ~/.config/cloudflare/agentexes.env) and RUNTIME_TOKEN, which
// becomes the Worker's secret. The module must be built first (`npm run module`).
// Before the deploy the database of the Worker's registry is found by its
// name, or made, and the migrations of `migrations/` that it does not have
// are applied (specification §10.3). After the deploy `deployment.json` is
// written to the registry, and its shards are given their modules and
// opened (`scripts/bootstrap.mjs`). A failed step rolls the Worker back to
// the version before; the schema stays, which is why a migration only adds.
//
// A build that cannot run at the level of the deployment is not deployed
// (contract 10 §6.4): the module is asked for its levels and the registry
// for the level, before the deploy. That is the rollback that cannot be
// made. After the deploy the registry is told the build, from which the
// time runs until it may be kept (`POST /level`; docs/engineering_setup.md §7.2).

import { spawnSync } from "node:child_process";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { named } from "./light.mjs";
import { levelsOf } from "./levels.mjs";

// The most the module may weigh once compressed, as the Worker is sent.
// Measured at 199,774 bytes in December 2026, and at 249,832 with the
// host calls of M8 (contract 09), for which the bound was raised from
// 250,000; 258,582 with the calls of the boundary for them.
const MAX_GZIP_BYTES = 300_000;

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..");
const name = process.argv[2];
const suite = process.argv.slice(3).includes("--suite");
const rehearsal = process.argv.slice(3).includes("--rehearsal");
/** The parts of the suite that are left out, as `scripts/light.mjs` says them. */
const without = process.argv.slice(3).filter((word) => word.startsWith("--without="));
/** How many cases of the conformance run, if not all (`--sample=N`). */
const sample = process.argv.slice(3).filter((word) => /^--sample=[1-9][0-9]*$/.test(word));
const token = process.env.RUNTIME_TOKEN;

const fail = (message) => {
  console.error(message);
  process.exit(1);
};

if (!name || !/^[a-z0-9][a-z0-9-]*$/.test(name)) fail("usage: npm run release -- NAME [--suite [--without=PART,…] [--sample=N]]");
// Before anything is deployed: a word that names no part would have the
// whole suite run, or the release rolled back for it.
for (const word of without) if (named(word) === null) fail(`no such part of the suite: ${word}`);
if (process.argv.slice(3).some((word) => word.startsWith("--sample=") && !sample.includes(word))) fail("--sample=N, with N from 1");
if (rehearsal && !name.endsWith("-rehearsal")) fail("--rehearsal is for a Worker whose name ends in -rehearsal: its level stays raised");
if (!token) fail("RUNTIME_TOKEN is not set");
if (!process.env.CLOUDFLARE_API_TOKEN || !process.env.CLOUDFLARE_ACCOUNT_ID) {
  fail("CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID are not set");
}

const module = readFileSync(join(root, "src", "built", "ravm_cf.wasm"));
const gzip = gzipSync(module, { level: 9 }).length;
console.log(`module: ${module.length} bytes, ${gzip} compressed (at most ${MAX_GZIP_BYTES})`);
if (gzip > MAX_GZIP_BYTES) fail("the module is over the compressed bound");

// The configuration of this release: that of the repository, with the
// name of the Worker and the database of its registry. The file is not
// kept by git: the id of a database is not written into the repository.
const CONFIG = "wrangler.release.json";
const wrangler = (args, input) =>
  spawnSync("npx", ["wrangler", ...args], { cwd: root, encoding: "utf8", input, stdio: [input ? "pipe" : "inherit", "pipe", "inherit"] });

// A migration only adds (docs/engineering_setup.md §7): a roll back takes
// the Worker back and not the schema, so the Worker before must read what
// this release leaves. One that takes away is a release of its own, after
// no Worker that may serve reads what it takes, and says so in its first
// line (`-- takes away: …`).
for (const file of readdirSync(join(root, "migrations")).filter((file) => file.endsWith(".sql"))) {
  const sql = readFileSync(join(root, "migrations", file), "utf8");
  const statements = sql.replace(/--.*$/gm, "");
  if (/\b(DROP|RENAME|DELETE|UPDATE)\b/i.test(statements) && !sql.startsWith("-- takes away:")) {
    fail(`migrations/${file} takes something away, and does not say so`);
  }
}

// Read before anything is made: its comments are whole lines.
const config = JSON.parse(readFileSync(join(root, "wrangler.jsonc"), "utf8").replace(/^\s*\/\/.*$/gm, ""));
// The database of this Worker's registry: `ravm-registry` for the Worker
// `ravm-runtime`, and with the same ending for another (`-staging`,
// `-pr-N`). Found by its name, and made if there is none.
// A Worker of another name has a database no Worker `ravm-runtime…` has.
const ours = name === "ravm-runtime" || name.startsWith("ravm-runtime-");
const database = ours ? `ravm-registry${name.slice("ravm-runtime".length)}` : `registry-of-${name}`;
// The database behind the resources of kind `d1` (contract 09 §2.1): of
// this Worker alone in the same way, and empty until a program writes it.
const data = ours ? `ravm-data${name.slice("ravm-runtime".length)}` : `data-of-${name}`;
const databaseId = (database) => {
  const listed = wrangler(["d1", "list", "--json"]);
  if (listed.status !== 0) fail("the databases cannot be listed: nothing is deployed");
  try {
    // From the list on: wrangler may say something before it.
    return JSON.parse(listed.stdout.slice(listed.stdout.indexOf("["))).find((entry) => entry.name === database)?.uuid;
  } catch {
    return fail("the list of the databases is not read: nothing is deployed");
  }
};
const found = (database) => {
  let id = databaseId(database);
  if (id === undefined) {
    if (wrangler(["d1", "create", database]).status !== 0) fail(`the database ${database} was not made: nothing is deployed`);
    id = databaseId(database);
    if (id === undefined) fail(`the database ${database} is not found after it was made: nothing is deployed`);
    console.log(`made the database ${database}`);
  }
  return id;
};
const databases = { REGISTRY: database, DATA: data };
config.name = name;
config.d1_databases = config.d1_databases.map((bound) =>
  bound.binding in databases ? { ...bound, database_name: databases[bound.binding], database_id: found(databases[bound.binding]) } : bound,
);
// The Containers of this Worker, under names of its own: a preview is
// removed with them (`.github/workflows/deploy.yml`).
config.containers = (config.containers ?? []).map((container) => ({ ...container, name: `${name}-${container.class_name.toLowerCase()}` }));
writeFileSync(join(root, CONFIG), `${JSON.stringify(config, null, 2)}\n`);

// The migrations, before the Worker that needs them serves.
const migrated = wrangler(["d1", "migrations", "apply", database, "--remote", "--config", CONFIG]);
process.stdout.write(migrated.stdout ?? "");
if (migrated.status !== 0) fail("the migrations were not applied: nothing is deployed");

// The levels of the build against the level of the deployment, which a
// namespace without a row of it is at the first of.
const levels = await levelsOf(join(root, "src", "built", "ravm_cf.wasm"));
// And against the newest level of a build that was kept: it is not gone
// back from, whether the level was raised yet or not.
const asked = wrangler([
  "d1", "execute", database, "--remote", "--json", "--config", CONFIG, "--command",
  "SELECT (SELECT level FROM levels WHERE namespace = 'default') AS level, (SELECT MAX(newest) FROM builds WHERE namespace = 'default' AND kept_at IS NOT NULL) AS kept",
]);
let level, kept;
try {
  // From the first bracket: a tool may say something before its answer.
  const row = asked.status === 0 ? JSON.parse(asked.stdout.slice(asked.stdout.indexOf("[")))[0].results[0] : undefined;
  [level, kept] = row === undefined ? [] : [row.level ?? 1, row.kept ?? 1];
} catch {
  level = undefined;
}
if (!Number.isSafeInteger(level) || !Number.isSafeInteger(kept)) fail("the level of the deployment cannot be read: nothing is deployed");
console.log(`build ${levels.build}: levels ${levels.oldest} to ${levels.newest}; the deployment is at ${level}, and a build to ${kept} is kept`);
if (level < levels.oldest || level > levels.newest) fail("the build cannot run at the level of the deployment: nothing is deployed");
if (levels.newest < kept) fail("a build that runs to a later level is kept: nothing is deployed");

// The version that serves now, to go back to when a release fails. Only a
// Worker that does not exist yet has none (404 from the API); any other
// failure to read it stops the release before anything is deployed.
const serving = async () => {
  const script = await fetch(
    `https://api.cloudflare.com/client/v4/accounts/${process.env.CLOUDFLARE_ACCOUNT_ID}/workers/scripts/${name}`,
    { headers: { Authorization: `Bearer ${process.env.CLOUDFLARE_API_TOKEN}` }, signal: AbortSignal.timeout(10_000) },
  ).catch(() => undefined);
  if (script?.status === 404) return undefined;
  if (script?.status !== 200) fail("cannot read the Worker: nothing is deployed");
  const status = wrangler(["deployments", "status", "--name", name, "--json", "--config", CONFIG]);
  let version;
  try {
    version = JSON.parse(status.stdout).versions?.[0]?.version_id;
  } catch {
    version = undefined;
  }
  if (status.status !== 0 || !version) fail("the serving version cannot be read: nothing is deployed");
  return version;
};

const rollback = (why, before) => {
  if (!before) return console.error("a new Worker has no version before: nothing to roll back to");
  const back = wrangler(["rollback", before, "--name", name, "--yes", "--message", why, "--config", CONFIG]);
  console.error(back.status === 0 ? `rolled back to ${before}` : "the roll back failed: look at the Worker by hand");
};

// An address answers once the Worker serves it with its token: 401
// without the token, and 200 with it, which says the secret has reached
// the version that serves. A new address does so from some places and not
// from others for minutes after its first deploy (a placeholder page, 404
// with error 1042, 500): measured in December 2026, one request in ten
// still failed four minutes after the deploy. So a new Worker is waited
// for until it has answered thirty times in a row, a second apart, and one
// that served before five times. Any other status starts the count again;
// ten minutes at most for a new Worker, and three for one that served
// before.
//
// A Worker that has a version before is not always one that served: a
// first release that failed leaves one (the deploy made the Worker and
// then failed, or the bootstrap met the placeholder page). So an address
// that gives anything else once it has been asked is held to what a new
// one is, from then on.
const ready = async (url, fresh) => {
  const asked = async (headers) =>
    (await fetch(url, { headers, signal: AbortSignal.timeout(10_000) }).catch(() => undefined))?.status;
  let needed = fresh ? 30 : 5;
  let until = Date.now() + (fresh ? 600_000 : 180_000);
  let row = 0;
  while (row < needed && Date.now() < until) {
    const served = (await asked({})) === 401 && (await asked({ Authorization: `Bearer ${token}` })) === 200;
    if (!served && needed < 30) {
      needed = 30;
      until = Date.now() + 600_000;
    }
    row = served ? row + 1 : 0;
    await new Promise((resolve) => setTimeout(resolve, row > 0 ? 1000 : 3000));
  }
  return row >= needed;
};

// What the bootstrap and the checks assemble modules with is built before
// the Worker serves: a deployment from before the registry has no slot
// table until its bootstrap has written one, and is not to wait for a
// compiler meanwhile.
const built = spawnSync("cargo", ["build", "--quiet", "--locked", "--release", "-p", "ravm-wasmtime", "--example", "transcript"], { cwd: join(root, "..", ".."), stdio: "inherit" });
if (built.status !== 0) fail("the transcript was not built: nothing is deployed");

const before = await serving();
const deploy = () => {
  // The image of a Container is built here, which needs Docker, and
  // every instance is on the new one at once: nothing in one lasts.
  const deployed = wrangler(["deploy", "--name", name, "--config", CONFIG, "--containers-rollout=immediate"]);
  process.stdout.write(deployed.stdout ?? "");
  return deployed;
};
let deployed = deploy();
if (deployed.status !== 0 && before === undefined) {
  // The first deploy of a Worker can fail after the upload, at its
  // address ("This Worker does not exist on your account", code 10007,
  // seen in December 2026): the Worker is not everywhere yet. Once more,
  // after a while; there is still no version to go back to.
  console.error("the first deploy of a new Worker failed: once more in 15 seconds");
  await new Promise((resolve) => setTimeout(resolve, 15_000));
  deployed = deploy();
}
if (deployed.status !== 0) {
  // The upload may already serve 100% of traffic before a route or trigger
  // fails: go back to the version before in that case too.
  rollback("the deploy failed", before);
  fail("the deploy failed");
}
const url = /https:\/\/[^\s]+\.workers\.dev/.exec(deployed.stdout ?? "")?.[0];
if (!url) {
  rollback("the deploy printed no address", before);
  fail("the deploy printed no address");
}

const secret = wrangler(["secret", "put", "RUNTIME_TOKEN", "--name", name, "--config", CONFIG], token);
if (secret.status !== 0) {
  rollback("the runtime token could not be set", before);
  fail("the secret was not set");
}

if (!(await ready(url, before === undefined))) {
  rollback("the address did not answer", before);
  fail("the Worker did not answer");
}

// The registry is told the build: its versions have changed now.
const noted = await fetch(`${url}/level`, {
  method: "POST",
  headers: { Authorization: `Bearer ${token}`, "content-type": "application/json" },
  body: JSON.stringify(levels),
  signal: AbortSignal.timeout(20_000),
}).catch(() => undefined);
if (noted?.status !== 200) {
  rollback("the registry did not take the build", before);
  fail(`the registry did not take the build: ${noted?.status ?? "no answer"}`);
}

// The deployment's modules and its shards, opened (`deployment.json`),
// then the check, which needs both.
const against = { cwd: root, stdio: "inherit", env: { ...process.env, RUNTIME_URL: url, RUNTIME_TOKEN: token, RUNTIME_CONFIG: CONFIG } };
// A preview and staging take the slot table of the file as it is: their
// actors are the tests'. Production keeps the table it has when the file
// would move a slot, and the release fails: that is done by hand, when
// it is known that nobody holds a name of the slots that move
// (`npm run bootstrap -- --move-slots`).
// The shards of the file that are for a test are theirs too, and not
// production's.
const bootstrap = spawnSync("node", ["scripts/bootstrap.mjs", ...(suite ? ["--move-slots", "--test-shards"] : [])], against);
if (bootstrap.status !== 0) {
  rollback("the bootstrap failed", before);
  fail("the bootstrap failed");
}

const check = spawnSync("node", ["scripts/gateway.mjs"], against);
if (check.status !== 0) {
  rollback("the gateway check failed", before);
  fail("the check failed");
}

// The registry, as the bootstrap left it; and, for a release that asks
// for the suite, the gateway by a new slot table. Not for production: a
// slot that is moved takes every name of it to another shard meanwhile.
const registry = spawnSync("node", ["scripts/registry.mjs", ...(suite ? ["--move"] : [])], against);
if (registry.status !== 0) {
  rollback("the registry check failed", before);
  fail("the registry check failed");
}

// The remote suite, for a release that asks for it: it runs in shards
// of its own, which it clears, beside those of the deployment.
if (suite) {
  // With the name of the Worker, so that it is deployed anew in the
  // middle of the suite, as it is: the loss of a shard by a deploy.
  const remote = spawnSync("node", ["scripts/remote.mjs", ...without, ...sample], { ...against, env: { ...against.env, RUNTIME_WORKER: name } });
  if (remote.status !== 0) {
    rollback("the remote suite failed", before);
    fail("the remote suite failed");
  }
}
// The rehearsal of an upgrade, which deploys the Worker several times.
// Nothing is rolled back for it: the Worker is removed after it.
if (rehearsal) {
  const rehearsed = spawnSync("node", ["scripts/upgrade.mjs", "--save"], { ...against, env: { ...against.env, RUNTIME_WORKER: name } });
  if (rehearsed.status !== 0) fail("the rehearsal of the upgrade failed");
}
console.log(`released ${name}`);
