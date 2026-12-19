// Finds what a Worker's bundle may weigh on the account `wrangler` is
// logged in to: `node scripts/bundle.mjs [MIB …]`. For each size it
// uploads a Worker of its own, `ravm-bundle-probe`, that holds so many
// mebibytes of bytes that cannot be compressed, and says whether the
// upload was taken. The Worker has no address and is deleted at the end.
//
// This is the one fact that cannot be asked of the experiments Worker:
// what it prints has the form of a result all the same, and `--save`
// keeps it as `results/bundle.json`.

import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const NAME = "ravm-bundle-probe";
const MIB = 1024 * 1024;
const save = process.argv.includes("--save");
const sizes = process.argv.slice(2).filter((given) => given !== "--save").map(Number);
if (sizes.length === 0) sizes.push(2.5, 3.5, 9.5, 10.5);

const dir = mkdtempSync(join(tmpdir(), "ravm-bundle-"));
writeFileSync(join(dir, "index.js"), 'import pad from "./pad.bin";\nexport default { fetch: () => new Response(String(pad.byteLength)) };\n');
writeFileSync(
  join(dir, "wrangler.jsonc"),
  JSON.stringify({
    name: NAME,
    main: "index.js",
    compatibility_date: "2026-12-01",
    workers_dev: false,
    preview_urls: false,
    rules: [{ type: "Data", globs: ["**/*.bin"], fallthrough: false }],
  }),
);
const wrangler = (...args) =>
  execFileSync("npx", ["wrangler", ...args, "--config", join(dir, "wrangler.jsonc")], {
    cwd: join(here, ".."),
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  });

const measured = {};
let uploaded = false;
try {
  for (const mib of sizes) {
    writeFileSync(join(dir, "pad.bin"), randomBytes(Math.round(mib * MIB)));
    try {
      const said = wrangler("deploy");
      uploaded = true;
      measured[`${mib} MiB`] = `taken (${/Total Upload: .*/.exec(said)?.[0] ?? "no size said"})`;
    } catch (failed) {
      // What the failure says, from its first line to the first that is
      // empty, without the colours of a terminal.
      const said = `${failed.stdout ?? ""}${failed.stderr ?? ""}`.replace(/\u001b\[[0-9;]*m/g, "");
      const why = /\[ERROR\]\s*([^]*?)(?:\n[ \t]*\n|$)/.exec(said)?.[1] ?? "with no reason found";
      // An address in it may name the account, which is not to be kept.
      const reason = why.replace(/[0-9a-f]{32}/g, "…").replace(/\s+/g, " ").trim();
      // Only a failure that speaks of size says something of the limit:
      // any other is an upload that was not tried.
      if (/size limit/i.test(reason)) {
        measured[`${mib} MiB`] = `refused: ${reason}`;
      } else {
        measured[`${mib} MiB`] = `not tried: ${reason}`;
        process.exitCode = 1;
      }
    }
  }
} finally {
  // What was found is printed whether or not the Worker could be deleted.
  try {
    if (uploaded) wrangler("delete", "--name", NAME, "--force");
  } catch {
    measured.not_deleted = `the Worker ${NAME} is still there: npx wrangler delete --name ${NAME}`;
    process.exitCode = 1;
  }
  rmSync(dir, { recursive: true, force: true });
}

const result = {
  experiment: "bundle",
  fact: 2,
  about: "What the bundle of a Worker may weigh: uploads of bytes that cannot be compressed",
  ran_at: new Date().toISOString(),
  params: { sizes: sizes.join(" ") },
  measured,
};
const text = `${JSON.stringify(result, null, 2)}\n`;
process.stdout.write(text);
if (save) writeFileSync(join(here, "..", "results", "bundle.json"), text);
