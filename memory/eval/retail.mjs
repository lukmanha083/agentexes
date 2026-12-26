// Patterns over the sales of a real shop: UCI "Online Retail II" (Chen, 2012,
// CC BY 4.0), as eval/data/retail/lines.csv. See research.md §19.3.
//   npx esbuild src/patterns.ts --bundle --format=esm --outfile=eval/data/patterns.mjs
//   node eval/retail.mjs
import { readFileSync } from "node:fs";

// WORLDS: how often to shuffle. ONLY: just the shuffles whose name has this. COUNT: another build of the count, to compare.
const { patterns } = await import(process.env.COUNT ?? "./data/patterns.mjs");
const ONLY = process.env.ONLY;
const DAY = 864e5;
const WORLDS = Number(process.env.WORLDS ?? 200);
let seed = Number(process.env.SEED ?? 1);
export function random() {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
}
const pick = (n) => Math.floor(random() * n);
function shuffled(list) {
  const all = [...list];
  for (let i = all.length - 1; i > 0; i--) { const j = pick(i + 1); [all[i], all[j]] = [all[j], all[i]]; }
  return all;
}

// What a product is, by the first word of its description that says so.
const KINDS = [
  ["christmas", /CHRISTMAS|XMAS|ADVENT|SANTA|REINDEER|SNOWFLAKE|SNOWMAN|BAUBLE/], ["easter", /EASTER|\bEGGS?\b/], ["jewellery", /NECKLACE|EARRING|BRACELET|BANGLE|\bRING\b|BROOCH|CHARM\b|DIAMANTE/],
  ["hair", /\bHAIR/], ["lunch", /LUNCH|SNACK/], ["bag", /\bBAGS?\b|SHOPPER|PURSE|RUCKSACK/], ["cake", /CAKE|BAKING|MUFFIN/], ["mug", /\bMUGS?\b|\bCUPS?\b|TEACUP/], ["tea", /TEA ?POT|TEA TOWEL|\bTEA\b|COFFEE/],
  ["cutlery", /CUTLERY|SPOON|FORK|KNIFE/], ["tableware", /PLATE|BOWL|DISH|TRAY|NAPKIN|PLACEMAT|COASTER|JUG\b|DRINKING/], ["candle", /CANDLE|T-?LIGHT|LANTERN|INCENSE/], ["lights", /LIGHTS?\b|LAMP/],
  ["card", /\bCARDS?\b|ENVELOPE/], ["wrap", /WRAP|RIBBON|GIFT TAPE|TISSUE/], ["stationery", /NOTEBOOK|PENCIL|\bPENS?\b|STICKER|JOURNAL|CHALK|ERASER|STAMP|PAPER CHAIN|\bBOOK/], ["frame", /FRAME|PHOTO/], ["clock", /CLOCK/],
  ["sign", /\bSIGN\b|METAL SIGN|PLAQUE/], ["cushion", /CUSHION|THROW|QUILT/], ["mirror", /MIRROR/], ["doormat", /DOOR ?MAT/], ["hook", /HOOK|HANGER|DOORKNOB|DRAWER KNOB|\bKNOB/], ["furniture", /CABINET|CHAIR|STOOL|SHELF|TABLE\b|DRAWER/],
  ["garden", /GARDEN|PLANT|WATERING|SEED|HERB/], ["party", /PARTY|BUNTING|BALLOON|GARLAND|BIRTHDAY/], ["toy", /TOY|DOLL|GAME|PUZZLE|PLAY|SKITTLES|JIGSAW|SOLDIER/], ["warmer", /WARMER|HOT WATER BOTTLE/], ["storage", /\bBOX(ES)?\b|\bTINS?\b|\bJARS?\b|BASKET|STORAGE/],
  ["umbrella", /UMBRELLA|PARASOL/], ["bath", /BATH|SOAP|TOWEL/], ["kitchen", /KITCHEN|RECIPE|APRON|JELLY|PANTRY/], ["heart", /HEART/], ["decoration", /DECORATION|ORNAMENT|HANGING|WREATH/], ["flower", /FLOWER|ROSE|BOUQUET/], ["glass", /GLASS|VASE|BOTTLE/],
];
const kindOf = (text) => KINDS.find(([, r]) => r.test(text))?.[0] ?? "other";

