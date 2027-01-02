// The upgrade of the runtime, rehearsed (contract 10 §6; issue #282): a
// build with a level after the newest that is released is deployed under
// the clients of `scripts/clients.mjs`, rolled back before it is kept,
// deployed again, kept, and the level of the deployment raised, with the
// objects of the shards ended in the middle of every step.
//
// The build is that of the feature `rehearsal` of `ravm-core`, whose
// level 2 writes the number of a format and of a batch and nothing else
// new: no release has it. A deployment that was raised to it stays
// there, so this is never run against one that is to be kept:
//
// - Without RUNTIME_WORKER it starts a Worker of its own under
//   `wrangler dev`, on a port and over a state of its own
//   (`.wrangler/rehearsal`, deleted first), and a deploy is the module
//   put where that Worker is served from, which loads it anew.
// - With RUNTIME_WORKER, RUNTIME_CONFIG, RUNTIME_URL and RUNTIME_TOKEN
//   (as a release gives them) a deploy is one of that Worker, whose name
//   must end in `-rehearsal`: a Worker that is made for this and removed
//   after it.
//
// What must hold:
//
// - under every step the clients hold what they hold without it: no
//   total that was answered is lost;
// - a build that is deployed and not kept stores and sends nothing of
//   its new level: the build before opens every shard after it;
// - the registry refuses to keep a build before its time, to raise the
//   level before a build is kept, to raise it by more than one, to lower
//   it, and the build before once a build is kept;
// - after the level is raised the shards that run are opened at it.
//
//   npm run upgrade -- [SEED] [--wait=MS] [--save[=AS]]
//
// `--wait` is how long after a deploy an object of the build before may
// run: 4 s under `wrangler dev`, where a deploy replaces every object at
// once, and the 15 minutes of the contract otherwise.
import { spawn, spawnSync } from "node:child_process";
import { copyFileSync, existsSync, readFileSync, renameSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";

import { levelsOf } from "./levels.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..");
const given = process.argv.slice(2);
const worker = process.env.RUNTIME_WORKER;
const local = !worker;
const PORT = 8799;
const STATE = join(".wrangler", "rehearsal");
let seed = Number(given.find((word) => /^[0-9]+$/.test(word)) ?? Date.now() % 1_000_000);
const waitWord = given.find((word) => /^--wait=[0-9]+$/.test(word));
const WAIT = waitWord ? Number(waitWord.slice("--wait=".length)) : local ? 4_000 : 900_000;

const fail = (message) => {
  console.error(message);
  process.exit(2);
};

if (local) {
  const vars = existsSync(join(root, ".dev.vars")) ? readFileSync(join(root, ".dev.vars"), "utf8") : "";
  const token = /^RUNTIME_TOKEN\s*=\s*"?([^"\n]+)"?/m.exec(vars)?.[1];
  if (!token) fail(".dev.vars has no RUNTIME_TOKEN");
  process.env.RUNTIME_URL = `http://localhost:${PORT}`;
  process.env.RUNTIME_TOKEN = token;
} else {
  if (!worker.endsWith("-rehearsal")) fail("RUNTIME_WORKER is not a Worker of a rehearsal: its level would stay raised");
  if (!process.env.RUNTIME_CONFIG) fail("RUNTIME_CONFIG is not set, the configuration the Worker was released with: nothing is deployed");
  if (!process.env.RUNTIME_URL || !process.env.RUNTIME_TOKEN) fail("RUNTIME_URL and RUNTIME_TOKEN are not set");
  if (!new URL(process.env.RUNTIME_URL).hostname.startsWith(`${worker}.`)) fail("RUNTIME_WORKER is not the Worker at RUNTIME_URL: nothing is deployed");
}
const env = { ...process.env };
// After the address is known: the door reads it when it is loaded.
const { about, ask, keep, reach, saving } = await import("./door.mjs");
const as = saving(given, local ? "upgrade-local" : "upgrade");

/** One command of the repository's tools, which must succeed. */
const run = (command, args, what) => {
  if (spawnSync(command, args, { cwd: root, stdio: ["ignore", "ignore", "inherit"], env }).status !== 0) fail(`${what} failed`);
};

// The two builds, each beside the Worker and not where it is served from.
const BUILDS = { before: join(root, ".builds", "plain"), next: join(root, ".builds", "rehearsal") };
run("node", ["scripts/module.mjs", `--out=${BUILDS.before}`], "the build of the module");
run("node", ["scripts/module.mjs", "--rehearsal", `--out=${BUILDS.next}`], "the build of the module of the rehearsal");
const before = await levelsOf(join(BUILDS.before, "ravm_cf.wasm"));
const next = await levelsOf(join(BUILDS.next, "ravm_cf.wasm"));
if (next.oldest > before.newest || next.newest !== before.newest + 1) fail("the build of the rehearsal is not one level after the build");

/** Puts the build of `from` where the Worker is served from, each file
 *  whole. */
