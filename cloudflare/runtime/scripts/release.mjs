// Puts the runtime on one Worker and checks it through the gateway
// (docs/engineering_setup.md §7): `npm run release -- NAME`.
//
// Needs CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID (the pipeline's
// secrets, or ~/.config/cloudflare/agentexes.env) and RUNTIME_TOKEN, which
// becomes the Worker's secret. The module must be built first (`npm run module`).
// A failed check rolls the Worker back to the version before.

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

const module = readFileSync(join(root, "src", "built", "ravm_cf.wasm"));
const gzip = gzipSync(module, { level: 9 }).length;
console.log(`module: ${module.length} bytes, ${gzip} compressed (at most ${MAX_GZIP_BYTES})`);
if (gzip > MAX_GZIP_BYTES) fail("the module is over the compressed bound");

const wrangler = (args, input) =>
  spawnSync("npx", ["wrangler", ...args], { cwd: root, encoding: "utf8", input, stdio: [input ? "pipe" : "inherit", "pipe", "inherit"] });

const rollback = (why) => {
  const back = wrangler(["rollback", "--name", name, "--yes", "--message", why]);
  console.error(back.status === 0 ? "rolled back to the version before" : "the roll back failed: look at the Worker by hand");
};

const deployed = wrangler(["deploy", "--name", name]);
process.stdout.write(deployed.stdout ?? "");
if (deployed.status !== 0) fail("the deploy failed");
const url = /https:\/\/[^\s]+\.workers\.dev/.exec(deployed.stdout ?? "")?.[0];
if (!url) fail("the deploy printed no address");

const secret = wrangler(["secret", "put", "RUNTIME_TOKEN", "--name", name], token);
if (secret.status !== 0) {
  rollback("the runtime token could not be set");
  fail("the secret was not set");
}

const check = spawnSync("node", ["scripts/gateway.mjs"], {
  cwd: root,
  stdio: "inherit",
  env: { ...process.env, RUNTIME_URL: url, RUNTIME_TOKEN: token },
});
if (check.status !== 0) {
  rollback("the gateway check failed");
  fail("the check failed");
}
console.log(`released ${name}`);
