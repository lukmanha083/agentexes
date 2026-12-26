import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { client } from "../src/client";
import { patterns, type Look, type Pattern, type Thing } from "../src/patterns";

// Whether chance is kept out, and what is there is found: made-up memories,
// always the same ones. See research.md §17.

const DAY = 24 * 60 * 60 * 1000;
const NOW = 1e12;
const WORLDS = 200;

let seed = 1;
function random(): number {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
}
/** Draws one of a few values, some of them more often. */
function uneven(): () => string {
  const weights = Array.from({ length: 2 + Math.floor(random() * 5) }, () => random() ** 2 + 0.03);
  const all = weights.reduce((a, b) => a + b);
  return () => {
    let r = random() * all;
    const i = weights.findIndex((w) => (r -= w) <= 0);
    return `v${i < 0 ? 0 : i}`;
  };
}

/** Things of which nothing has to do with anything. `per`: how many each customer has, who has tastes; `events`: what happens to them, each at its own age. */
function noise({ n = 400, predicates = 20, per = 1, unknown = 0, events = 0 }): Thing[] {
  const draws = Array.from({ length: predicates }, uneven);
  const customers = Math.ceil(n / per);
  const tastes = Array.from({ length: customers }, () => draws.map((draw) => draw()));
  const happens = Array.from({ length: events }, () => ({ mean: 1 + random() * 30, often: 0.2 + 0.7 * random() }));
  return Array.from({ length: n }, (_, i) => {
    const born = NOW - DAY * (5 + random() * 300);
    const less = random() < unknown;
    const changes = happens.flatMap((e, k) => (random() < e.often ? [{ what: `e${k}`, value: "true", at: born + DAY * e.mean * (0.5 + random()) }] : [])).filter((c) => c.at <= NOW);
    return {
      id: `o${i}`,
      born,
      values: {
        ...Object.fromEntries(draws.flatMap((draw, k) => (less && k < predicates / 2 ? [] : [[`p${k}`, [per > 1 && random() < 0.8 ? tastes[i % customers][k] : draw()]]]))),
        ...Object.fromEntries(happens.map((_, k) => [`e${k}`, [String(changes.some((c) => c.what === `e${k}`))]])),
      },
      changes,
      groups: (per > 1 ? { customer: `c${i % customers}` } : {}) as Record<string, string>,
    };
  });
}

const worlds = (of: Parameters<typeof noise>[0], look: Partial<Look> = {}, put = (_: Thing[]) => {}) =>
  Array.from({ length: WORLDS }, () => {
    const things = noise(of);
    put(things);
    return patterns(things, { now: NOW, ...look });
  });
const yes = (chance: number) => [random() < chance ? "yes" : "no"];
const late = (p: Pattern) => p.where.what === "late" && p.goes.what === "refunded" && p.where.value === p.goes.value;