function read() {
  const lines = [...new Set(readFileSync(new URL("./data/retail/lines.csv", import.meta.url), "utf8").trim().split(/\r?\n/).map((l) => l.slice(2)))]
    .map((l) => [...l.matchAll(/("(?:[^"]|"")*"|[^,]*)(?:,|$)/g)].map((m) => m[1].replaceAll('"', "")));
  const orders = new Map();
  const back = [];
  for (const [invoice, code, text, quantity, date, , customer, country] of lines) {
    if (customer === "" || !/^\d{5}/.test(code)) continue;
    const at = Math.round((Number(date) - 25569) * DAY);
    if (invoice.startsWith("C")) { back.push({ customer, code, at }); continue; }
    if (Number(quantity) <= 0) continue;
    if (!orders.has(invoice)) orders.set(invoice, { id: invoice, customer, country, at, items: new Map() });
    orders.get(invoice).items.set(code, kindOf(text.toUpperCase()));
  }
  const all = [...orders.values()].sort((a, b) => a.at - b.at);
  // A line sent back is of the last order before it in which the customer bought that product.
  const by = Map.groupBy(all, (o) => o.customer);
  for (const b of back) {
    const o = by.get(b.customer)?.findLast((o) => o.at <= b.at && o.items.has(b.code));
    if (o !== undefined) o.returned = Math.min(o.returned ?? Infinity, b.at);
  }
  return { all, by };
}

const { all, by } = read();
const NOW = all.at(-1).at + DAY;
const hour = (o) => new Date(o.at).getUTCHours();
const kinds = (o) => [...new Set(o.items.values())].filter((k) => k !== "other");
const uk = (c) => (c === "United Kingdom" ? "uk" : "abroad");

/** Orders of the last months but one, so that what is to come back has mostly come. */
const orders = all.filter((o) => o.at < NOW - 30 * DAY).slice(-5000).map((o) => ({
  id: o.id, born: o.at, groups: { customer: o.customer },
  values: { "item/kind": kinds(o), "customer/country": [uk(o.country)], returned: [String(o.returned !== undefined)], weekday: [String(new Date(o.at).getUTCDay())], daytime: [hour(o) < 12 ? "morning" : "afternoon"], first: [String(by.get(o.customer)[0] === o)] },
  sizes: { item: o.items.size }, changes: o.returned === undefined ? [] : [{ what: "returned", value: "true", at: Math.max(o.returned, o.at + 1) }],
}));
const customers = [...by].slice(-5000).map(([id, its]) => ({
  id, born: its[0].at, groups: {}, changes: [],
  values: { "<customer/item/kind": [...new Set(its.flatMap(kinds))], country: [uk(its[0].country)], "<customer/returned": [...new Set(its.map((o) => String(o.returned !== undefined)))] },
  sizes: { "<customer": its.length, "<customer/item": its.reduce((n, o) => n + o.items.size, 0) },
}));
// STORE=http://localhost:8941: puts the orders into a TeslaDB that runs there (ADMIN_TOKEN), asks it the same, and ends.
if (process.env.STORE !== undefined) {
  const call = async (method, body) => {
    const start = performance.now();
    const r = await fetch(`${process.env.STORE}/t/retail-${process.pid}/${method}`, { method: "POST", headers: { authorization: `Bearer ${process.env.ADMIN_TOKEN}`, "content-type": "application/json" }, body: JSON.stringify(body) });
    const { result, error } = await r.json();
    if (!r.ok) throw new Error(error);
    return { result, ms: Math.round(performance.now() - start) };
  };
  const string = (domain, more) => ({ domain, kind: "string", ...more });
  await call("defineOntology", { types: ["order"], entities: { customer: { refuses: "no_habit" } }, predicates: { no_habit: string("customer", { cardinality: "many" }), country: string("customer"), customer: { domain: "order", kind: "ref", range: "customer" }, kind: string("order", { cardinality: "many" }), returned: { domain: "order", kind: "boolean" } } });
  // As if the last was made yesterday: habits of long ago are not told.
  const later = Date.now() - NOW;
  const latest = all.slice(-15000).map((o) => ({ ...o, at: o.at + later, ...(o.returned !== undefined && { returned: o.returned + later }) }));
  const known = new Set();
  const start = performance.now();
  for (let i = 0; i < latest.length; i += 50) {
    await call("transact", latest.slice(i, i + 50).flatMap((o) => {
      const [id, c] = [`o${o.id}`, `c${o.customer}`];
      const set = (subject, predicate, value, validFrom = o.at) => ({ op: "assert", subject, predicate, value, validFrom });
      const isNew = !known.has(c);
      known.add(c);
      return [...(isNew ? [{ op: "entity", id: c, type: "customer" }, set(c, "country", uk(o.country))] : []), { op: "entity", id, type: "order" }, set(id, "customer", c), ...kinds(o).map((k) => set(id, "kind", k)),
        set(id, "returned", false), ...(o.returned === undefined ? [] : [set(id, "returned", true, Math.max(o.returned, o.at + 1))])];
    }));
  }
  console.log(`${latest.length} orders of ${known.size} customers stored in ${Math.round((performance.now() - start) / 1000)} s`);
  for (const ask of [{ type: "order", about: "kind", limit: 5 }, { type: "customer", about: "<customer/kind", limit: 5 }, { type: "order", about: "returned", within: 30 }]) {
    const { result, ms } = await call("patterns", ask);
    console.log(`\n${JSON.stringify(ask)}, ${ms} ms, ${result.pairs} pairs\n${result.text}`);
  }
  let [rhythm, usual, n] = [0, 0, 0];
  for (const [c, its] of [...Map.groupBy(latest, (o) => o.customer)].filter(([, its]) => its.length >= 6).slice(0, 200)) {
    const { result } = await call("habits", { id: `c${c}` });
    n++;
    if (result.habits.some((h) => h.every !== undefined)) rhythm++;
    if (result.habits.some((h) => h.usual !== undefined && h.key.includes("kind"))) usual++;
    if (n <= 2) console.log(`\n${its.length} orders\n${result.text}`);
  }
  console.log(`\nof ${n} customers with 6 orders or more, ${rhythm} have a rhythm and ${usual} a kind they usually buy`);
  process.exit();
}
const say = (p) => `${p.where.what.split("/").at(-1)}=${p.where.value} -> ${p.goes.what.split("/").at(-1)}=${p.goes.value}: ${p.holds}/${p.among} against ${p.othersHold}/${p.others}, p ${p.p.toExponential(0)}${p.through.length > 0 ? ` (through ${p.through.slice(0, 3).map((t) => t.value).join(", ")})` : ""}`;
const look = (things, about) => patterns(things, { now: NOW, about });
const views = [["orders", orders, "returned"], ["orders", orders, "item/kind"], ["customers", customers, "<customer/item/kind"], ["customers", customers, "<customer/returned"]];

console.log(`${all.length} orders of ${by.size} customers; ${all.filter((o) => o.returned !== undefined).length} with something sent back; ${orders.length} orders and ${customers.length} customers looked at`);
console.log("kinds, by lines:", Object.entries(Object.groupBy(all.flatMap((o) => [...o.items.values()]), (k) => k)).map(([k, l]) => `${k} ${l.length}`).join(", "));
for (const [name, things, about] of ONLY === undefined ? views : []) {
  const start = performance.now();
  const f = look(things, about);
  console.log(`\n== ${name}, about ${about}: ${f.patterns.length} patterns, ${f.pairs} pairs, ${Math.round(performance.now() - start)} ms`);
  for (const p of f.patterns.slice(0, 12)) console.log("  ", say(p));
}

/** Trades what two things have and the other has not, so that each keeps how many it has, and each value how many have it. `near`: only with one that began about when it did, so that what has a season keeps it. */
function traded(things, what, near) {
  const sets = things.map((t) => [...t.values[what]]);
  const old = things.map((_, i) => i).sort((a, b) => things[a].born - things[b].born);
  for (let n = 0; n < 12 * sets.length; n++) {
    const at = pick(sets.length);
    const [a, b] = [old[at], old[near === undefined ? pick(sets.length) : at + 1 + pick(near)]];
    if (a === b || b === undefined) continue;
    const [inA, inB] = [new Set(sets[a]), new Set(sets[b])];
    const only = shuffled([...sets[a].filter((v) => !inB.has(v)), ...sets[b].filter((v) => !inA.has(v))]);
    const both = sets[a].filter((v) => inB.has(v));
    const n1 = sets[a].length - both.length;
    sets[a] = [...both, ...only.slice(0, n1)];
    sets[b] = [...both, ...only.slice(n1)];
  }
  return things.map((t, i) => ({ ...t, values: { ...t.values, [what]: sets[i] } }));
}
/** Gives each what another had, moved by one step for all, so that what follows each other stays so: in time, or by customer. */
function moved(things, what, order) {
  const by = things.map((_, i) => i).sort((a, b) => order(things[a], things[b]));
  const step = 1 + pick(things.length - 1);
  const values = [];
  by.forEach((i, k) => { values[i] = things[by[(k + step) % by.length]].values[what]; });
  return things.map((t, i) => ({ ...t, values: { ...t.values, [what]: values[i] } }));
}
const any = (things, what) => { const v = shuffled(things.map((t) => t.values[what])); return things.map((t, i) => ({ ...t, values: { ...t.values, [what]: v[i] } })); };
const time = (a, b) => a.born - b.born;
const customer = (a, b) => (a.groups.customer < b.groups.customer ? -1 : a.groups.customer > b.groups.customer ? 1 : a.born - b.born);
console.log("\n== shuffled: memories that show a pattern (at most 6 of 200)");
for (const [name, things, about, how] of [
  ["orders, returned by chance", orders, "returned", (t) => any(t, "returned")],
  ["orders, returned moved in time", orders, "returned", (t) => moved(t, "returned", time)],
  ["orders, returned moved over customers", orders, "returned", (t) => moved(t, "returned", customer)],
  ["orders, kinds traded", orders, "item/kind", (t) => traded(t, "item/kind")],
  ["customers, kinds traded", customers, "<customer/item/kind", (t) => traded(t, "<customer/item/kind")],
  ["orders, kinds traded in season", orders, "item/kind", (t) => traded(t, "item/kind", 50)],
  ["customers, kinds traded in season", customers, "<customer/item/kind", (t) => traded(t, "<customer/item/kind", 50)],
  ["customers, returned by chance", customers, "<customer/returned", (t) => any(t, "<customer/returned")],
].filter(([name]) => name.includes(ONLY ?? ""))) {
  let shown = 0;
  const which = {};
  for (let w = 0; w < WORLDS; w++) {
    const { patterns: found } = look(how(things), about);
    if (found.length > 0) shown++;
    for (const p of found) { const k = say(p).split(":")[0]; which[k] = (which[k] ?? 0) + 1; }
  }
  console.log(`  ${name}: ${shown} of ${WORLDS}`, JSON.stringify(Object.entries(which).sort((a, b) => b[1] - a[1]).slice(0, 4)));
}

console.log("\n== halved by customer: found in one half, and so in the other at 1.2 times");
/** How many times as often, over all or among those of as many values (Mantel and Haenszel). */
function times(things, p, among) {
  const rows = things.filter((t) => t.values[p.where.what] !== undefined && t.values[p.goes.what] !== undefined);
  let [here, there] = [0, 0];
  for (const its of Map.groupBy(rows, among).values()) {
    const [x, o] = [true, false].map((so) => its.filter((t) => t.values[p.where.what].includes(p.where.value) === so));
    const n = (l) => l.filter((t) => t.values[p.goes.what].includes(p.goes.value)).length;
    here += (n(x) * o.length) / its.length;
    there += (n(o) * x.length) / its.length;
  }
  return here / there;
}
for (const [name, things, about] of ONLY === undefined ? views : []) {
  let [n, raw, alike] = [0, 0, 0];
  for (let k = 0; k < 10; k++) {
    const side = new Map([...by.keys()].map((c) => [c, random() < 0.5]));
    const of = (so) => things.filter((t) => side.get(t.groups.customer ?? t.id) === so);
    const [a, b] = [of(true), of(false)];
    const many = (t) => Math.floor(Math.log2(1 + (Object.values(t.sizes).at(-1))) * 2);
    for (const p of look(a, about).patterns) {
      n++;
      if (times(b, p, () => 0) >= 1.2) raw++;
      if (times(b, p, many) >= 1.2) alike++;
    }
  }
  console.log(`  ${name}, about ${about}: ${n} found in 10 halvings; held ${raw}, and among those of as many items ${alike}`);
}
