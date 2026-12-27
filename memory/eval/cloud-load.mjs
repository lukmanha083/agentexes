// Asks the Worker of cloud-load.ts: fills some tenants, and times the calls.
//   LOAD_KEY=... node eval/cloud-load.mjs --url https://... [--run a] [--shapes 20,1000,4x250,1x1000] [--spaces 40] [--max-rows 80000] [--filled yes]
//
// A shape is where the searchable facts are: `1000` in the common memory; `4x250` in four groups, and none in the common memory.

import { args } from "./lme.mjs";

const SPACES = Number(args.spaces ?? 40);
const MAX = Number(args["max-rows"] ?? 80_000);
let colo;
async function ask(body) {
  const r = await fetch(args.url, { method: "POST", headers: { Authorization: `Bearer ${process.env.LOAD_KEY}` }, body: JSON.stringify(body) });
  const text = await r.text();
  if (!r.ok) throw new Error(`${r.status} ${JSON.stringify(body)} ${text.slice(0, 300)}`);
  const a = JSON.parse(text);
  colo = a.colo;
  return a.result;
}
let before = 0;
const f = (x) => x.toFixed(2);
for (const shape of (args.shapes ?? "20,1000,4x250,1x1000").split(",")) {
  const [n, each] = shape.includes("x") ? shape.split("x").map(Number) : [0, Number(shape)];
  const tenant = `load-${args.run ?? "a"}-${shape}`;
  const groups = Array.from({ length: n }, (_, i) => `region:${i}`);
  const count = async (spaces) => { const rows = await ask({ tenant, step: "rows", spaces, groups }); if (before + rows > MAX) throw new Error(`stopped: ${before + rows} rows written`); return rows; };
  if (args.filled !== "yes") {
    await ask({ tenant, step: "open" });
    for (const [g, group] of (n === 0 ? [undefined] : groups).entries()) {
      for (let i = 0; i < each; i += 100) { await ask({ tenant, step: "facts", group, from: g * each + i, to: g * each + Math.min(each, i + 100) }); await count(0); }
    }
    await ask({ tenant, step: "skills", from: 0, to: each < 100 ? 5 : 20 });
    for (let i = 0; i < SPACES; i += 10) { await ask({ tenant, step: "spaces", from: i, to: Math.min(SPACES, i + 10) }); await count(i + 10); }
  }
  console.log(shape);
  // The best of three, as others are on the machine too.
  const cost = async (what, at, more = {}) => { const all = []; for (let i = 0; i < 3; i++) all.push(await ask({ tenant, step: "cost", what, at, calls: at === 1 ? 60 : 400, spaces: SPACES, ...more })); return all.sort((a, b) => a.each - b.each)[0]; };
  const tell = (name, at, c) => console.log(`  ${name.padEnd(18)} ${String(at).padStart(2)} at a time: ${f(c.each)} ms a call, ${Math.round(1000 / c.each)} a second; one waits ${c.median} ms (median), ${c.p95} ms (95 of 100)`);
  for (const what of ["nothing", "offer"]) tell(what, 50, await cost(what, 50));
  // With 1, 2, 4 of the groups in use, as many turns at a time for each.
  if (n === 0) for (const at of [1, 5, 40]) tell("turn", at, await cost("turn", at));
  for (let used = 1; used <= n; used *= 2) for (const at of [1, 10 * used, 40]) tell(`turn, ${used} group${used > 1 ? "s" : ""}`, at, await cost("turn", at, { groups: groups.slice(0, used) }));
  const rows = await count(SPACES);
  before += rows;
  console.log(`  ${rows} rows written since these objects woke, asked in ${colo}`);
}
