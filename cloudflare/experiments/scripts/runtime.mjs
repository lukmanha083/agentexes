// Builds the runtime for `wasm32-unknown-unknown` and puts it where the
// Worker loads it from: `npm run runtime`. Needs the Rust toolchain of the
// repository with that target.
//
// `src/runtime/isolate.wasm` is the runtime (the example `isolate` of
// `ravm-std`), `fill.wasm` a program that takes memory until it is refused,
// and `built.json` says how large the runtime is, as it is and compressed.
// None of the three is kept in the repository.

import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { brotliCompressSync, constants, gzipSync } from "node:zlib";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const out = join(here, "..", "src", "runtime");
const target = join(root, "target");
const PROGRAMS = ["isolate", "fill"];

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
    "ravm-std",
    ...PROGRAMS.flatMap((name) => ["--example", name]),
  ],
  { cwd: root, stdio: "inherit" },
);

mkdirSync(out, { recursive: true });
for (const name of PROGRAMS) {
  copyFileSync(
    join(target, "wasm32-unknown-unknown", "wasm-release", "examples", `${name}.wasm`),
    join(out, `${name}.wasm`),
  );
}

const runtime = readFileSync(join(out, "isolate.wasm"));
const version = /^version = "(.+)"$/m.exec(readFileSync(join(root, "Cargo.toml"), "utf8"))?.[1];
const built = {
  version: version ?? "unknown",
  bytes: runtime.length,
  gzip_bytes: gzipSync(runtime, { level: 9 }).length,
  brotli_bytes: brotliCompressSync(runtime, {
    params: { [constants.BROTLI_PARAM_QUALITY]: constants.BROTLI_MAX_QUALITY },
  }).length,
};
writeFileSync(join(out, "built.json"), `${JSON.stringify(built, null, 2)}\n`);
console.log(built);
