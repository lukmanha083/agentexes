// The levels a build of the runtime runs at (contract 10 §6.2), asked of
// its module as a host asks it: `ravm_levels`, which needs no import and
// no opening. `node scripts/levels.mjs [FILE]` prints them with the
// build, the first bytes of the SHA-256 of the module.

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

/** The build of the module in `file`, and its oldest and newest level. */
export async function levelsOf(file) {
  const bytes = readFileSync(file);
  const module = await WebAssembly.compile(bytes);
  // No import is called by `ravm_levels`: each is given a function that
  // gives nothing.
  const imports = {};
  for (const { module: from, name } of WebAssembly.Module.imports(module)) (imports[from] ??= {})[name] = () => 0;
  const { exports } = await WebAssembly.instantiate(module, imports);
  const length = exports.ravm_levels();
  if (length !== 2) throw new Error(`the module did not say its levels: ${length}`);
  const [oldest, newest] = new Uint8Array(exports.memory.buffer, exports.ravm_output() >>> 0, length);
  // Each a byte: a level from 128 on would be two.
  if (oldest >= 0x80 || newest >= 0x80) throw new Error("the levels of the module are not read");
  return { build: createHash("sha256").update(bytes).digest("hex").slice(0, 16), oldest, newest };
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const file = process.argv[2] ?? join(dirname(fileURLToPath(import.meta.url)), "..", "src", "built", "ravm_cf.wasm");
  console.log(JSON.stringify(await levelsOf(file)));
}
