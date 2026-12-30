// The gateway beside the time series in `wrangler dev`, for the scripts.

import { execFileSync, spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const root = join(import.meta.dirname, "..");
// Test 2 of RFC 8032 §7.1.
const SEED = "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb";
const SERVER = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";

/** Starts it on `port`. */
export async function gateway(port) {
  const base = `http://127.0.0.1:${port}`;
  const state = mkdtempSync(join(tmpdir(), "edge-gateway-"));
  const token = randomBytes(32).toString("hex");
  const env = join(state, "env");
  const config = ["-c", join("bench", "wrangler.jsonc"), "--persist-to", state];
  let dev;

  const kill = async () => {
    if (!dev) return;
    const ended = dev.exitCode === null ? new Promise((done) => dev.once("exit", done)) : null;
    try {
      process.kill(-dev.pid);
      await ended;
    } catch (error) {
      // It may have ended by itself.
      if (error.code !== "ESRCH") throw error;
    }
    dev = undefined;
  };
  const start = async () => {
    dev = spawn("npx", ["wrangler", "dev", ...config, "--port", String(port), "--env-file", env, "--show-interactive-dev-session=false"], { cwd: root, stdio: ["ignore", "pipe", "inherit"], detached: true });
    await new Promise((ready, ended) => {
      dev.stdout.on("data", (text) => String(text).includes("Ready on") && ready());
      dev.once("exit", () => ended(new Error("wrangler dev ended")));
    });
  };
  const stop = async () => {
    await kill();
    rmSync(state, { recursive: true, force: true });
  };
  const ask = async (path, init) => {
    const response = await fetch(base + path, { ...init, headers: { Authorization: `Bearer ${token}` } });
    if (!response.ok) throw new Error(`${path}: ${response.status} ${await response.text()}`);
    return response.json();
  };

  try {
    writeFileSync(env, `TOKEN=${token}\nSERVER_KEY=${SEED}\n`);
    execFileSync("npx", ["wrangler", "d1", "migrations", "apply", "edge-devices", "--local", ...config], { cwd: root, stdio: "pipe" });
    await start();
  } catch (error) {
    await stop();
    throw error;
  }
  return {
    base,
    token,
    server: SERVER,
    stop,
    restart: async () => (await kill(), await start()),
    register: (device) => ask("/v1/devices", { method: "POST", body: JSON.stringify(device) }),
    /** Every reading of a channel, from `from` to `to`. */
    readings: async (site, source, channel, from, to) => {
      const all = [];
      for (let at = from; ; at = all.at(-1)[0] + 1) {
        const { readings, more } = await ask(`/sites/${site}/readings?source=${source}&channel=${channel}&from=${at}&to=${to}`);
        all.push(...readings);
        if (!more) return all;
      }
    },
  };
}
