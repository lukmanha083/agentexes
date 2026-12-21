// Puts the runtime on one Worker and checks it through the gateway
// (docs/engineering_setup.md §7): `npm run release -- NAME`.
//
// Needs CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID (the pipeline's
// secrets, or ~/.config/cloudflare/agentexes.env) and RUNTIME_TOKEN, which
// becomes the Worker's secret. The module must be built first (`npm run module`).
// After the deploy the shards of `deployment.json` are given their modules
// and opened (`scripts/bootstrap.mjs`). A failed step rolls the Worker back
// to the version before.

import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

// The most the module may weigh once compressed, as the Worker is sent.
// Measured at 199,774 bytes in December 2026.
const MAX_GZIP_BYTES = 250_000;

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..");
const name = process.argv[2];
const token = process.env.RUNTIME_TOKEN;

const fail = (message) => {
  console.error(message);
  process.exit(1);
};

if (!name || !/^[a-z0-9][a-z0-9-]*$/.test(name)) fail("usage: npm run release -- NAME");
if (!token) fail("RUNTIME_TOKEN is not set");
if (!process.env.CLOUDFLARE_API_TOKEN || !process.env.CLOUDFLARE_ACCOUNT_ID) {
  fail("CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID are not set");
}

const module = readFileSync(join(root, "src", "built", "ravm_cf.wasm"));
const gzip = gzipSync(module, { level: 9 }).length;
console.log(`module: ${module.length} bytes, ${gzip} compressed (at most ${MAX_GZIP_BYTES})`);
if (gzip > MAX_GZIP_BYTES) fail("the module is over the compressed bound");

const wrangler = (args, input) =>
  spawnSync("npx", ["wrangler", ...args], { cwd: root, encoding: "utf8", input, stdio: [input ? "pipe" : "inherit", "pipe", "inherit"] });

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
  const status = wrangler(["deployments", "status", "--name", name, "--json"]);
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
  const back = wrangler(["rollback", before, "--name", name, "--yes", "--message", why]);
  console.error(back.status === 0 ? `rolled back to ${before}` : "the roll back failed: look at the Worker by hand");
};

// A new address answers with a placeholder page until its first request is
// served, and for a while after that from some places: wait for the Worker's
// own answer, 401 without the token, five times in a row. Any other status,
// a 5xx from the platform included, starts the count again.
const ready = async (url) => {
  let row = 0;
  for (let tries = 0; tries < 60 && row < 5; tries++) {
    const answer = await fetch(url, { signal: AbortSignal.timeout(10_000) }).catch(() => undefined);
    row = answer?.status === 401 ? row + 1 : 0;
    await new Promise((resolve) => setTimeout(resolve, row > 0 ? 1000 : 3000));
  }
  return row >= 5;
};

const before = await serving();
const deployed = wrangler(["deploy", "--name", name]);
process.stdout.write(deployed.stdout ?? "");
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

const secret = wrangler(["secret", "put", "RUNTIME_TOKEN", "--name", name], token);
if (secret.status !== 0) {
  rollback("the runtime token could not be set", before);
  fail("the secret was not set");
}

if (!(await ready(url))) {
  rollback("the address did not answer", before);
  fail("the Worker did not answer");
}

// The deployment's modules and its shards, opened (`deployment.json`),
// then the check, which needs both.
const against = { cwd: root, stdio: "inherit", env: { ...process.env, RUNTIME_URL: url, RUNTIME_TOKEN: token } };
const bootstrap = spawnSync("node", ["scripts/bootstrap.mjs"], against);
if (bootstrap.status !== 0) {
  rollback("the bootstrap failed", before);
  fail("the bootstrap failed");
}

const check = spawnSync("node", ["scripts/gateway.mjs"], against);
if (check.status !== 0) {
  rollback("the gateway check failed", before);
  fail("the check failed");
}
console.log(`released ${name}`);
