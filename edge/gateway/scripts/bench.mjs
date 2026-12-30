// What the gateway adds to a batch (docs/edge/gateway.md §6, mark 6):
// `npm run bench`. In `wrangler dev`; nothing leaves the computer.

import { batch, Device } from "../test/device.mjs";
import { gateway as local } from "./local.mjs";

const MINUTE = 60_000;
const TURNS = 300;
const MOST = 5;

const dev = await local(8795);

async function post(path, body, headers = {}) {
  const from = performance.now();
  const response = await fetch(dev.base + path, { method: "POST", body, headers });
  const got = await response.bytes();
  const ms = performance.now() - from;
  if (!response.ok) throw new Error(`${path}: ${response.status} ${new TextDecoder().decode(got)}`);
  return { ms, got };
}

const at = (all, part) => all.toSorted((a, b) => a - b)[Math.floor(all.length * part)];

try {
  const headers = { Authorization: `Bearer ${dev.token}` };
  const device = await Device.make(Uint8Array.fromHex(dev.server));
  await dev.register(await device.registration("gateway", "apac"));
  const start = Math.floor(Date.now() / MINUTE) * MINUTE - 10 * 24 * 60 * MINUTE;

  let passed = true;
  console.log("| Batch | The door, ms | The gateway | It adds, median | |\n|---|---|---|---|---|");
  let row = 0;
  for (const rows of [5, 30]) {
    const [door, gateway] = [[], []];
    for (let turn = -20; turn < TURNS; turn += 1) {
      const values = Array.from({ length: 4 }, (_, c) => Array.from({ length: rows }, (_, i) => 2000 + 100 * c + ((row + i) % 17)));
      const sent = batch(start + row * MINUTE, MINUTE, values);
      row += rows;
      const direct = async () => (await post("/sites/door/batch?source=0", sent, headers)).ms;
      const through = async () => {
        device.publish("telemetry/env", sent);
        const request = await device.request();
        const { ms, got } = await post("/v1/link", request);
        await device.take(request, got);
        if (device.kept.length > 0) throw new Error("not acknowledged");
        return ms;
      };
      const order = turn % 2 === 0 ? [[door, direct], [gateway, through]] : [[gateway, through], [door, direct]];
      for (const [all, one] of order) {
        const ms = await one();
        if (turn >= 0) all.push(ms);
      }
    }
    const adds = at(gateway, 0.5) - at(door, 0.5);
    passed &&= adds <= MOST;
    const told = [door, gateway].map((all) => `${at(all, 0.5).toFixed(2)} (95th ${at(all, 0.95).toFixed(2)})`);
    console.log(`| ${rows * 4} readings | ${told.join(" | ")} | ${adds.toFixed(2)} | ${adds <= MOST ? "ok" : "NOT REACHED"} |`);
  }
  console.log(`\n${passed ? "PASSED" : "FAILED"}: at most ${MOST} ms`);
  if (!passed) process.exitCode = 1;
} finally {
  await dev.stop();
}