const place = (from) => {
  for (const file of ["build.ts", "ravm_cf.wasm"]) {
    const part = join(root, "src", "built", `.${file}.part`);
    copyFileSync(join(from, file), part);
    renameSync(part, join(root, "src", "built", file));
  }
};

/** What the registry says of the level, and the build that serves. */
const leveling = async () => {
  const response = await reach(new URL("/level", process.env.RUNTIME_URL), { headers: { Authorization: `Bearer ${process.env.RUNTIME_TOKEN}` }, signal: AbortSignal.timeout(20_000) });
  if (!response.ok) throw new Error(`/level: ${response.status}`);
  return response.json();
};

/** `POST /level`: the status, and what was answered. */
const level = async (body) => {
  const response = await reach(new URL("/level", process.env.RUNTIME_URL), {
    method: "POST",
    headers: { Authorization: `Bearer ${process.env.RUNTIME_TOKEN}` },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(20_000),
  });
  return { status: response.status, ...(await response.json().catch(() => ({}))) };
};

/** Waits until the Worker serves `build`; whether it did. */
const serves = async (build, within) => {
  for (const until = Date.now() + within; Date.now() < until; await sleep(500)) {
    if ((await leveling().catch(() => null))?.worker === build.build) return true;
  }
  return false;
};

let server = null;
const stop = () => {
  if (server !== null) {
    // The server and what it started, which are a group of their own.
    try {
      process.kill(-server.pid, "SIGTERM");
    } catch {
      // It has ended by itself.
    }
    server = null;
  }
  if (local) place(BUILDS.before);
};
process.on("exit", stop);
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(130));

/** Deploys the build of `from`, and tells the registry: the status it
 *  answered with, and whether the Worker serves the build. */
const deploy = async (from, build) => {
  place(from);
  if (!local) {
    // Not waited for in one piece: the objects are ended meanwhile.
    const code = await new Promise((resolve) => {
      spawn("npx", ["wrangler", "deploy", "--name", worker, "--config", process.env.RUNTIME_CONFIG, "--containers-rollout=none"], { cwd: root, stdio: ["ignore", "ignore", "inherit"], timeout: 180_000 })
        .on("error", () => resolve(1))
        .on("close", resolve);
    });
    if (code !== 0) return { served: false, noted: null };
  }
  const served = await serves(build, local ? 60_000 : 420_000);
  return { served, noted: served ? (await level({ ...build, wait_ms: WAIT })).status : null };
};

if (local) {
  rmSync(join(root, STATE), { recursive: true, force: true });
  place(BUILDS.before);
  run("npx", ["wrangler", "d1", "migrations", "apply", "ravm-registry", "--local", "--persist-to", STATE], "the migrations");
  server = spawn("npx", ["wrangler", "dev", "--port", String(PORT), "--persist-to", STATE], { cwd: root, stdio: "ignore", detached: true });
  if (!(await serves(before, 120_000))) fail("the Worker of the rehearsal did not serve");
}

const wrong = [];
const steps = [];
const expect = (holds, what) => {
  if (!holds) wrong.push(what);
  return holds;
};

// The deployment as the build before leaves it.
expect((await deploy(BUILDS.before, before)).noted === 200, "the build before was not deployed");
run("node", ["scripts/bootstrap.mjs", "--test-shards"], "the bootstrap");
const { registry } = await ask("/registry");
const SHARDS = registry.shards.map(({ name }) => `/shard/${name}`);

/** Ends the object of every shard of the deployment: how many said
 *  that they ended. One that cannot be reached, as in the middle of a
 *  deploy, is not counted. */
const end = async () => (await Promise.all(SHARDS.map((shard) => ask(`${shard}/end`, undefined, 20_000).catch(() => null)))).filter((answer) => answer !== null && "ended" in answer).length;

/** What the shards that are in memory say of their build, their level
 *  and the format of their stores. */
const shards = async () =>
  (await Promise.all(SHARDS.map((shard) => ask(`${shard}/watch`, undefined, 20_000).catch(() => null))))
    .filter((said) => said !== null && said.level.at !== null)
    .map(({ build, level: { at, told }, format }) => ({ build, at, told, format }));

/** The clients, from the next seed: whether what they hold held. */
const clients = () =>
  new Promise((resolve) => {
    seed += 1;
    // What it says is wrong is said here, when something is.
    const run = spawn("node", ["scripts/clients.mjs", String(seed), "--beset"], { cwd: root, stdio: ["ignore", "pipe", "inherit"], env });
    let said = "";
    run.stdout.on("data", (text) => (said += text));
    run.on("error", () => resolve(false)).on("close", (code) => {
      if (code !== 0) console.error(`the clients of seed ${seed}: ${/"wrong": (\[[^\]]*\])/.exec(said)?.[1] ?? code}`);
      resolve(code === 0);
    });
  });

/** One step, under the clients and with the objects ended before it,
 *  in the middle of it and after it. */
