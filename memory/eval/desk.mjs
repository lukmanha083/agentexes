// A year of a support desk, simulated: orders, who owns them, the refund
// limits of staff, holds on accounts. Each event is written as a message, in
// prose, and as facts, as the desk's own software would write them. The same
// seed gives the same year.

import { args } from "./lme.mjs";

export const DAY = 86_400_000;
const START = Date.UTC(2026, 0, 5, 9);
const DAYS = 345;
export const NOW = START + DAYS * DAY;

let seed = Number(args.seed ?? 7);
function random() {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
}
export const int = (a, b) => a + Math.floor(random() * (b - a + 1));
export const pick = (list) => list[int(0, list.length - 1)];
export const shuffle = (list) => list.map((v) => [random(), v]).sort((a, b) => a[0] - b[0]).map(([, v]) => v);
export const day = (at) => new Date(at).toISOString().slice(0, 10);

export const STAFF = ["Omar", "Lena", "Priya", "Tom", "Yuki", "Carla", "Ben", "Ines"];
export const FIRST = ["Maria", "David", "Aisha", "Peter", "Sofia", "Hugo", "Nina", "Karl", "Rosa", "Ivan"];
const LAST = ["Chen", "Novak", "Haddad", "Silva", "Berg", "Moreau", "Okafor", "Lindqvist", "Tanaka", "Rossi", "Kowalski", "Mendes", "Fischer", "Dubois", "Yilmaz", "Hansen", "Iyer", "Costa"];
const CUSTOMERS = FIRST.flatMap((f) => LAST.map((l) => `${f} ${l}`));
const LIMITS = [100, 150, 200, 300, 500];
export const slug = (name) => name.toLowerCase().replace(" ", "-");

/** What was so: for each thing, its values with the time each began. */
export const truth = { owner: new Map(), status: new Map(), limit: new Map(), hold: new Map(), amount: new Map(), customer: new Map() };
export const log = []; // { at, from, text, ops }: the ops are the facts the message tells
export const writes = []; // { at, ops }

function set(what, id, value, at) {
  const line = truth[what].get(id) ?? [];
  // A correction replaces the value that began at the same time.
  truth[what].set(id, [...line.filter((v) => v.at !== at), { at, value }].sort((a, b) => a.at - b.at));
}
export const get = (what, id, at = NOW) => truth[what].get(id)?.filter((v) => v.at <= at).at(-1)?.value;
const say = (at, from, ...texts) => log.push({ at, from, text: pick(texts), ops: [] });
function write(at, ...ops) {
  writes.push({ at, ops });
  // What is written with a message is written right after it is said.
  if (log.at(-1)?.at === at) log.at(-1).ops.push(...ops);
}
const assert = (subject, predicate, value, validFrom) => ({ op: "assert", subject, predicate, value, validFrom });

for (const name of STAFF) {
  const limit = pick(LIMITS);
  set("limit", name, limit, START);
  say(START, "Manager", `${name} joins the support desk with a refund limit of $${limit}.`);
  write(START, { op: "entity", id: slug(name), type: "staff" }, assert(slug(name), "refund_limit", limit, START));
  for (let at = START + int(40, 110) * DAY; at < NOW - 5 * DAY; at += int(60, 130) * DAY) {
    const next = pick(LIMITS.filter((l) => l !== get("limit", name, at)));
    const wrong = random() < 0.35 ? pick(LIMITS.filter((l) => l !== next)) : null;
    say(at, "Manager", `From today ${name}'s refund limit is $${wrong ?? next}.`, `I have changed the refund limit of ${name} to $${wrong ?? next}, as of today.`);
    write(at, assert(slug(name), "refund_limit", wrong ?? next, at));
    if (wrong !== null) {
      const later = at + int(1, 4) * DAY;
      say(later, "Manager", `Correction to my note of ${day(at)}: ${name}'s limit was meant to be $${next}, not $${wrong}. It counts from ${day(at)}.`);
      write(later, assert(slug(name), "refund_limit", next, at));
    }
    set("limit", name, next, at);
    if (random() < 0.7) {
      const asked = at + int(8, 30) * DAY;
      say(asked, name, `Could my refund limit go up to $${pick(LIMITS)}? I keep having to ask.`);
      say(asked + DAY / 8, "Manager", `Let me think about that, ${name}. For now nothing changes.`);
    }
  }
}

