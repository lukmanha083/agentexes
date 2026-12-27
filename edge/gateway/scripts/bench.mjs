// What the gateway adds to a batch (docs/edge/gateway.md §6, mark 6):
// `npm run bench`. In `wrangler dev`; nothing leaves the computer.

import { execFileSync, spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { batch, Device } from "../test/device.mjs";

const MINUTE = 60_000;
const TURNS = 300;
const MOST = 5;
const root = join(import.meta.dirname, "..");
const state = mkdtempSync(join(tmpdir(), "edge-gateway-"));
const token = randomBytes(32).toString("hex");
// Test 2 of RFC 8032 §7.1.
const seed = "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb";
const server = Uint8Array.fromHex("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c");
const base = "http://127.0.0.1:8795";
const config = ["-c", join("bench", "wrangler.jsonc"), "--persist-to", state];

async function post(path, body, headers = {}) {
  const from = performance.now();
  const response = await fetch(base + path, { method: "POST", body, headers });
  const got = await response.bytes();
  const ms = performance.now() - from;
  if (!response.ok) throw new Error(`${path}: ${response.status} ${new TextDecoder().decode(got)}`);
  return { ms, got };
}

const at = (all, part) => all.toSorted((a, b) => a - b)[Math.floor(all.length * part)];

let dev;
try {
  writeFileSync(join(state, "env"), `TOKEN=${token}\nSERVER_KEY=${seed}\n`);
  execFileSync("npx", ["wrangler", "d1", "migrations", "apply", "edge-devices", "--local", ...config], { cwd: root, stdio: "pipe" });
  dev = spawn("npx", ["wrangler", "dev", ...config, "--port", "8795", "--env-file", join(state, "env"), "--show-interactive-dev-session=false"], { cwd: root, stdio: ["ignore", "pipe", "inherit"], detached: true });
  let ready = false;
  for await (const text of dev.stdout) if ((ready = String(text).includes("Ready on"))) break;
  if (!ready) throw new Error("wrangler dev ended");

  const headers = { Authorization: `Bearer ${token}` };
  const device = await Device.make(server);
  await post("/v1/devices", JSON.stringify(await device.registration("gateway", "apac")), headers);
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
  rmSync(state, { recursive: true, force: true });
  try {
    if (dev) process.kill(-dev.pid);
  } catch (error) {
    // It may have ended by itself.
    if (error.code !== "ESRCH") throw error;
  }
}
