// Deploys `bench/cloud/`, measures it and deletes it, as told in
// timeseries/research.md §11: `npm run bench:cloud`. With `--local` it runs
// in `wrangler dev`, to try the script. The address is not printed.

import { execFileSync, spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const DEVICES = 50;
const CHANNELS = 4;
const DAYS = 7;
const TURNS = 100;
const NAME = "timeseries-measure";
const SITES = { near: undefined, far: "weur" };

const local = process.argv.includes("--local");
const root = join(import.meta.dirname, "..");
const config = join(root, "bench", "cloud", "wrangler.jsonc");
const scratch = mkdtempSync(join(tmpdir(), "timeseries-cloud-"));
const token = randomBytes(32).toString("hex");
const wrangler = (args, options = {}) => execFileSync("npx", ["wrangler", ...args], { cwd: root, encoding: "utf8", stdio: ["pipe", "pipe", "pipe"], ...options });

let base;
let dev;
let deployed = false;

async function start() {
  if (local) {
    writeFileSync(join(scratch, "env"), `TOKEN=${token}\n`);
    dev = spawn("npx", ["wrangler", "dev", "-c", config, "--port", "8798", "--persist-to", scratch, "--env-file", join(scratch, "env"), "--show-interactive-dev-session=false"], { cwd: root, stdio: ["ignore", "pipe", "inherit"], detached: true });
    base = "http://127.0.0.1:8798";
    for await (const text of dev.stdout) if (String(text).includes("Ready on")) return;
    throw new Error("wrangler dev ended");
  }
  // One of this name that is there already is not to be replaced and deleted.
  let there = true;
  try {
    wrangler(["deployments", "list", "-c", config]);
  } catch (error) {
    if (!/10007|does not exist/.test(`${error.stdout}${error.stderr}`)) throw error;
    there = false;
  }
  if (there) throw new Error(`there is a Worker ${NAME} already`);
  // Also if it fails half way.
  deployed = true;
  const said = wrangler(["deploy", "-c", config]);
  base = /https:\/\/\S+\.workers\.dev/.exec(said)?.[0];
  if (!base) throw new Error("no address in what the deployment said");
  wrangler(["secret", "put", "TOKEN", "-c", config], { input: token });
  // Until the address and the secret are everywhere.
  for (let good = 0, tries = 0; good < 10; tries += 1) {
    if (tries > 120) throw new Error("the Worker does not answer");
    const ok = await fetch(`${base}/measure`, { method: "POST", headers, body: "{}" }).then((r) => r.text().then(() => r.ok), () => false);
    good = ok ? good + 1 : 0;
    if (!ok) await new Promise((done) => setTimeout(done, 1000));
  }
}

const headers = { Authorization: `Bearer ${token}` };

async function ask(path, body, method = body === undefined ? "GET" : "POST") {
  const from = performance.now();
  const response = await fetch(base + path, { method, headers, body });
  const text = await response.text();
  const ms = performance.now() - from;
  if (!response.ok) throw new Error(`${path.split("?")[0]}: ${response.status} ${text.slice(0, 200)}`);
  return { ms, got: JSON.parse(text) };
}

const measure = async (site, calls) => (await ask("/measure", JSON.stringify({ name: site, hint: SITES[site], calls }))).got;

/** What the encoder of a device does, for whole numbers and short texts. */
function cbor(value) {
  const head = (major, n) => {
    if (n < 24) return Buffer.of((major << 5) | n);
    const [info, bytes] = n < 256 ? [24, 1] : n < 65536 ? [25, 2] : n < 2 ** 32 ? [26, 4] : [27, 8];
    const out = Buffer.alloc(1 + bytes);
    out[0] = (major << 5) | info;
    if (bytes === 8) out.writeBigUInt64BE(BigInt(n), 1);
    else out.writeUIntBE(n, 1, bytes);
    return out;
  };
  if (typeof value === "number") return value >= 0 ? head(0, value) : head(1, -1 - value);
  if (typeof value === "string") return Buffer.concat([head(3, value.length), Buffer.from(value)]);
  if (Array.isArray(value)) return Buffer.concat([head(4, value.length), ...value.map(cbor)]);
  const entries = Object.entries(value).map(([k, v]) => [cbor(k), cbor(v)]);
  entries.sort(([a], [b]) => Buffer.compare(a, b));
  return Buffer.concat([head(5, entries.length), ...entries.flat()]);
}

/** Made-up readings: whole hundredths, by device, channel and minute. */
const value = (device, channel, minute) => 2000 + 100 * channel + device + Math.round(300 * Math.sin((minute / 1440) * 2 * Math.PI)) + ((minute * 7919) % 11);

const now = Math.floor(Date.now() / MINUTE) * MINUTE;
const begin = now - DAYS * DAY;
/** The last hour is sent while it is measured, 5 minutes at a time. */
const live = DAYS * 1440 - 60;

function batch(device, minute, rows) {
  const s = Array.from({ length: CHANNELS }, (_, c) => {
    const all = Array.from({ length: rows }, (_, i) => value(device, c, minute + i));
    return { c, e: 2, d: all.map((v, i) => (i === 0 ? v : v - all[i - 1])) };
  });
  return cbor({ v: 1, t: begin + minute * MINUTE, n: rows, dt: MINUTE, s });
}

const sorted = (all) => all.toSorted((a, b) => a - b);
const median = (all) => sorted(all)[all.length >> 1];
const late = (all) => sorted(all)[Math.floor(all.length * 0.95)];
const mean = (all) => all.reduce((a, b) => a + b, 0) / all.length;
const below = (n) => Math.floor(Math.random() * n);

const passes = [];
const mark = (what, value, most) => passes.push([what, value, most, value <= most]);

async function run() {
  const { colo } = (await ask("/measure", "{}")).got;
  const places = {};
  for (const site of Object.keys(SITES)) places[site] = (await measure(site, [{ call: "where" }])).got[0];
  console.log(`The Worker answers in ${colo}. The objects: near in ${places.near}, far (hint ${SITES.far}) in ${places.far}.\n`);

  for (const site of Object.keys(SITES)) {
    for (let device = 0; device < DEVICES; device += 10) {
      await Promise.all(Array.from({ length: 10 }, async (_, i) => {
        for (let minute = 0; minute < live; minute += 1440) {
          const rows = Math.min(1440, live - minute);
          const { got } = await ask(`/sites/${site}/batch?source=${device + i}`, batch(device + i, minute, rows));
          if (got.kept !== rows * CHANNELS) throw new Error(JSON.stringify(got));
        }
      }));
    }
  }
  console.log(`${DEVICES * CHANNELS * live} readings in each object.\n`);

  // Each batch of the last hour is sent once: 12 for a device.
  const sent = { near: 0, far: 0 };
  const next = (site) => {
    const n = sent[site]++;
    if (n >= DEVICES * 12) throw new Error("no batch is left");
    return [n % DEVICES, batch(n % DEVICES, live + 5 * Math.floor(n / DEVICES), 5)];
  };
  const place = (length, end) => {
    const minutes = length / MINUTE;
    const first = end ? live - minutes : below(live - minutes);
    return [below(DEVICES), below(CHANNELS), begin + first * MINUTE, begin + (first + minutes) * MINUTE - 1];
  };

  const readings = ([source, channel, from, to], got) => {
    const first = (from - begin) / MINUTE;
    const right = got.readings?.length === (to + 1 - from) / MINUTE && got.readings.every(([t, v], i) => t === from + i * MINUTE && v === value(source, channel, first + i) / 100);
    if (!right) throw new Error(`a wrong answer: ${JSON.stringify(got).slice(0, 200)}`);
  };
  const kept = (got) => {
    if (got.kept !== 20) throw new Error(JSON.stringify(got));
  };
  /** The hours that begin in the 6 days, of channel 0. */
  const hours = (source, got) => {
    const first = Math.ceil(begin / HOUR) * HOUR;
    const right = got.length === 144 && got.every(({ t, count, min, max, sum }, i) => {
      const all = Array.from({ length: 60 }, (_, m) => value(source, 0, (t - begin) / MINUTE + m) / 100);
      return t === first + i * HOUR && count === 60 && min === Math.min(...all) && max === Math.max(...all) && Math.abs(sum - 60 * mean(all)) < 1e-6;
    });
    if (!right) throw new Error(`a wrong answer: ${JSON.stringify(got).slice(0, 200)}`);
  };

  // From here.
  const doors = {
    "nothing: the Worker alone": () => ask("/measure", "{}"),
  };
  for (const site of Object.keys(SITES)) {
    const read = (length) => async () => {
      const [source, channel, from, to] = place(length);
      const asked = await ask(`/sites/${site}/readings?source=${source}&channel=${channel}&from=${from}&to=${to}`);
      readings([source, channel, from, to], asked.got);
      return asked;
    };
    doors[`${site}: 10 minutes`] = read(10 * MINUTE);
    doors[`${site}: 1 hour`] = read(HOUR);
    doors[`${site}: 1 day`] = read(DAY);
    doors[`${site}: 6 days by hour`] = async () => {
      const source = below(DEVICES);
      const asked = await ask(`/sites/${site}/summaries?source=${source}&channel=0&step=hour&from=${begin}&to=${begin + 6 * DAY - 1}`);
      hours(source, asked.got.summaries);
      return asked;
    };
    doors[`${site}: write 20 readings`] = async () => {
      const [source, bytes] = next(site);
      const asked = await ask(`/sites/${site}/batch?source=${source}`, bytes);
      kept(asked.got);
      return asked;
    };
  }
  const took = Object.fromEntries(Object.keys(doors).map((what) => [what, []]));
  for (let turn = -5; turn < TURNS; turn += 1) {
    for (const [what, door] of Object.entries(doors)) {
      const { ms } = await door();
      if (turn >= 0) took[what].push(ms);
    }
  }
  console.log(`From this computer, ${TURNS} times each, in turns, over a connection that is open:\n\n| | Median, ms | 95th |\n|---|---|---|`);
  for (const [what, all] of Object.entries(took)) console.log(`| ${what} | ${median(all).toFixed(1)} | ${late(all).toFixed(1)} |`);

  // From the Worker.
  console.log(`\nFrom the Worker to the object, ${TURNS} calls each, one after the other:\n\n| | Mean, ms | Median | 95th |\n|---|---|---|---|`);
  const inside = {};
  for (const site of Object.keys(SITES)) {
    const reads = (length) => () => ({ call: "read", args: place(length) });
    const kinds = {
      nothing: () => ({ call: "nothing" }),
      "10 minutes": reads(10 * MINUTE),
      "1 hour": reads(HOUR),
      "1 day": reads(DAY),
      "write 20 readings": () => {
        const [source, bytes] = next(site);
        return { call: "batch", source, hex: bytes.toString("hex") };
      },
    };
    for (const [what, kind] of Object.entries(kinds)) {
      const all = [];
      for (let part = 0; part < 4; part += 1) {
        const calls = Array.from({ length: TURNS / 4 }, kind);
        const { took, got } = await measure(site, calls);
        for (const [i, { call, args }] of calls.entries()) {
          if (call === "read") readings(args, got[i]);
          else if (call === "batch") kept(got[i]);
          else if (typeof got[i] === "string") throw new Error(got[i]);
        }
        all.push(...took);
      }
      inside[`${site}: ${what}`] = all;
      console.log(`| ${site}: ${what} | ${mean(all).toFixed(1)} | ${median(all)} | ${late(all)} |`);
    }
    const again = [];
    for (let i = 0; i < 20; i += 1) {
      const args = place(HOUR, true);
      const { took, got } = await measure(site, [{ call: "end" }, { call: "read", args }]);
      readings(args, got[1]);
      again.push(took[1]);
    }
    inside[`${site}: 1 hour, its memory lost`] = again;
    console.log(`| ${site}: 1 hour, its memory lost (20) | ${mean(again).toFixed(1)} | ${median(again)} | ${late(again)} |`);
  }

  mark("from the Worker, near: 1 hour, mean", mean(inside["near: 1 hour"]), 10);
  mark("from the Worker, near: 1 day, mean", mean(inside["near: 1 day"]), 15);
  mark("from the Worker, near: write, mean", mean(inside["near: write 20 readings"]), 20);
  mark("from here, near: 1 hour, median", median(took["near: 1 hour"]), 100);
  mark("from here, near: write, median", median(took["near: write 20 readings"]), 100);
  console.log("\n| Mark | ms | At most | |\n|---|---|---|---|");
  for (const [what, ms, most, ok] of passes) console.log(`| ${what} | ${ms.toFixed(1)} | ${most} | ${ok ? "ok" : "NOT REACHED"} |`);
  const passed = passes.every(([, , , ok]) => ok);
  console.log(`\n${passed ? "PASSED" : "FAILED"}`);
  if (!passed) process.exitCode = 1;
}

/** It may have ended by itself. */
function stop({ pid }) {
  try {
    process.kill(-pid);
  } catch (error) {
    if (error.code !== "ESRCH") throw error;
  }
}

function clean() {
  if (deployed) {
    deployed = false;
    try {
      wrangler(["delete", "-c", config, "--force"]);
      console.log(`\n${NAME} is deleted.`);
    } catch (error) {
      process.exitCode = 1;
      console.error(`\n${NAME} MAY STILL BE THERE: delete it by hand. ${error.stderr}`);
    }
  }
  rmSync(scratch, { recursive: true, force: true });
  if (dev) stop(dev);
  dev = undefined;
}

for (const signal of ["SIGINT", "SIGTERM"]) {
  process.on(signal, () => {
    clean();
    process.exit(1);
  });
}

try {
  await start();
  await run();
} finally {
  clean();
}