for (const name of CUSTOMERS) {
  write(START, { op: "entity", id: slug(name), type: "customer" }, assert(slug(name), "on_hold", false, START));
  set("hold", name, false, START);
  if (random() < 0.4) {
    let at = START + int(120, 320) * DAY;
    say(at, "Fraud team", `Please put the account of ${name} on hold, the card is being checked.`, `${name}'s account is on hold as of now: a payment was disputed.`);
    write(at, assert(slug(name), "on_hold", true, at));
    set("hold", name, true, at);
    if (random() < 0.5) {
      at = Math.min(at + int(4, 40) * DAY, NOW - DAY);
      say(at, "Fraud team", `The check of ${name} is done, the hold is lifted.`, `${name} is cleared. The account is no longer on hold.`);
      write(at, assert(slug(name), "on_hold", false, at));
      set("hold", name, false, at);
    } else if (random() < 0.5) {
      say(at + 3 * DAY, "Fraud team", `Still waiting for the bank about ${name}. We hope to lift the hold next week.`);
    }
  }
}

export const ORDERS = Array.from({ length: 600 }, (_, i) => 1001 + i * 7);
for (const n of ORDERS) {
  const id = `order-${n}`;
  const customer = pick(CUSTOMERS);
  const amount = int(20, 420);
  let at = START + int(5, 325) * DAY;
  const status = (value) => {
    set("status", n, value, at);
    write(at, assert(id, "status", value, at));
  };
  set("amount", n, amount, at);
  set("customer", n, customer, at);
  say(at, "Shop", `New order #${n} from ${customer}, $${amount}.`, `${customer} placed order #${n} for $${amount}.`);
  write(at, { op: "entity", id, type: "order" }, assert(id, "customer", slug(customer), at), assert(id, "amount", amount, at));
  status("placed");

  let owner = pick(STAFF);
  at += DAY / 6;
  say(at, "Manager", `${owner}, please look after #${n}.`, `Order #${n} goes to ${owner}.`);
  set("owner", n, owner, at);
  write(at, assert(id, "owner", slug(owner), at));

  const until = NOW - DAY;
  let moved = at;
  for (let i = 0; i < 2 && random() < 0.45; i++) {
    moved += int(6, 60) * DAY;
    if (moved > until) break;
    const next = pick(STAFF.filter((s) => s !== owner));
    say(moved, pick(["Manager", owner]), `#${n} moves from ${owner} to ${next}.`, `${next} takes over order #${n} from ${owner}.`);
    set("owner", n, next, moved);
    write(moved, assert(id, "owner", slug(next), moved));
    owner = next;
  }
  if (random() < 0.3 && moved + 3 * DAY < until) {
    const other = pick(STAFF.filter((s) => s !== owner));
    say(moved + 2 * DAY, owner, `Could ${other} take #${n} off my hands?`);
    say(moved + 2 * DAY + DAY / 10, other, `Sorry, I have no room for #${n} this week.`);
  }

  if (random() < 0.07) {
    at += DAY;
    say(at, "Shop", `${customer} cancelled order #${n}.`);
    status("cancelled");
    continue;
  }
  at += int(1, 5) * DAY;
  if (at > until) continue;
  say(at, "Shop", `#${n} has been shipped.`, `Order #${n} left the warehouse.`);
  status("shipped");
  at += int(2, 9) * DAY;
  if (at > until) continue;
  if (random() < 0.12) {
    say(at, customer, `The tracking says my order #${n} should be here, but it is not.`);
    continue;
  }
  say(at, "Shop", `#${n} was delivered.`, `Order #${n} has arrived at ${customer}'s address.`);
  status("delivered");
  if (random() < 0.5) say(at + DAY, customer, `I am not happy with order #${n}, can I get my money back?`, `Order #${n} arrived damaged. What now?`);
  at += int(5, 60) * DAY;
  if (random() < 0.2 && at < until) {
    say(at, "Shop", `Order #${n} has been refunded in full, $${amount}.`);
    status("refunded");
  }
}
log.sort((a, b) => a.at - b.at);
writes.sort((a, b) => a.at - b.at);