describe("patterns, the count", () => {
  it.each([
    ["things that have nothing in common", {}, {}],
    ["much that is unknown together", { unknown: 0.5 }, {}],
    ["customers with tastes, 4 things each", { per: 4 }, {}],
    ["customers with tastes, 20 things each", { per: 20 }, {}],
    ["what comes of itself with age", { predicates: 2, events: 12 }, { within: 7 }],
    ["the same, by customer", { predicates: 2, events: 12, per: 20 }, { within: 30 }],
  ])("shows next to nothing in noise: %s", (_, of, look) => {
    seed = 1;
    expect(worlds(of, look).filter((f) => f.patterns.length > 0).length).toBeLessThanOrEqual(6);
  }, 60_000);

  const shown = (of: () => Thing[], look: Partial<Look> = {}) => {
    seed = 1;
    return Array.from({ length: WORLDS }, () => patterns(of(), { now: NOW, ...look })).filter((f) => f.patterns.length > 0).length;
  };
  const thing = (i: number, has: Partial<Thing>): Thing => ({ id: `o${i}`, born: NOW - DAY * (30 + random() * 300), values: {}, changes: [], groups: {}, ...has });

  it("is not fooled by one customer who has many, on either side", () => {
    for (const often of [[0.9, 0], [0, 0.9]]) {
      expect(shown(() => Array.from({ length: 400 }, (_, i) => {
        const one = i % 2 === 1;
        const t = thing(i, { groups: { customer: one ? "big" : `c${i}` } });
        const [a, b] = [random() < often[Number(one)], random() < (one === often[1] > 0 ? 0.5 : 0)];
        for (const [what, so] of [["a", a], ["b", b]] as const) {
          t.values[what] = [String(so)];
          if (so) t.changes.push({ what, value: "true", at: t.born + DAY * random() * 10 });
        }
        return t;
      }), { within: 10 })).toBeLessThanOrEqual(6);
    }
  }, 60_000);

  /** Customers, some of whom buy very much, and what they bought of eight kinds, to which nobody has a leaning. */
  const buyers = (more = (_: Set<string>) => {}) => Array.from({ length: 400 }, (_, i) => {
    const kinds = new Set(Array.from({ length: 1 + Math.floor(random() ** 3 * 12) }, () => `k${Math.floor(random() ** 1.5 * 8)}`));
    more(kinds);
    return thing(i, { values: { kind: [...kinds], tier: yes(0.3) } });
  });

  it("is not fooled by those who buy much of everything, and finds what is bought with what", () => {
    expect(shown(buyers)).toBeLessThanOrEqual(6);
    seed = 1;
    const found = Array.from({ length: WORLDS }, () => patterns(buyers((kinds) => {
      if (random() < 0.4) for (const kind of ["machine", ...(random() < 0.6 ? ["filter"] : [])]) kinds.add(kind);
      else if (random() < 0.2) kinds.add("filter");
    }), { now: NOW, about: "kind" })).filter((f) => f.patterns.some((p) => [p.where.value, p.goes.value].sort().join() === "filter,machine"));
    expect(found.length).toBeGreaterThanOrEqual(0.9 * WORLDS);
    // Also if each bought just two things.
    seed = 1;
    const two = Array.from({ length: WORLDS }, () => patterns(Array.from({ length: 300 }, (_, i) => {
      const machine = random() < 0.4;
      return thing(i, { values: { kind: [machine ? "machine" : "book", random() < (machine ? 0.6 : 0.2) ? "filter" : "rake"] } });
    }), { now: NOW }));
    expect(two.filter((f) => f.patterns.length > 0).length).toBeGreaterThanOrEqual(0.9 * WORLDS);
  }, 60_000);

  it("is not fooled by many customers of whom some buy a few kinds and some nearly all, as those of a real shop", () => {
    // Of a real shop, with its kinds traded among the customers, 55 of 100 showed a pattern. See eval/retail.mjs.
    seed = 1;
    const fooled = Array.from({ length: 40 }, () => patterns(Array.from({ length: 3000 }, (_, i) => {
      const often = random() ** 1.5;
      const kinds = Array.from({ length: 30 }, (_, k) => k).filter((k) => random() < often * (0.3 + (0.7 * k) / 30)).map(String);
      return thing(i, { values: { kind: kinds } });
    }), { now: NOW }).patterns.length).filter((n) => n > 0);
    expect(fooled.length).toBeLessThanOrEqual(2);
  }, 120_000);

  it("is not fooled by values of which one is had of each sort, as a colour and a size, nor by what has a season", () => {
    const one = (of: string) => `${of}${Math.floor(random() * 3)}`;
    expect(shown(() => Array.from({ length: 1000 }, (_, i) => thing(i, { values: { tag: i % 2 ? [one("colour"), one("size")] : [random() < 0.5 ? "sale" : "new"] } })))).toBeLessThanOrEqual(6);
    // Those that go together by season are compared with those of the same season.
    seed = 1;
    const fooled = Array.from({ length: 60 }, () => {
      const waves = Array.from({ length: 20 }, () => [random() * 6.3, 60 + random() * 300]);
      return patterns(Array.from({ length: 3000 }, (_, i) => {
        const t = thing(i, {});
        const often = random() ** 1.5;
        t.values.kind = waves.flatMap(([at, long], k) => (random() < often * (0.5 + 0.45 * Math.sin(at + (t.born / DAY / long) * 6.3)) ? [String(k)] : []));
        return t;
      }), { now: NOW }).patterns.length;
    }).filter((n) => n > 0);
    expect(fooled.length).toBeLessThanOrEqual(3);
  }, 120_000);

  /** Customers, some with one order and some with many, and what these are like. */
  const holders = (one: () => Record<string, string>, most = 15) => Array.from({ length: 300 }, (_, i) => {
    const orders = Array.from({ length: 1 + Math.floor(random() * most) }, one);
    const values: Record<string, string[]> = { tier: yes(orders.length / most / 2) };
    for (const o of orders) for (const [what, value] of Object.entries(o)) values[what] = [...new Set([...(values[what] ?? []), value])];
    return thing(i, { values, sizes: { "<customer": orders.length } });
  });

  it("is not fooled by those who have more orders, and so more of all that orders are", () => {
    for (const often of [0.1, 0.3]) {
      expect(shown(() => holders(() => ({ "<customer/late": yes(often)[0], "<customer/refunded": yes(often)[0] })))).toBeLessThanOrEqual(6);
    }
    // What truly goes together is found all the same.
    expect(shown(() => holders(() => {
      const late = random() < 0.1;
      return { "<customer/late": late ? "yes" : "no", "<customer/refunded": yes(late ? 0.6 : 0.05)[0] };
    }), { about: "<customer/refunded" })).toBeGreaterThanOrEqual(0.9 * WORLDS);
  }, 120_000);

  it.each([1, 2, 3])("is not fooled by meetings of a boss and %i of 12 members, who have tastes", (members) => {
    expect(shown(() => {
      const tastes = Array.from({ length: 12 }, () => [random(), random()]);
      return Array.from({ length: 400 }, (_, i) => {
        const who = [...new Set(Array.from({ length: members }, () => Math.floor(random() * 12)))];
        const [phone, office] = [0, 1].map((k) => who.reduce((a, w) => a + tastes[w][k], 0) / who.length);
        return thing(i, { values: { channel: yes(phone), place: yes(office) }, groups: { attendee: ["boss", ...who.map((w) => `m${w}`)] } });
      });
    })).toBeLessThanOrEqual(6);
  }, 120_000);

  it("finds what follows a link too, though that is a group", () => {
    expect(shown(() => Array.from({ length: 300 }, (_, i) => {
      const dhl = i % 2 === 1;
      const t = thing(i, { groups: { carrier: dhl ? "dhl" : "ups" } });
      const late = random() < (dhl ? 0.7 : 0.1);
      t.values = { carrier: [dhl ? "dhl" : "ups"], late: [String(late)] };
      if (dhl) t.changes.push({ what: "carrier", value: "dhl", at: t.born + DAY });
      if (late) t.changes.push({ what: "late", value: "true", at: t.born + DAY * (1 + random() * 5) });
      return t;
    }), { within: 7, about: "late" })).toBeGreaterThanOrEqual(0.9 * WORLDS);
  }, 60_000);

  it("does not take what nobody wrote for a no", () => {
    const some = (t: Thing, what: string, chance: number) => {
      if (random() >= chance) return;
      t.values[what] = ["true"];
      t.changes.push({ what, value: "true", at: t.born + DAY * (1 + random() * 5) });
    };
    expect(shown(() => Array.from({ length: 400 }, (_, i) => {
      const t = thing(i, {});
      if (i % 2) for (const what of ["gift", "insured"]) some(t, what, 0.5);
      return t;
    }), { within: 7 })).toBe(0);
  });

  it("finds it also if a few belong to a group and most to none, and says it once with nothing named", () => {
    seed = 1;
    const things = Array.from({ length: 400 }, (_, i) => thing(i, { values: { late: [i % 3 ? "no" : "yes"], refunded: yes(i % 3 ? 0.1 : 0.8) }, groups: (i < 2 ? { campaign: "x" } : {}) as Record<string, string> }));
    expect(patterns(things, { now: NOW }).patterns).toHaveLength(1);
    // One that is the same as a third thing goes with that too.
    for (const t of things) t.values.warehouse = [t.values.late[0] === "yes" ? "north" : "south"];
    expect(patterns(things, { now: NOW, about: "refunded" }).patterns.map((p) => p.through[0].what).sort()).toEqual(["late", "warehouse"]);
  });

  it("would be fooled if it did not know who belongs together", () => {
    seed = 1;
    const fooled = Array.from({ length: 20 }, () => patterns(noise({ per: 20 }).map((t) => ({ ...t, groups: {} })), { now: NOW }));
    expect(fooled.filter((f) => f.patterns.length > 0)).toHaveLength(20);
  });

  it("finds what is there, of 100 and 100, and says it once", () => {
    seed = 1;
    const found = worlds({ n: 200, predicates: 70 }, { about: "refunded" }, (things) => things.forEach((t, i) => {
      t.values.late = [i % 2 ? "yes" : "no"];
      t.values.refunded = yes(i % 2 ? 0.6 : 0.2);
    }));
    expect(found[0].pairs).toBeGreaterThan(300);
    expect(found.filter((f) => f.patterns.some(late)).length).toBeGreaterThanOrEqual(0.9 * WORLDS);
    expect(found.filter((f) => f.patterns.filter(late).length > 1)).toEqual([]);
    const p = found.flatMap((f) => f.patterns).find(late)!;
    expect(p).toMatchObject({ shape: "with", where: { value: "yes" }, among: 100, others: 100, through: [] });
  });

  it("takes two patterns for one only if each says what the other does not", () => {
    // One cohort has more of A, the other of B; some of the second have C, so that B is not the rest of A.
    const counts = [[160, 40, 0], [60, 120, 20]];
    const things = Array.from({ length: 400 }, (_, i): Thing => {
      const k = Math.floor(i / 2);
      const [a, b] = counts[i % 2];
      const nth = (k * 77) % 200;
      return { id: `t${i}`, born: NOW - DAY * (400 - i), changes: [], groups: {}, values: { cohort: [i % 2 ? "two" : "one"], outcome: [nth < a ? "A" : nth < a + b ? "B" : "C"] } };
    });
    const told = patterns(things, { now: NOW, about: "outcome" }).patterns.map((p) => [p.where.value, p.goes.value].sort().join());
    expect(told).toEqual(expect.arrayContaining(["A,one", "B,two"]));
  });

  it("finds what follows, against others of the same age", () => {
    seed = 1;
    const found = worlds({ n: 200, predicates: 2, events: 12 }, { about: "refunded", within: 7 }, (things) => things.forEach((t, i) => {
      const at = t.born + DAY * (1 + random() * 20);
      t.values.late = [String(i % 2 === 1)];
      if (i % 2) t.changes.push({ what: "late", value: "true", at });
      const then = at + DAY * random() * 7;
      if (random() < (i % 2 ? 0.6 : 0.2) && then <= NOW) t.changes.push({ what: "refunded", value: "true", at: then });
      t.values.refunded = [String(t.changes.some((c) => c.what === "refunded"))];
    }));
    expect(found.filter((f) => f.patterns.some((p) => p.shape === "then" && p.where.what === "late")).length).toBeGreaterThanOrEqual(0.9 * WORLDS);
  });

  it("names a third thing that makes both", () => {
    seed = 1;
    const found = worlds({}, { about: "refunded" }, (things) => things.forEach((t, i) => {
      t.values.warehouse = [i % 2 ? "north" : "south"];
      t.values.late = yes(i % 2 ? 0.8 : 0.1);
      t.values.refunded = yes(i % 2 ? 0.8 : 0.1);
    })).flatMap((f) => f.patterns).filter(late);
    expect(found.length).toBeGreaterThanOrEqual(0.9 * WORLDS);
    expect(found.filter((p) => !p.through.some((z) => z.what === "warehouse"))).toEqual([]);
  });

  it("leaves out what the ontology makes so", () => {
    seed = 1;
    const things = noise({});
    for (const [i, t] of things.entries()) t.values.paid = t.values.closed = [i % 2 ? "yes" : "no"];
    const look = { now: NOW, about: "paid" };
    expect(patterns(things, look).patterns).toHaveLength(1);
    expect(patterns(things, { ...look, made: (a, b) => a === "paid" || b === "paid" }).patterns).toEqual([]);
  });
});

