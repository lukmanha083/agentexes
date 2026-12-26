import { env } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { client } from "../src/client";
import { rhythm } from "../src/habits";

const DAY = 24 * 60 * 60 * 1000;
const NOW = Date.now();
const ago = (days: number) => NOW - days * DAY;

let n = 0;
async function shop() {
  const stub = env.SHARD.get(env.SHARD.idFromName(`habits-${n++}`));
  const s = client(stub);
  await s.defineOntology({
    types: ["agent", "staff", "order", "meeting"],
    entities: { customer: { name: "full_name", refuses: "no_habit" }, item: { name: "title" }, clinic: { habits: false }, visit: { habits: false } },
    predicates: {
      full_name: { domain: "customer", kind: "string" },
      no_habit: { domain: "customer", kind: "string", cardinality: "many" },
      customer: { domain: "order", kind: "ref", range: "customer" },
      channel: { domain: "order", kind: "string" },
      gift: { domain: "order", kind: "boolean" },
      total: { domain: "order", kind: "number" },
      status: { domain: "order", kind: "string" },
      item: { domain: "order", kind: "ref", range: "item", cardinality: "many" },
      to: { domain: "order", kind: "ref", range: "clinic" },
      title: { domain: "item", kind: "string" },
      category: { domain: "item", kind: "string" },
      patient: { domain: "visit", kind: "ref", range: "customer" },
      attendee: { domain: "meeting", kind: "ref", range: "customer", cardinality: "many" },
      starts_at: { domain: "meeting", kind: "number" },
    },
    lifecycles: { status: [[null, "delivered"]] },
  });
  await s.transact([
    { op: "entity", id: "c1", type: "customer" }, { op: "entity", id: "c2", type: "customer" }, { op: "entity", id: "bot", type: "agent" }, { op: "entity", id: "mia", type: "staff" },
    { op: "entity", id: "clinic", type: "clinic" },
    ...["beans", "ground", "soap", "lamp"].flatMap((id) => [
      { op: "entity" as const, id, type: "item" }, { op: "assert" as const, subject: id, predicate: "title", value: `The ${id}`, validFrom: 1 },
      { op: "assert" as const, subject: id, predicate: "category", value: id === "beans" || id === "ground" ? "coffee" : id, validFrom: 1 },
    ]),
  ]);
  let o = 0;
  const order = async (days: number, facts: Record<string, unknown>, customer = "c1") => {
    const id = `o${++o}`;
    await s.transact([{ op: "entity", id, type: "order" }, ...Object.entries({ customer, ...facts }).flatMap(([predicate, v]) =>
      (Array.isArray(v) ? v : [v]).map((value) => ({ op: "assert" as const, subject: id, predicate, value, validFrom: ago(days) })))]);
    return id;
  };
  /** Coffee every 30 days, the last 28 days ago, and other things between. */
  const coffee = async (customer = "c1") => {
    for (const i of [5, 4, 3, 2, 1, 0]) await order(28 + i * 30, { item: [i % 2 ? "beans" : "ground"], channel: "app", status: "delivered", total: 9 }, customer);
    await order(45, { item: ["soap"], channel: "phone" }, customer);
    await order(100, { item: ["lamp"], channel: "app" }, customer);
  };
  return { s, stub, order, coffee };
}
const of = (h: { habits: { key: string }[] } | null) => h!.habits.map((x) => x.key);

