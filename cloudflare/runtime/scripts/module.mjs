// Builds the runtime as a Wasm module (`ravm-cf`, contract 07) and puts it
// where the Worker loads it from: `npm run module`. Needs the Rust
// toolchain of the repository with the target `wasm32-unknown-unknown`.
//
// `src/built/ravm_cf.wasm` is not kept in the repository.

import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const out = join(here, "..", "src", "built");
const target = join(root, "target");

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
  ],
  { cwd: root, stdio: "inherit" },
);

mkdirSync(out, { recursive: true });
copyFileSync(
  join(target, "wasm32-unknown-unknown", "wasm-release", "ravm_cf.wasm"),
  join(out, "ravm_cf.wasm"),
);
