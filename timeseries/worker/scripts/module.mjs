// Builds the database as a Wasm module (`timeseries-cf`) and puts it where
// the Worker loads it from: `npm run module`. `src/built/` is not kept in
// the repository.

import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dirname, "..", "..");
const out = join(import.meta.dirname, "..", "src", "built");
const target = join(root, "target");

const args = "build --locked --profile wasm-release --target wasm32-unknown-unknown -p timeseries-cf --target-dir";
execFileSync("cargo", [...args.split(" "), target], { cwd: root, stdio: "inherit" });

mkdirSync(out, { recursive: true });
copyFileSync(join(target, "wasm32-unknown-unknown", "wasm-release", "timeseries_cf.wasm"), join(out, "timeseries_cf.wasm"));