let n = 0;
/** What else it sells. Of too few things one cannot tell what is bought together from who buys more. */
const OTHERS = ["lamp", "soap", "rug", "vase", "clock", "towel", "book", "pen"];
/** A shop with 200 customers and an order of each, of which those that came late were refunded more often. */
async function shop(customers = 200, each = 1) {
  seed = 3;
  const now = Date.now();
  const stub = env.SHARD.get(env.SHARD.idFromName(`patterns-${n++}`));
  const s = client(stub);
  await s.defineOntology({
    types: ["agent", "staff", "order"],
    entities: { customer: { name: "full_name", refuses: "no_habit" }, item: { name: "title" }, visit: { habits: false } },
    predicates: {
      full_name: { domain: "customer", kind: "string" }, no_habit: { domain: "customer", kind: "string", cardinality: "many" }, tier: { domain: "customer", kind: "string" },
      customer: { domain: "order", kind: "ref", range: "customer" }, channel: { domain: "order", kind: "string" },
      late: { domain: "order", kind: "boolean" }, refunded: { domain: "order", kind: "boolean" }, note: { domain: "order", kind: "string" },
      item: { domain: "order", kind: "ref", range: "item", cardinality: "many" }, title: { domain: "item", kind: "string" }, category: { domain: "item", kind: "string" },
      reason: { domain: "visit", kind: "string" },
    },
  });
  await s.transact([{ op: "entity", id: "bot", type: "agent" }, { op: "entity", id: "mia", type: "staff" }, ...["machine", "filter", ...OTHERS].flatMap((id) => [{ op: "entity" as const, id, type: "item" },
    ...[["title", `The ${id}`], ["category", id === "machine" || id === "filter" ? "coffee" : "home"]].map(([predicate, value]) => ({ op: "assert" as const, subject: id, predicate, value, validFrom: 1 }))])]);
  for (let c = 0; c < customers; c += 50) {
    await s.transact(Array.from({ length: Math.min(50, customers - c) }, (_, i) => c + i).flatMap((i) => {
      const born = now - DAY * (20 + random() * 300);
      const machine = i % 2 === 1;
      const set = (subject: string, predicate: string, value: unknown, at = born) => ({ op: "assert" as const, subject, predicate, value, validFrom: Math.round(at) });
      return [{ op: "entity" as const, id: `c${i}`, type: "customer" }, set(`c${i}`, "full_name", `Name ${i}`), set(`c${i}`, "tier", random() < 0.3 ? "gold" : "none"),
        ...Array.from({ length: each }, (_, o) => `o${i}-${o}`).flatMap((id) => {
          const late = random() < 0.5;
          const refunded = random() < (late ? 0.7 : 0.15);
          return [{ op: "entity" as const, id, type: "order" }, set(id, "customer", `c${i}`), set(id, "channel", random() < 0.4 ? "app" : "phone"), set(id, "note", `note ${id}`),
            set(id, "late", false), set(id, "refunded", false), ...(late ? [set(id, "late", true, born + 3 * DAY)] : []), ...(refunded ? [set(id, "refunded", true, born + 5 * DAY)] : []),
            ...(machine ? [set(id, "item", "machine")] : []), ...(random() < (machine ? 0.7 : 0.15) ? [set(id, "item", "filter")] : []), ...OTHERS.filter(() => random() < 0.3).map((item) => set(id, "item", item))];
        })];
    }));
  }
  return { s, stub };
}

