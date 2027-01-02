// Builds the runtime as a Wasm module (`ravm-cf`, contract 07) and puts it
// where the Worker loads it from: `npm run module`. Needs the Rust
// toolchain of the repository with the target `wasm32-unknown-unknown`.
//
// `src/built/ravm_cf.wasm` is not kept in the repository.

// With `--rehearsal` the build has the level of the rehearsal (the
// feature `rehearsal` of `ravm-core`, contract 10 §6.5), which no
// release has; with `--out=DIR` it is put there and not where the
// Worker loads it from. `build.ts` beside the module says which build
// it is: the first bytes of its SHA-256.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const given = process.argv.slice(2);
const rehearsal = given.includes("--rehearsal");
const named = given.find((word) => word.startsWith("--out="));
const out = named ? resolve(named.slice("--out=".length)) : join(here, "..", "src", "built");
// The two builds do not share what Cargo made of the one for the other.
const target = join(root, "target", ...(rehearsal ? ["rehearsal"] : []));

execFileSync(
  "cargo",
  [
    "build",
    "--locked",
    "--profile",
    "wasm-release",
    "--target",
    "wasm32-unknown-unknown",
    // Named, so that what is copied below is what was built here, whatever
    // the environment says of where Cargo builds.
    "--target-dir",
    target,
    "-p",
    "ravm-cf",
    ...(rehearsal ? ["--features", "rehearsal"] : []),
  ],
  { cwd: root, stdio: "inherit" },
);

mkdirSync(out, { recursive: true });
const built = join(target, "wasm32-unknown-unknown", "wasm-release", "ravm_cf.wasm");
// Put in place whole: a Worker that is served from here reads no half
// of a module.
const put = (name, write) => {
  const part = join(out, `.${name}.part`);
  write(part);
  renameSync(part, join(out, name));
};
const build = createHash("sha256").update(readFileSync(built)).digest("hex").slice(0, 16);
put("build.ts", (part) => writeFileSync(part, `/** The build of the module beside this file: the first bytes of its\n *  SHA-256. Written by \`scripts/module.mjs\`. */\nexport const BUILD = "${build}";\n`));
put("ravm_cf.wasm", (part) => copyFileSync(built, part));
