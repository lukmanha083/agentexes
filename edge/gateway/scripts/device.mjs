// The link of the firmware (crates/edge-link) against this gateway, with
// what a network loses (docs/edge/device-link.md §6, marks 1 to 3):
// `npm run device`. In `wrangler dev`; nothing leaves the computer.

import { execFileSync, spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { batch } from "../test/device.mjs";
import { gateway } from "./local.mjs";

const TURNS = 400;
const STEP = 1000;
const root = join(import.meta.dirname, "../../..");

const cargo = ["build", "--quiet", "--locked", "--release", "-p", "edge-link", "--example", "device"];
execFileSync("cargo", cargo, { cwd: root, stdio: "inherit" });

const local = await gateway(8794);
let device;
try {
  const id = randomBytes(16).toString("hex");
  const program = join(root, "target/release/examples/device");
  device = spawn(program, [id, randomBytes(32).toString("hex"), local.server], { stdio: ["pipe", "pipe", "inherit"] });
  await once(device, "spawn");
  const lines = createInterface({ input: device.stdout })[Symbol.asyncIterator]();
  const heard = async () => (await lines.next()).value;
  const say = (line) => (device.stdin.write(`${line}\n`), heard());

  const site = "device";
  const { source } = await local.register({ id, public_key: await heard(), site, hint: "apac" });
  const post = async (request) => {
    const response = await fetch(`${local.base}/v1/link`, { method: "POST", body: Buffer.from(request, "hex") });
    if (!response.ok) throw new Error(`the gateway said ${response.status}`);
    return Buffer.from(await response.arrayBuffer()).toString("hex");
  };

  const begin = Date.now() - 86_400_000;
  let [row, clock, old] = [0, 0, "00"];
  /** Rows by their number: their value, and what became of them. */
  const rows = [];
  let waiting = [];
  const count = { lost: 0, answers: 0, changed: 0, restarts: 0, stops: 0, dropped: 0 };
  const below = (n) => Math.floor(Math.random() * n);

  for (let turn = 0; turn < TURNS; turn += 1) {
    for (let n = below(3); n > 0; n -= 1) {
      const values = Array.from({ length: 1 + below(30) }, (_, i) => 2000 + ((row + i) % 97));
      const said = await say(`publish telemetry/env ${batch(begin + row * STEP, STEP, [values]).toHex()}`);
      if (said === "Busy") break;
      if (said !== "ok") throw new Error(said);
      const mine = values.map((v) => ({ row: row++, v: v / 100, was: "waiting" }));
      rows.push(...mine);
      waiting.push(mine);
    }
    if (turn % 100 === 50) {
      count.stops += 1;
      await local.restart();
    }
    const request = await say("request");
    const what = turn === TURNS - 1 ? 9 : below(10);
    if (what === 0) count.lost += 1;
    else {
      const response = await post(request);
      const arrived = (all) => all.flat().forEach((one) => (one.was = "arrived"));
      arrived(waiting);
      if (what === 1) count.answers += 1;
      else if (what === 2 || what === 3) {
        const at = 2 * below(response.length / 2);
        const byte = (parseInt(response.slice(at, at + 2), 16) ^ (1 << below(8))).toString(16).padStart(2, "0");
        const said = await say(`answer ${what === 2 ? response.slice(0, at) + byte + response.slice(at + 2) : old}`);
        if (/^\d/.test(said)) throw new Error("a wrong answer was believed");
        count.changed += 1;
      } else {
        const [dropped, now] = (await say(`answer ${response}`)).split(" ").map(Number);
        if (dropped !== waiting.length || !(now > clock)) throw new Error(`${dropped} dropped at ${now}`);
        waiting.flat().forEach((one) => (one.was = "dropped"));
        [count.dropped, clock, waiting] = [count.dropped + dropped, now, []];
      }
      old = response;
    }
    if (below(12) === 0 && turn < TURNS - 1) {
      await say("restart");
      count.restarts += 1;
      waiting.flat().forEach((one) => one.was === "waiting" && (one.was = "gone"));
      waiting = [];
    }
  }

  const stored = new Map((await local.readings(site, source, 0, begin, begin + row * STEP)).map(([t, v]) => [(t - begin) / STEP, v]));
  const wrong = rows.filter((one) => (one.was === "gone" ? stored.has(one.row) : stored.get(one.row) !== one.v));
  const gone = rows.filter((one) => one.was === "gone").length;
  console.log(`${TURNS} syncs, ${rows.length} readings: ${count.lost} requests lost, ${count.answers} answers lost, ${count.changed} wrong answers, ${count.restarts} restarts, ${count.stops} stops of the gateway.`);
  console.log(`${count.dropped} batches acknowledged. ${stored.size} readings stored; ${gone} were in memory only at a restart.`);
  const passed = wrong.length === 0 && stored.size === rows.length - gone;
  console.log(passed ? "PASSED" : `FAILED: ${wrong.length} readings are not as they have to be`);
  if (!passed) process.exitCode = 1;
} finally {
  device?.kill();
  await local.stop();
}