describe("patterns over a store", () => {
  it("tells what goes with what, what follows, and what is bought together", async () => {
    const { s } = await shop();
    const p = await s.patterns({ type: "order", about: "refunded", within: 7 });
    expect(p.patterns.map((x) => [x.shape, x.where.what, x.where.value, x.goes.value])).toEqual(expect.arrayContaining([["with", "late", "true", "true"], ["then", "late", "true", "true"]]));
    expect(p.patterns.every((x) => x.where.what === "late")).toBe(true);
    const [first] = p.patterns;
    expect([first.ids.length, first.but.length]).toEqual([5, 5]);
    expect(p.text).toMatch(/of \d+ with late yes, \d+ have refunded yes; of the \d+ others \d+\n/);
    expect(p.text).toMatch(/came to refunded yes within 7 days; of as many others of the same age/);
    expect(p.notes.join()).toMatch(/more than 50 different values: note/);
    expect(p).toMatchObject({ things: 200, omitted: 0 });
    // Of a customer: by way of their orders.
    const bought = await s.patterns({ type: "customer", about: "<customer/item" });
    expect(bought.patterns.map((x) => [x.where, x.goes].map((y) => y.name).sort())).toEqual([["The filter", "The machine"]]);
    // It is not of any one customer, nor does it say that machines are coffee.
    const all = await s.patterns({ type: "order" });
    expect(all.patterns.flatMap((x) => [x.where.what, x.goes.what])).not.toContain("customer");
    expect(all.patterns.filter((x) => x.where.what.startsWith("item") && x.goes.what.startsWith("item/"))).toEqual([]);
    expect(await s.patterns({ type: "order", limit: 1 })).toMatchObject({ patterns: [{}], omitted: all.patterns.length - 1 });
  });

  it("says so when there is nothing, and what may be asked", async () => {
    const { s } = await shop(20);
    const p = await s.patterns({ type: "order", about: "refunded" });
    expect(p.patterns).toEqual([]);
    expect(p.text).toMatch(/^No pattern among 20 of type order: \d+ pairs/);
    await expect(s.patterns({ type: "order", about: "colour" })).rejects.toThrow(/there is channel, .*refunded/);
    // What is over for all may still have followed something.
    const refunds = await s.recall({ predicate: "refunded" });
    await s.transact(refunds.map((f) => ({ op: "retract" as const, subject: f.subject, predicate: "refunded", validFrom: Date.now() - 1000 })) as never);
    await expect(s.patterns({ type: "order", about: "refunded" })).rejects.toThrow(/nothing to count is known of "refunded"/);
    expect((await s.patterns({ type: "order", about: "refunded", within: 7 })).patterns).toEqual([]);
    await expect(s.patterns({ type: "order", about: "colour", within: 7 })).rejects.toThrow(/nothing to count/);
    await expect(s.patterns({ type: "thing" })).rejects.toThrow(/unknown type/);
    await expect(s.patterns({ type: "visit" })).rejects.toThrow(/lets nobody count/);
    await expect(s.patterns({ type: "order", within: 0 })).rejects.toThrow(/within/);
  });

  it("leaves out what an event or a policy makes so", async () => {
    const { s } = await shop();
    await s.definePolicy({ id: "refund", action: "refund", effect: "allow", when: [{ subject: "$target", predicate: "late", op: "eq", value: true }], effects: [{ op: "assert", subject: "$target", predicate: "refunded" }] } as never);
    expect((await s.patterns({ type: "order", about: "refunded", within: 7 })).patterns).toEqual([]);
  });

  it("takes what the policies of one action write, or are judged by, for no discovery", async () => {
    const { s } = await shop();
    const target = { op: "assert", subject: "$target" };
    await s.definePolicy({ id: "both", action: "refund", effect: "allow", effects: [{ ...target, predicate: "refunded" }, { ...target, predicate: "late" }] } as never);
    expect((await s.patterns({ type: "order", about: "refunded" })).patterns).toEqual([]);
    const other = await shop();
    expect((await other.s.patterns({ type: "order", about: "refunded" })).patterns).not.toEqual([]);
    await other.s.definePolicy({ id: "may", action: "refund", effect: "allow", effects: [{ ...target, predicate: "refunded" }] } as never);
    await other.s.definePolicy({ id: "not", action: "refund", effect: "deny", when: [{ subject: "$target", predicate: "late", op: "eq", value: false }] } as never);
    expect((await other.s.patterns({ type: "order", about: "refunded" })).patterns).toEqual([]);
  });

  it("says of what is over that it came, whatever ended it", async () => {
    for (const real of [false, true]) {
      const s = client(env.SHARD.get(env.SHARD.idFromName(`patterns-${n++}`)));
      seed = 5;
      const now = Date.now();
      await s.defineOntology({ types: ["order"], entities: {}, predicates: { held: { domain: "order", kind: "boolean" }, refunded: { domain: "order", kind: "boolean" }, shelf: { domain: "order", kind: "string" } } });
      for (let k = 0; k < 8; k++) {
        await s.transact(Array.from({ length: 50 }, (_, i) => k * 50 + i).flatMap((i) => {
          const born = Math.round(now - DAY * (30 + random() * 200));
          const held = i % 2 === 1;
          const refunded = random() < (real ? (held ? 0.7 : 0.15) : 0.4);
          const set = (predicate: string, value: unknown, day: number, until?: number) => ({ op: "assert" as const, subject: `o${i}`, predicate, value, validFrom: born + day * DAY, ...(until !== undefined && { validTo: born + until * DAY }) });
          return [{ op: "entity" as const, id: `o${i}`, type: "order" }, set("refunded", false, 0), ...(refunded ? [set("refunded", true, 4)] : []),
            set("held", false, 0), ...(held ? [set("held", true, 1, !real && refunded ? undefined : 10)] : []),
            // Seldom enough not to count as too much.
            ...(i < 49 ? [set("shelf", `s${i}`, 2)] : [])];
        }));
      }
      const { patterns: found } = await s.patterns({ type: "order", about: "refunded", within: 7 });
      expect(found.filter((p) => p.shape === "then").map((p) => p.where.what)).toEqual(real ? ["held"] : []);
      // Nor is what a policy lets an event write a discovery.
      if (!real) continue;
      await s.defineOntology({ entities: {}, predicates: {}, events: { payback: { description: "money given back", fields: { order: { kind: "ref", type: "order" } }, about: "order", facts: [{ subject: "$order", predicate: "refunded", value: true }] } } } as never);
      await s.definePolicy({ id: "back", action: "back", effect: "allow", when: [{ subject: "$target", predicate: "held", op: "eq", value: true }], effects: [{ op: "claim", subject: "*", predicate: "payback" }] } as never);
      expect((await s.patterns({ type: "order", about: "refunded", within: 7 })).patterns).toEqual([]);
    }
  });

  it("does not count what is over, nor an order for whom it was taken from", async () => {
    const s = client(env.SHARD.get(env.SHARD.idFromName(`patterns-${n++}`)));
    const now = Date.now();
    const ref = { kind: "ref" as const, range: "customer" };
    await s.defineOntology({ types: ["order"], entities: { customer: {} }, predicates: {
      customer: { domain: "order", ...ref }, late: { domain: "order", kind: "boolean" }, constructor: { domain: "customer", kind: "string" as const },
      tier: { domain: "customer", kind: "string" }, tag: { domain: "customer", kind: "string", cardinality: "many" },
    } });
    for (let k = 0; k < 4; k++) {
      await s.transact(Array.from({ length: 50 }, (_, i) => k * 50 + i).flatMap((i) => {
        const at = now - DAY * (100 + i);
        const gold = i % 2 === 1;
        const set = (subject: string, predicate: string, value: unknown, validFrom = at, validTo?: number) => ({ op: "assert" as const, subject, predicate, value, validFrom, ...(validTo !== undefined && { validTo }) });
        return [{ op: "entity" as const, id: `c${i}`, type: "customer" }, { op: "entity" as const, id: `o${i}`, type: "order" }, set(`c${i}`, "tier", gold ? "gold" : "none"), set(`c${i}`, "constructor", "x"),
          set(`c${i}`, "tag", gold ? "trial" : "paid", at, now - 30 * DAY), set(`o${i}`, "late", gold), set(`o${i}`, "customer", `c${i}`)];
      }));
    }
    const tier = { type: "customer", about: "tier" };
    expect((await s.patterns(tier)).patterns.flatMap((p) => [p.where.what, p.goes.what])).toEqual(["<customer/late", "tier"]);
    await expect(s.patterns({ type: "customer", about: "tag" })).rejects.toThrow(/there is/);
    await s.defineOntology({ entities: { customer: {} }, predicates: {} });
    for (let k = 0; k < 4; k++) await s.transact(Array.from({ length: 50 }, (_, i) => ({ op: "assert" as const, subject: `o${k * 50 + i}`, predicate: "customer", value: "c0", validFrom: now - DAY })));
    expect((await s.patterns(tier)).patterns).toEqual([]);
  });

  it("counts for a reader what they may read, and nothing that was erased", async () => {
    const { s, stub } = await shop();
    const bot = client(stub, "bot");
    const ask = { type: "order", about: "refunded" };
    await expect(bot.patterns(ask)).rejects.toThrow(/there is nothing/);
    const may = (predicate: string) => s.definePolicy({ id: predicate, action: "read", effect: "allow", reads: [{ subject: "*", predicate }] } as never);
    await may("refunded");
    await may("channel");
    expect((await bot.patterns(ask)).patterns).toEqual([]);
    await may("late");
    expect((await bot.patterns(ask)).patterns).toMatchObject([{ where: { what: "late" } }]);
    const before = (await s.patterns(ask)).patterns[0];
    await s.definePolicy({ id: "e", action: "erase", effect: "allow" } as never);
    const [gone] = before.ids;
    const [{ factId }] = await s.recall({ subject: gone, predicate: "late" });
    const what = { actor: "mia", facts: [factId] };
    await s.erase({ ...what, plan: (await s.erasure(what)).plan, reason: "asked" });
    const after = (await s.patterns(ask)).patterns[0];
    expect(after.ids).not.toContain(gone);
    expect(after.holds + after.but.length).not.toBe(before.holds + before.but.length);
  });

  it("is quick over 20,000 facts", async () => {
    const { s, stub } = await shop(500, 5);
    await s.definePolicy({ id: "r", action: "read", effect: "allow", reads: [{ subject: "*", predicate: "*" }] } as never);
    for (const [who, c] of [["all", s], ["a reader", client(stub, "bot")]] as const) {
      for (const ask of [{ type: "order", about: "refunded" }, { type: "order", within: 7 }, { type: "customer" }]) {
        const start = performance.now();
        const p = await c.patterns(ask);
        const ms = Math.round(performance.now() - start);
        console.log("patterns,", who, JSON.stringify(ask), `${p.things} things, ${p.pairs} pairs, ${ms} ms`);
        expect(ms).toBeLessThan(5000);
      }
    }
  }, 60_000);
});