const under = async (step, act) => {
  // Clients for as long as the step takes: one run after another.
  let acted = false;
  const held = (async () => {
    let holds = true;
    do holds = (await clients()) && holds;
    while (!acted);
    return holds;
  })();
  await sleep(1_500);
  let ended = await end();
  const acting = act().finally(() => (acted = true));
  await sleep(500);
  ended += await end();
  const said = await acting;
  ended += await end();
  expect(ended >= SHARDS.length, `${step}: the objects were not ended`);
  const holds = await held;
  // And once more with nothing else under way, so that every shard the
  // clients use is in memory to be asked.
  const after = await clients();
  expect(holds && after, `${step}: the clients did not hold`);
  steps.push({ step, clients_hold: holds && after, objects_ended: ended, ...said, shards: await shards() });
  console.error(`${step}: ${JSON.stringify(steps.at(-1))}`);
};

await under("deploy", async () => {
  const deployed = await deploy(BUILDS.next, next);
  expect(deployed.noted === 200, "deploy: the build was not deployed");
  // Too soon to keep it, and no level without a build that is kept.
  const [kept, raised] = [await level({ build: next.build, keep: true }), await level({ level: before.newest + 1 })];
  expect(kept.status === 409 && raised.status === 409, "deploy: a build was kept or a level raised at once");
  return { ...deployed, kept_at_once: kept.status, raised_at_once: raised.status };
});
// Nothing of the new level is stored: the build is at the level before.
for (const shard of steps.at(-1).shards) expect(shard.build === next.build && shard.at === before.newest && shard.format < 5, "deploy: a shard is not the new build at the level before");
expect(steps.at(-1).shards.length > 0, "deploy: no shard is in memory");

await under("rollback", async () => {
  const deployed = await deploy(BUILDS.before, before);
  expect(deployed.noted === 200, "rollback: the build before was not deployed again");
  const kept = await level({ build: next.build, keep: true });
  expect(kept.status === 409, "rollback: a build that is not deployed was kept");
  // Nor the one that was noted last and is not served, as a release
  // leaves it that was rolled back by its version and not by a deploy.
  const noted = await level({ ...next, wait_ms: 0 });
  const unserved = await level({ build: next.build, keep: true });
  expect(noted.status === 200 && unserved.status === 409, "rollback: a build that is not served was kept");
  expect((await level({ ...before, wait_ms: WAIT })).status === 200, "rollback: the build before was not noted again");
  return { ...deployed, kept_another: kept.status };
});
// The build before opened every shard the new one had committed in.
for (const shard of steps.at(-1).shards) expect(shard.build === before.build && shard.at === before.newest, "rollback: a shard is not the build before");
expect(steps.at(-1).shards.length > 0, "rollback: no shard is in memory");

await under("deploy again", async () => {
  const deployed = await deploy(BUILDS.next, next);
  expect(deployed.noted === 200, "deploy again: the build was not deployed");
  return deployed;
});

await under("keep", async () => {
  // An object of the build before may run for this long.
  await sleep(WAIT);
  const kept = await level({ build: next.build, keep: true });
  expect(kept.status === 200, `keep: the build was not kept: ${kept.error ?? kept.status}`);
  const far = await level({ level: before.newest + 2 });
  expect(far.status === 409, "keep: a level was raised by two");
  // The build before is not gone back to, though the level is the old one.
  const back = await level({ ...before, wait_ms: WAIT });
  expect(back.status === 409, "keep: the build before was taken after the build was kept");
  return { kept: kept.status, raised_by_two: far.status, build_before: back.status };
});
for (const shard of steps.at(-1).shards) expect(shard.at === before.newest && shard.format < 5, "keep: a shard left its level before the level was raised");

await under("raise", async () => {
  const raised = await level({ level: next.newest });
  expect(raised.status === 200 && raised.level === next.newest, `raise: the level was not raised: ${raised.error ?? raised.status}`);
  return { raised: raised.status };
});
for (const shard of steps.at(-1).shards) expect(shard.build === next.build && shard.at === next.newest && shard.format === 5, "raise: a shard is not at the level");
expect(steps.at(-1).shards.length > 0, "raise: no shard is in memory");

// There is no way back: the level is not lowered, and the build before
// is refused by the registry, and by a release before it deploys.
const registered = await leveling();
const refused = {
  lowered: (await level({ level: before.newest })).status,
  build_before: (await level({ ...before, wait_ms: WAIT })).status,
  registry_level: registered.level,
};
// What the shards said of themselves, which the registry refuses by.
const reported = registered.shards.map(({ shard, build, level: at, newest }) => ({ shard, build, at, newest }));
expect(
  reported.some((shard) => shard.build === next.build && shard.at === next.newest),
  "no shard said to the registry that it is the build at the level",
);
expect(refused.lowered === 409 && refused.build_before === 409, "a level was lowered, or the build before taken");
expect(refused.registry_level === next.newest && refused.registry_level > before.newest, "the deployment is not at the level");

const result = { ...(await about()), seed, wait_ms: WAIT, builds: { before, next }, steps, refused, reported, wrong };
console.log(JSON.stringify(result, null, 2));
await keep(as, result);
stop();
process.exit(wrong.length > 0 ? 1 : 0);