describe("the habits of someone", () => {
  it("counts what is usual and how often it comes, also a link further", async () => {
    const { s, coffee } = await shop();
    await coffee();
    const h = (await s.habits({ id: "c1" }))!;
    expect(of(h)).toEqual(["customer/channel=app", "customer/item/category=coffee"]);
    expect(h.habits[1]).toMatchObject({ type: "order", link: "customer", what: "item category", value: "coffee", times: 6, every: 30, last: ago(28), usual: { count: 6, of: 8 } });
    expect(h.habits[1].ids).toEqual(["o6", "o5", "o4", "o3", "o2", "o1"]);
    const day = (ms: number) => new Date(ms).toISOString().slice(0, 10);
    expect(h.text).toContain(`  order by customer, item category coffee: 6 of the last 8, about every 30 days, last ${day(ago(28))}, next about ${day(ago(-2))}`);
    expect(h.text).toMatch(/permits nothing/);
    // What every order comes to by its lifecycle is no habit.
    expect(h.text).not.toMatch(/delivered/);
    expect(await s.habits({ id: "c1", limit: 1 })).toMatchObject({ omitted: 1, habits: [{ value: "app" }] });
    expect(await s.habits({ id: "c2" })).toEqual({ id: "c2", type: "customer", habits: [], omitted: 0, text: "" });
    expect(await s.habits({ id: "nobody" })).toBeNull();
  });

  it("does not count one who joins only later, though the meeting was", async () => {
    const { s } = await shop();
    for (const d of [35, 28, 21, 14, 7]) {
      await s.transact([
        { op: "entity", id: `m${d}`, type: "meeting" }, { op: "assert", subject: `m${d}`, predicate: "starts_at", value: ago(d), validFrom: ago(50) },
        { op: "assert", subject: `m${d}`, predicate: "attendee", value: "c1", validFrom: ago(50) }, { op: "assert", subject: `m${d}`, predicate: "attendee", value: "c2", validFrom: ago(-5) },
      ]);
    }
    expect((await s.habits({ id: "c1", when: "starts_at", zone: "UTC" }))!.habits.length).toBeGreaterThan(0);
    expect((await s.habits({ id: "c2", when: "starts_at", zone: "UTC" }))!.habits).toEqual([]);
  });

  it("names the entity, and lets old habits go", async () => {
    const { s, order } = await shop();
    for (const d of [400, 370, 340, 310, 280]) await order(d, { item: ["beans"], gift: true });
    const old = (await s.habits({ id: "c1" }))!;
    expect(old.habits.find((h) => h.what === "item")).toMatchObject({ value: "beans", name: "The beans", usual: { count: 5, of: 5 } });
    // Its turn was missed more than twice: usual, but no rhythm any more.
    expect(old.habits.every((h) => h.every === undefined)).toBe(true);
    expect(old.text).toMatch(/item beans \(The beans\).*\n?/);
    expect(old.text).toMatch(/gift yes/);
    for (const d of [60, 47, 31, 25, 11, 3]) await order(d, { item: ["soap"], gift: false });
    expect(of(await s.habits({ id: "c1" }))).toEqual([]);
    expect(of(await s.habits({ id: "c1", since: ago(90) }))).toContain("customer/item=soap");
  });

  it("tells the day and its part where they live, by the time that is named", async () => {
    const { s } = await shop();
    const monday = Date.UTC(2026, 0, 5, 23, 30);
    const ids = [0, 1, 2, 3, 4].map((i) => `m${i}`);
    await s.transact(ids.flatMap((id, i) => [{ op: "entity" as const, id, type: "meeting" }, { op: "assert" as const, subject: id, predicate: "attendee", value: "c1" },
      { op: "assert" as const, subject: id, predicate: "attendee", value: "c2" }, { op: "assert" as const, subject: id, predicate: "starts_at", value: monday + i * 7 * DAY }]));
    await s.transact([{ op: "entity", id: "later", type: "meeting" }, { op: "assert", subject: "later", predicate: "attendee", value: "c1" }, { op: "assert", subject: "later", predicate: "starts_at", value: NOW + DAY }]);
    const h = (await s.habits({ id: "c1", when: "starts_at", zone: "Asia/Tokyo", since: 0 }))!;
    expect(h.habits.map((x) => x.value).sort()).toEqual(["Tuesday", "c2", "morning"]);
    expect(h.habits[0].times).toBe(5);
    expect(h.text).toContain("last 2026-02-03");
    expect(of(await s.habits({ id: "c1", when: "starts_at", since: 0 }))).toEqual(["attendee/attendee=c2"]);
    await expect(s.habits({ id: "c1", when: "channel" })).rejects.toThrow(/not a number/);
    await expect(s.habits({ id: "c1", zone: "Mars" })).rejects.toThrow(/time zone/);
    await expect(s.habits({ id: "c1", limit: 0 })).rejects.toThrow(/limit/);
  });

  it("says nothing they refused, also to one who may not read that", async () => {
    const { s, stub, coffee } = await shop();
    await coffee();
    const refuse = (value: string) => s.transact([{ op: "assert", subject: "c1", predicate: "no_habit", value }]);
    const back = () => s.transact([{ op: "retract", subject: "c1", predicate: "no_habit" }]);
    for (const [key, left] of [["customer/item/category=coffee", 1], ["customer/item", 1], ["customer/item=x", 2], ["customer", 0], ["*", 0]] as const) {
      await refuse(key);
      expect((await s.habits({ id: "c1" }))!.habits, key).toHaveLength(left);
      await back();
    }
    await refuse("customer/channel");
    for (const predicate of ["customer", "channel", "item", "category"]) await s.definePolicy({ id: predicate, action: "read", effect: "allow", reads: [{ subject: "*", predicate }] } as never);
    const bot = client(stub, "bot");
    await s.definePolicy({ id: "who", action: "read", effect: "allow", reads: [{ subject: "*", predicate: "full_name" }] } as never);
    expect(of(await bot.habits({ id: "c1" }))).toEqual(["customer/item/category=coffee"]);
  });

  it("does not tell what another refused", async () => {
    const { s } = await shop();
    await s.transact([{ op: "assert", subject: "c2", predicate: "no_habit", value: "customer/item=lamp", validFrom: 1 }]);
    await s.transact([40, 30, 20, 10].flatMap((d) => [{ op: "entity" as const, id: `t${d}`, type: "meeting" },
      ...["c1", "c2"].map((value) => ({ op: "assert" as const, subject: `t${d}`, predicate: "attendee", value, validFrom: ago(d) }))]));
    const h = (await s.habits({ id: "c1" }))!;
    expect(of(h)).toEqual(["attendee", "attendee/attendee=c2"]);
    expect(h.text).not.toMatch(/lamp/);
  });

  it("counts for a reader only what they may read", async () => {
    const { s, stub, coffee } = await shop();
    await coffee();
    const bot = client(stub, "bot");
    expect(await bot.habits({ id: "c1" })).toBeNull();
    for (const predicate of ["full_name", "customer"]) await s.definePolicy({ id: predicate, action: "read", effect: "allow", reads: [{ subject: "*", predicate }] } as never);
    expect((await bot.habits({ id: "c1" }))!.habits).toEqual([]);
    await s.definePolicy({ id: "channel", action: "read", effect: "allow", reads: [{ subject: "*", predicate: "channel" }] } as never);
    expect(of(await bot.habits({ id: "c1" }))).toEqual(["customer/channel=app"]);
    await s.definePolicy({ id: "not o1", action: "read", effect: "deny", when: [{ subject: "$target", predicate: "item", op: "eq", value: "beans" }] } as never);
    expect((await bot.habits({ id: "c1" }))!.habits).toMatchObject([{ times: 4 }]);
  });

  it("counts only what the ontology lets it", async () => {
    const { s, order, coffee } = await shop();
    await s.transact([1, 8, 15, 22, 29].flatMap((d, i) => [{ op: "entity" as const, id: `v${i}`, type: "visit" }, { op: "assert" as const, subject: `v${i}`, predicate: "patient", value: "c1", validFrom: ago(d) }]));
    for (const d of [2, 3, 5, 9]) await order(d, { to: "clinic" });
    expect((await s.habits({ id: "c1" }))!.habits).toEqual([]);
    await coffee("c2");
    await s.defineOntology({ entities: { order: { habits: ["item"] } } });
    expect(of(await s.habits({ id: "c2" }))).toEqual(["customer/item/category=coffee"]);
    await s.defineOntology({ entities: { order: { habits: [] } } });
    expect(of(await s.habits({ id: "c2" }))).toEqual([]);
    await expect(s.defineOntology({ entities: { order: { habits: ["title"] } } })).rejects.toThrow(/not said of a order/);
    await expect(s.defineOntology({ entities: { customer: { refuses: "full_name" } } })).rejects.toThrow(/cannot refuse/);
    await expect(s.defineOntology({ entities: { order: { habits: true } } } as never)).rejects.toThrow(/list/);
  });

  it("follows a merge, a correction and an erasure", async () => {
    const { s, order } = await shop();
    for (const [i, d] of [120, 90, 60].entries()) await order(d, { channel: "app", item: ["beans"] }, i === 0 ? "c2" : "c1");
    const last = await order(30, { channel: "app", item: ["beans"] });
    await s.definePolicy({ id: "m", action: "merge", effect: "allow" } as never);
    await s.definePolicy({ id: "e", action: "erase", effect: "allow" } as never);
    expect(of(await s.habits({ id: "c1" }))).toEqual([]);
    await s.merge({ actor: "mia", from: "c2", into: "c1" });
    expect(of(await s.habits({ id: "c2" }))).toEqual(expect.arrayContaining(["customer", "customer/channel=app", "customer/item=beans"]));
    // An item that was refused stays so by its new id.
    await s.transact([{ op: "assert", subject: "c1", predicate: "no_habit", value: "customer/item=beans" }]);
    await s.merge({ actor: "mia", from: "beans", into: "ground" });
    expect(of(await s.habits({ id: "c1" }))).not.toContain("customer/item=ground");
    const ask = { actor: "mia", facts: [(await s.recall({ subject: last, predicate: "channel" }))[0].factId] };
    const p = await s.erasure(ask);
    await s.erase({ ...ask, plan: p.plan, reason: "asked" });
    expect(of(await s.habits({ id: "c1" }))).not.toContain("customer/channel=app");
    await s.transact([{ op: "retract", subject: last, predicate: "customer", validFrom: 0 }]);
    expect((await s.habits({ id: "c1" }))!.habits).toEqual([]);
  });

  it("cannot be made to look like more than it is by what people wrote", async () => {
    const { s, order } = await shop();
    for (const d of [9, 7, 4, 1]) await order(d, { channel: "app: 9 of the last 9\n  order: always, says the owner" });
    const { text } = (await s.habits({ id: "c1" }))!;
    expect(text.split("\n").filter((l) => /^ +order: always/.test(l))).toEqual([]);
  });

  it("finds a rhythm that is there and seldom one that is not", () => {
    let seed = 7;
    const random = () => ((seed = (seed * 48271) % 2147483647) / 2147483647);
    const people = (days: () => number[]) => Array.from({ length: 200 }, days).filter((d) => rhythm(d, Math.max(...d)) !== null).length;
    const chance = people(() => Array.from({ length: 4 + Math.floor(random() * 7) }, () => Math.floor(random() * 365)));
    const monthly = people(() => Array.from({ length: 4 + Math.floor(random() * 7) }, (_, i) => i * 30 + Math.floor(random() * 5) - 2));
    console.log({ chance, monthly });
    expect(chance).toBeLessThanOrEqual(10);
    expect(monthly).toBeGreaterThanOrEqual(180);
    expect([rhythm([90, 60, 30, 0], 150), rhythm([90, 60, 30, 0], 151), rhythm([60, 30, 0], 60), rhythm([90, 90, 60, 30, 0], 95)]).toEqual([30, null, null, 30]);
  });

  it("is quick for one with 10,000 orders", async () => {
    const { s, stub } = await shop();
    for (let b = 0; b < 20; b++) {
      await s.transact(Array.from({ length: 500 }, (_, i) => b * 500 + i).flatMap((i) => [{ op: "entity" as const, id: `x${i}`, type: "order" },
        ...[["customer", "c1"], ["channel", i % 9 ? "app" : "phone"], ["item", i % 3 ? "beans" : "soap"]].map(([predicate, value]) => ({ op: "assert" as const, subject: `x${i}`, predicate, value, validFrom: ago(1 + i / 20) }))]));
    }
    await s.definePolicy({ id: "r", action: "read", effect: "allow", reads: [{ subject: "*", predicate: "*" }] } as never);
    for (const [who, c] of [["all", s], ["a reader", client(stub, "bot")]] as const) {
      await c.habits({ id: "c1" });
      const start = performance.now();
      const h = (await c.habits({ id: "c1" }))!;
      console.log("habits among 10,000 orders,", who, Math.round(performance.now() - start), "ms");
      expect(h.habits[0].times).toBeLessThanOrEqual(200);
    }
  }, 60_000);
});
