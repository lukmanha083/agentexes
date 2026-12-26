import { env, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { client } from "../src/client";
import { catalog, dropRows, makeTables, meaningOf, measure, putLinks, putRows, type Answer, type Link, type Meaning, type Model, type Question } from "../src/measures";
import type { Sql, SqlValue } from "../src/sql";

// Three made-up systems that share no id: a shop, the accounts, the support desk.

const ONTOLOGY = {
  types: ["customer", "order", "ticket", "item"],
  predicates: {
    customer: { domain: "order", kind: "ref", range: "customer" }, item: { domain: "order", kind: "ref", range: "item" },
    amount: { domain: "order", kind: "number" }, placed_at: { domain: "order", kind: "number" }, status: { domain: "order", kind: "string" }, gift: { domain: "order", kind: "boolean" },
    email: { domain: "customer", kind: "string" }, category: { domain: "item", kind: "string" },
    city: { domain: "customer", kind: "string" }, plan: { domain: "customer", kind: "string" }, agent: { domain: "customer", kind: "ref", range: "staff" },
    asked_by: { domain: "ticket", kind: "ref", range: "customer" }, opened_at: { domain: "ticket", kind: "number" },
    region: { domain: "staff", kind: "string" },
    tags: { domain: "customer", kind: "string", cardinality: "many" }, address: { domain: "customer", kind: "json" },
  },
} as const;
const byCustomer = { customer: "customer", city: "customer/city", plan: "customer/plan", region: "customer/agent/region" };
const MODEL: Model = {
  tables: {
    "shop.orders": { of: "order", id: "no", columns: { customer: "cust", item: "sku", amount: { from: "total", times: 100 }, placed_at: { from: "date", time: true }, status: { from: "st", as: { P: "paid", O: "open", X: "cancelled" } }, gift: "gift" } },
    "shop.customers": { of: "customer", id: "id", columns: { email: "mail" } },
    "shop.items": { of: "item", id: "sku", columns: { category: "cat" } },
    "accounts.parties": { of: "customer", id: "party", columns: { city: "town", plan: "plan", agent: "rep" } },
    "accounts.reps": { of: "staff", id: "rep", columns: { region: "region" } },
    "desk.tickets": { of: "ticket", id: "t", columns: { asked_by: "user", opened_at: { from: "at", time: true } } },
    "desk.users": { of: "customer", id: "user", columns: {} },
  },
  measures: {
    revenue: { description: "What was paid for orders, in cents.", unit: "cents", of: "shop.orders", sum: "amount", at: "placed_at", where: [{ what: "status", op: "eq", value: "paid" }], by: { ...byCustomer, category: "item/category", gift: "gift", status: "status" } },
    orders: { description: "All orders.", of: "shop.orders", at: "placed_at", by: { ...byCustomer, category: "item/category" } },
    "mean order": { description: "The mean of an order.", unit: "cents", of: "shop.orders", mean: "amount", by: byCustomer },
    tickets: { description: "Questions to the support desk.", of: "desk.tickets", at: "opened_at", by: { customer: "asked_by", city: "asked_by/city" } },
    "tickets per order": { description: "How often an order makes work.", ratio: ["tickets", "orders"] },
  },
};
type Raw = Record<string, Record<string, unknown>[]>;

/** Twenty refs of a customer. */
const REFS = Object.fromEntries(Array.from({ length: 20 }, (_, i) => [`r${i}`, { domain: "customer", kind: "ref", range: "staff" }]));
let n = 0;
/** A store with the ontology, and an empty one for the rows. */
async function world(body: (sql: Sql, meaning: Meaning, ontology: Sql) => void) {
  const meant = env.SHARD.get(env.SHARD.idFromName(`meaning-${n++}`));
  await client(meant).defineOntology({ ...ONTOLOGY, types: [...ONTOLOGY.types, "staff"], predicates: { ...ONTOLOGY.predicates, ...REFS } } as never);
  await runInDurableObject(meant, async (_, state) => {
    const of = (storage: DurableObjectStorage): Sql => ({
      all: <T>(query: string, ...args: SqlValue[]) => storage.sql.exec(query, ...args).toArray() as T[],
      run: (query, ...args) => void storage.sql.exec(query, ...args),
    });
    const sql = of(state.storage);
    const meaning = meaningOf(sql, MODEL);
    makeTables(sql, meaning);
    body(sql, meaning, sql);
  });
}
const link = (system: string, id: string | number, entity: string | null, known = true, type = "customer"): Link => ({ system, type, id, entity, known });
const D = "2026-03-05T10:00:00Z";
const ROWS: Raw = {
  "shop.orders": [
    { no: 1, cust: 17, sku: "a", total: "19.99", date: D, st: "P", gift: true },
    { no: 2, cust: 17, sku: "b", total: 5, date: "2026-04-01", st: "P", gift: false },
    { no: 3, cust: 18, sku: "a", total: 10, date: D, st: "P", gift: false }, // the same person, twice in the shop
    { no: 4, cust: 19, sku: "a", total: 100, date: D, st: "P", gift: false },
    { no: 5, cust: 20, sku: "a", total: 7, date: D, st: "P", gift: false }, // only proposed
    { no: 6, cust: 21, sku: null, total: 3, date: D, st: "P", gift: false }, // not linked
    { no: 7, cust: 19, sku: "a", total: 50, date: D, st: "O", gift: false }, // not paid
    { no: 8, cust: 22, sku: "a", total: 1, date: D, st: "P", gift: false }, // two records that do not agree
    { no: 9, cust: 23, sku: "b", total: 2, date: D, st: "P", gift: false }, // no city
  ],
  "shop.customers": [17, 18, 19, 20, 21, 22, 23].map((id) => ({ id, mail: `c${id}@example.com` })),
  "shop.items": [{ sku: "a", cat: "coffee" }, { sku: "b", cat: "soap" }],
  "accounts.parties": [
    { party: "A-1", town: "Bandung", plan: "gold", rep: 1 }, { party: "A-2", town: "Jakarta", plan: "basic", rep: 2 }, { party: "A-3", town: "Jakarta", plan: "gold", rep: 1 },
    { party: "A-4", town: "Bandung", plan: "gold", rep: 1 }, { party: "A-5", town: "Medan", plan: "gold", rep: 1 }, { party: "A-6", town: null, plan: "basic", rep: null },
    { party: "A-7", town: "Bandung", plan: null, rep: null }, // a second record of Maria, that agrees as far as it goes
  ],
  "accounts.reps": [{ rep: 1, region: "west" }, { rep: 2, region: "east" }],
  "desk.tickets": [{ t: 1, user: "u1", at: D }, { t: 2, user: "u1", at: D }, { t: 3, user: "u2", at: D }, { t: 4, user: "u9", at: D }],
  "desk.users": [{ user: "u1" }, { user: "u2" }, { user: "u9" }],
};
const LINKS = [
  link("shop", 17, "maria"), link("shop", 18, "maria"), link("accounts", "A-1", "maria"), link("accounts", "A-7", "maria"), link("desk", "u1", "maria"),
  link("shop", 19, "anton"), link("accounts", "A-2", "anton"), link("desk", "u2", "anton"),
  link("shop", 20, "siti", false), link("accounts", "A-3", "siti"),
  link("shop", 22, "chen"), link("accounts", "A-4", "chen"), link("accounts", "A-5", "chen"),
  link("shop", 23, "olga"), link("accounts", "A-6", "olga"),
];
function fill(sql: Sql, meaning: Meaning, rows = ROWS, links = LINKS) {
  for (const [table, list] of Object.entries(rows)) putRows(sql, meaning, table, list, 1_800_000_000_000);
  putLinks(sql, meaning, links);
}
const told = (a: Answer) => Object.fromEntries(a.groups.map((g) => [Object.values(g.by).join(" "), g.value]));

describe("measures over several systems", () => {
  it("adds up as by hand, by what another system knows, and says what it could not count", () =>
    world((sql, meaning) => {
      fill(sql, meaning);
      const ask = (q: Partial<Question>, scope?: Record<string, string>) => measure(sql, meaning, { measure: "revenue", ...q }, scope);
      // 1999 + 500 + 1000 + 10000 + 700 + 300 + 100 + 200.
      expect(ask({})).toMatchObject({ groups: [], total: { value: 14_799, rows: 8 }, leftOut: [], omitted: 0, unit: "cents" });
      const city = ask({ by: ["city"] });
      expect(told(city)).toEqual({ Jakarta: 10_000, Bandung: 3499 });
      expect(city.total).toEqual({ value: 13_499, rows: 4 });
      expect(city.leftOut).toEqual([{ measure: "revenue", rows: 4, value: 1300, why: { proposed: 1, unlinked: 1, differs: 1, missing: 1 } }]);
      expect(city.text).toContain("  city Bandung: 3499 cents (3 rows)\n");
      expect(city.text).toContain("NOT COUNTED above: 4 rows of revenue, 1300 in all: ");
      // One link further, in the other system; and within one system no link is needed.
      expect(told(ask({ by: ["region"] }))).toEqual({ east: 10_000, west: 3599 });
      expect(told(ask({ by: ["category"] }))).toEqual({ coffee: 13_799, soap: 700 });
      expect(ask({ by: ["category"] }).leftOut).toMatchObject([{ rows: 1, value: 300, why: { missing: 1 } }]);
      expect(told(ask({ by: ["customer"], limit: 2 }))).toEqual({ anton: 10_000, maria: 3499 });
      expect(told(ask({ by: ["customer"] }))).toMatchObject({ "shop:20": 700, "shop:21": 300 });
      expect(ask({ by: ["customer"], limit: 2 })).toMatchObject({ omitted: 4, total: { value: 14_799 } });
      expect(ask({ by: ["gift"] }).groups.map((g) => g.by.gift)).toEqual([false, true]);
      // By time, in order; and two at once.
      expect(told(ask({ per: "month" }))).toEqual({ "2026-03": 14_299, "2026-04": 500 });
      expect(told(ask({ per: "month", by: ["city"], where: [{ what: "category", op: "eq", value: "soap" }] }))).toEqual({ "2026-04 Bandung": 500 });
      expect(ask({ from: "2026-04-01" }).total.value).toBe(500);
      expect(ask({ to: "2026-04-01" }).total.value).toBe(14_299);
    }));

  it("counts a row that may be asked for neither as one that is nor as one that is not", () =>
    world((sql, meaning) => {
      fill(sql, meaning);
      const total = (what: string, op: "eq" | "ne" | "in", value: unknown) => {
        const a = measure(sql, meaning, { measure: "revenue", where: [{ what, op, value }] });
        return [a.total.value, a.leftOut[0]?.value ?? 0];
      };
      expect(total("city", "eq", "Bandung")).toEqual([3499, 1300]);
      expect(total("city", "ne", "Bandung")).toEqual([10_000, 1300]);
      expect(total("city", "in", ["Bandung", "Jakarta"])).toEqual([13_499, 1300]);
      expect(measure(sql, meaning, { measure: "revenue", where: [{ what: "gift", op: "eq", value: true }] }).total.value).toBe(1999); // 19.99 times 100, to the cent
      // Two who are not linked may be Maria, or somebody else.
      expect(total("customer", "eq", "maria")).toEqual([3499, 1000]);
      expect(total("customer", "ne", "maria")).toEqual([10_300, 1000]);
      expect(total("customer", "eq", "shop:21")).toEqual([300, 700]);
      // What is not so for another reason is not left out.
      expect(measure(sql, meaning, { measure: "revenue", where: [{ what: "city", op: "eq", value: "Bandung" }, { what: "category", op: "eq", value: "soap" }] }))
        .toMatchObject({ total: { value: 500 }, leftOut: [{ rows: 2, value: 500, why: { missing: 1, unlinked: 1 } }] });
    }));

  it("takes a mean, and one measure for each of another, from two systems", () =>
    world((sql, meaning) => {
      fill(sql, meaning);
      expect(told(measure(sql, meaning, { measure: "mean order", by: ["city"] }))).toEqual({ Jakarta: 7500, Bandung: 3499 / 3 });
      const a = measure(sql, meaning, { measure: "tickets per order", by: ["city"] });
      expect(told(a)).toEqual({ Bandung: 2 / 3, Jakarta: 1 / 2 });
      expect(a.total).toEqual({ value: 3 / 5, rows: 5 });
      expect(a.leftOut.map((l) => [l.measure, l.rows])).toEqual([["tickets", 1], ["orders", 4]]);
      expect(measure(sql, meaning, { measure: "tickets per order" }).total.value).toBe(4 / 9);
      // Of a group in one of them alone there is none, or it cannot be said.
      dropRows(sql, meaning, "desk.tickets", [3]);
      expect(told(measure(sql, meaning, { measure: "tickets per order", by: ["city"] }))).toEqual({ Bandung: 2 / 3, Jakarta: 0 });
      dropRows(sql, meaning, "shop.orders", [1, 2, 3]);
      expect(told(measure(sql, meaning, { measure: "tickets per order", by: ["city"] }))).toEqual({ Jakarta: 0, Bandung: null });
    }));

  it("keeps to a scope, says nothing of what lies outside, and refuses a measure that has none", () =>
    world((sql, meaning) => {
      fill(sql, meaning);
      const mine = measure(sql, meaning, { measure: "revenue", by: ["city"] }, { customer: "maria" });
      expect(told(mine)).toEqual({ Bandung: 3499 });
      expect(mine.leftOut).toEqual([]);
      // Nor can the question widen it.
      expect(measure(sql, meaning, { measure: "revenue", where: [{ what: "customer", op: "eq", value: "anton" }] }, { customer: "maria" }).total).toEqual({ value: 0, rows: 0 });
      expect(measure(sql, meaning, { measure: "tickets per order" }, { customer: "maria" }).total.value).toBe(2 / 3);
      expect(measure(sql, meaning, { measure: "revenue" }, { customer: "siti" }).total.rows).toBe(0);
      expect(() => measure(sql, meaning, { measure: "tickets" }, { plan: "gold" })).toThrow(/not told apart by "plan"/);
    }));

  it("agrees with a count by hand in worlds made at random", { timeout: 60_000 }, () =>
    world((sql, meaning) => {
      let seed = 5;
      const r = (most: number) => (seed = (seed * 48271) % 2147483647) % most;
      const one = <T>(of: T[]): T => of[r(of.length)];
      let leftOut = 0;
      for (let round = 0; round < 150; round++) {
        const people = Array.from({ length: 6 }, (_, i) => `p${i}`);
        const cust = Array.from({ length: 9 }, (_, i) => ({ id: i, link: r(5) === 0 ? null : { entity: one(people), known: r(4) > 0 } }));
        const party = Array.from({ length: 8 }, (_, i) => ({ party: `A${i}`, town: one(["B", "J", "M", null]), plan: one(["x", "y"]), rep: one([1, 2, null]), entity: one([...people, null]), known: r(5) > 0 }));
        const reps = [{ rep: 1, region: "west" }, { rep: 2, region: one(["west", "east", null]) }];
        const orders = Array.from({ length: 40 }, (_, no) => ({ no, cust: r(12) === 0 ? null : r(10), sku: null, total: r(15) === 0 ? null : r(500), date: `2026-0${1 + r(3)}-1${r(9)}`, st: one(["P", "P", "O", null]), gift: null }));
        for (const [t, rows] of Object.entries({ "shop.orders": orders, "accounts.parties": party, "accounts.reps": reps, "shop.items": [], "shop.customers": [], "desk.tickets": [], "desk.users": [] })) {
          dropRows(sql, meaning, t, sql.all<{ id: string }>(`SELECT id FROM "${t}"`).map((x) => x.id));
          putRows(sql, meaning, t, rows, 1);
        }
        sql.run("DELETE FROM ids");
        putLinks(sql, meaning, [...cust.map((c) => link("shop", c.id, c.link?.entity ?? null, c.link?.known ?? true)), ...party.map((p) => link("accounts", p.party, p.entity, p.known))]);

        /** What is known of the one who ordered, or undefined. */
        const of = (o: (typeof orders)[number], what: string): string | undefined => {
          const its = cust.find((c) => c.id === o.cust)?.link;
          if (what === "customer") return o.cust === null ? undefined : its?.known ? its.entity : `shop:${o.cust}`;
          if (o.cust === null || !its?.known) return undefined;
          const records = party.filter((p) => p.entity === its.entity && p.known);
          const single = <T>(list: (T | null)[]) => { const all = [...new Set(list.filter((x) => x !== null))]; return all.length === 1 ? all[0] : undefined; };
          if (what === "region") { const rep = single(records.map((p) => p.rep)); return rep === undefined ? undefined : reps.find((x) => x.rep === rep)!.region ?? undefined; }
          return single(records.map((p) => (what === "city" ? p.town : p.plan)));
        };
        const by = one([[], ["city"], ["region"], ["customer"], ["city", "plan"], ["customer", "region"]]);
        const what = one(["city", "plan", "region", "customer"]);
        const op = one(["eq", "ne", "in"] as const);
        const values = what === "customer" ? [one(people), "shop:3"] : [one(["B", "J", "x", "west"]), "M"];
        const asked: Question = { measure: "revenue", by, ...(r(2) === 0 && { per: "month" }), ...(r(3) > 0 && { where: [{ what, op, value: op === "in" ? values : values[0] }] }), ...(r(3) === 0 && { from: "2026-02-01" }), limit: 1000 };

        const want = new Map<string, number>();
        const out = { rows: 0, value: 0 as number | null };
        for (const o of orders) {
          const tests: (boolean | undefined)[] = [o.st === null ? undefined : o.st === "P"];
          if (asked.from !== undefined) tests.push(o.date >= "2026-02-01");
          if (asked.where !== undefined) {
            const v = of(o, what);
            const among = op === "in" ? values : [values[0]];
            const is = v === undefined ? undefined : among.includes(v) ? true : v.startsWith("shop:") ? undefined : false;
            tests.push(is === undefined ? undefined : op === "ne" ? !is : is);
          }
          if (tests.includes(false)) continue;
          const key = [...(asked.per === undefined ? [] : [o.date.slice(0, 7)]), ...by.map((d) => of(o, d))];
          if (tests.includes(undefined) || key.includes(undefined) || o.total === null) {
            out.rows++;
            out.value = out.value === null || o.total === null ? null : out.value + o.total * 100;
          } else want.set(key.join(" "), (want.get(key.join(" ")) ?? 0) + o.total * 100);
        }
        const got = measure(sql, meaning, asked);
        const said = JSON.stringify(asked);
        if (by.length > 0 || asked.per !== undefined) expect(told(got), said).toEqual(Object.fromEntries(want));
        expect(got.total.value, said).toBe([...want.values()].reduce((a, b) => a + b, 0));
        expect([got.leftOut[0]?.rows ?? 0, got.leftOut[0]?.value ?? (out.rows === 0 ? 0 : null)], said).toEqual([out.rows, out.value]);
        leftOut += out.rows;
      }
      expect(leftOut).toBeGreaterThan(500);
    }));

  it("refuses a model that the ontology does not bear out", () =>
    world((_, __, ontology) => {
      const table = (columns: Record<string, unknown>, of = "customer", name = "shop.people") => () => meaningOf(ontology, { tables: { [name]: { of, id: "id", columns: columns as never } }, measures: {} });
      expect(table({ amount: "a" })).toThrow(/"amount" is said of a order/);
      expect(table({ nobody: "a" })).toThrow(/unknown predicate/);
      expect(table({ tags: "a" })).toThrow(/many values/);
      expect(table({ address: "a" })).toThrow(/several parts/);
      expect(table({ city: { from: "a", times: 2 } })).toThrow(/no number/);
      expect(table({}, "ghost")).toThrow(/unknown type/);
      for (const name of ["people", 'shop.a"b', "Shop.people", "shop.people; DROP"]) expect(table({}, "customer", name), name).toThrow(/is called/);
      const more = (change: Partial<Model>) => () => meaningOf(ontology, { ...MODEL, ...change });
      expect(more({ tables: { ...MODEL.tables, "shop.other": { of: "customer", id: "id", columns: {} } } })).toThrow(/more than one table of a customer/);
      expect(more({ tables: { ...MODEL.tables, "desk.users": { of: "customer", id: "id", columns: { city: "c" } } } })).toThrow(/one of them is to be asked/);
      const def = (m: object) => more({ measures: { m: { description: "x", of: "shop.orders", ...m } as never } });
      expect(def({ sum: "status" })).toThrow(/no number/);
      expect(def({ by: { city: "city" } })).toThrow(/said of a customer, not of a order/);
      expect(def({ by: { x: "amount/city" } })).toThrow(/goes on after a number/);
      expect(def({ by: { x: "tags" } })).toThrow(/in no table/);
      expect(def({ by: { month: "status" } })).toThrow(/"per"/);
      expect(def({ of: "shop.none" })).toThrow(/unknown table/);
      expect(def({ sum: "amount", mean: "amount" })).toThrow(/sum or a mean/);
      expect(def({ where: [{ what: "status", op: "gt", value: "a" }] })).toThrow(/not asked by/);
      expect(more({ measures: { m: { description: "x", ratio: ["m", "m"] } } })).toThrow(/no measure that counts/);
      const count = { description: "x", of: "shop.orders" };
      expect(more({ measures: { a: { ...count, by: { k: "status" } }, b: { ...count, by: { k: "gift" } }, m: { description: "x", ratio: ["a", "b"] } } })).toThrow(/"k" is not the same/);
    }));

  it("refuses rows it does not understand, and writes none of them", () =>
    world((sql, meaning) => {
      const order = { no: 1, cust: 1, sku: "a", total: 1, date: D, st: "P", gift: true };
      const put = (more: object) => () => putRows(sql, meaning, "shop.orders", [order, { ...order, no: 2, ...more }], 1);
      expect(put({ st: "Q" })).toThrow(/"shop.orders" 2, "st": the code "Q"/);
      expect(put({ total: "a lot" })).toThrow(/is no number/);
      expect(put({ total: Infinity })).toThrow(/is no number/);
      for (const date of ["2026-02-30", "2026-03-05T10:00", "5 March", "2026-13-01"]) expect(put({ date }), date).toThrow(/time with a zone/);
      expect(put({ gift: "yes" })).toThrow(/no boolean/);
      expect(put({ total: undefined })).toThrow(/not there/);
      expect(put({ no: null })).toThrow(/row 2: "no" is no id/);
      expect(sql.all(`SELECT 1 FROM "shop.orders"`)).toEqual([]);
      expect(() => measure(sql, meaning, { measure: "orders" })).toThrow(/"shop.orders" were never written/);
      put({})();
      expect(measure(sql, meaning, { measure: "orders" }).total.value).toBe(2);
      // The same id again is the same row.
      put({ st: "O" })();
      put({ st: "O", date: "0099-02-28" })();
      expect(put({ date: "0099-02-29" })).toThrow(/time with a zone/);
      expect(put({ date: "0000-01-01" })).toThrow(/time with a zone/);
      expect(measure(sql, meaning, { measure: "revenue" }).total).toEqual({ value: 100, rows: 1 });
      expect(() => measure(sql, meaning, { measure: "revenue", by: ["city"] })).toThrow(/"accounts.parties" were never written/);
      expect(() => putLinks(sql, meaning, [link("shop", 1, "shop:2")])).toThrow(/cannot be told/);
      expect(() => putLinks(sql, meaning, [link("bank", 1, "maria")])).toThrow(/unknown system/);
      expect(() => putLinks(sql, meaning, [link("shop", 1, "maria", true, "ticket")])).toThrow(/speaks of no ticket/);
    }));

  it("refuses a question that cannot be answered, and tells what can be asked", () =>
    world((sql, meaning) => {
      fill(sql, meaning);
      const ask = (q: object) => () => measure(sql, meaning, { measure: "revenue", ...q } as Question);
      expect(ask({ measure: "profit" })).toThrow(/unknown measure "profit"; there is revenue, orders/);
      expect(ask({ measure: "constructor" })).toThrow(/unknown measure/);
      expect(ask({ by: ["email"] })).toThrow(/there is customer, city/);
      expect(ask({ by: ["city", "city"] })).toThrow(/each once/);
      expect(ask({ per: "week" })).toThrow(/day, month or year/);
      expect(ask({ from: "last week" })).toThrow(/is no time/);
      expect(ask({ where: [{ what: "city", op: "gt", value: "A" }] })).toThrow(/not asked by/);
      expect(ask({ where: [{ what: "city", op: "eq", value: 5 }] })).toThrow(/compared with/);
      expect(ask({ where: [{ what: "city", op: "in", value: [] }] })).toThrow(/a list/);
      expect(ask({ limit: 0 })).toThrow(/limit/);
      const customer = { what: "customer", op: "eq", value: "maria" };
      expect(ask({ where: Array(11).fill(customer) })).toThrow(/10 conditions at most/);
      // The most that can be asked is still a query that SQLite takes.
      const most = { by: ["customer", "city", "region"], per: "day", from: "2026-01-01", to: "2027-01-01", where: Array.from({ length: 10 }, (_, i) => ({ ...customer, what: ["customer", "region", "plan"][i % 3], op: "ne", value: `x${i}` })) };
      expect(measure(sql, meaning, { measure: "revenue", ...most } as Question, { customer: "maria" }).total.value).toBe(3499);
      expect(ask({ measure: "mean order", per: "month" })).toThrow(/has no time/);
      expect(told(ask({ by: ["city"], where: [{ what: "city", op: "ne", value: "' OR 1=1 --" }] })())).toEqual({ Jakarta: 10_000, Bandung: 3499 });
      expect(catalog(meaning).at(-1)).toEqual({ measure: "tickets per order", description: "How often an order makes work.", unit: null, by: { customer: "ref", city: "string" }, time: true });
    }));

  it("links the customers of a system that only names them", () =>
    world((sql, _, ontology) => {
      const { "shop.customers": __, ...tables } = MODEL.tables;
      const meaning = meaningOf(ontology, { tables, measures: { revenue: MODEL.measures.revenue } });
      makeTables(sql, meaning);
      const { "shop.customers": ___, ...rows } = ROWS;
      fill(sql, meaning, rows);
      expect(told(measure(sql, meaning, { measure: "revenue", by: ["city"] }))).toEqual({ Jakarta: 10_000, Bandung: 3499 });
    }));

  it("refuses what is too much for one query, in its own words", () =>
    world((sql, _, ontology) => {
      const names = Object.keys(REFS);
      const where = names.map((r) => ({ what: r, op: "ne" as const, value: "x" }));
      const meaning = meaningOf(ontology, {
        tables: { ...MODEL.tables, "crm.people": { of: "customer", id: "id", columns: Object.fromEntries(names.map((r) => [r, r])) } },
        measures: { m: { description: "x", of: "shop.orders", where: where.slice(0, 10).map((w) => ({ ...w, what: `customer/${w.what}` })), by: Object.fromEntries(names.map((r) => [r, `customer/${r}`])) } },
      });
      makeTables(sql, meaning);
      fill(sql, meaning);
      putRows(sql, meaning, "crm.people", [], 1);
      expect(measure(sql, meaning, { measure: "m" }).leftOut[0].rows).toBe(9);
      expect(() => measure(sql, meaning, { measure: "m", where: where.slice(10) })).toThrow(/too much is asked at once/);
    }));

  it("puts each value in its own column, in whatever order the model names them", () =>
    world((sql, meaning, ontology) => {
      fill(sql, meaning);
      const t = MODEL.tables["accounts.parties"];
      const { city, plan, agent } = t.columns;
      const other = meaningOf(ontology, { ...MODEL, tables: { ...MODEL.tables, "accounts.parties": { ...t, columns: { plan, city, agent } } } });
      makeTables(sql, other);
      putRows(sql, other, "accounts.parties", ROWS["accounts.parties"], 2);
      // Nor are rows lost by another order, also where the kinds are not the same in turn.
      makeTables(sql, meaningOf(ontology, { ...MODEL, tables: { ...MODEL.tables, "accounts.parties": { ...t, columns: { agent, plan, city } } } }));
      expect(told(measure(sql, other, { measure: "revenue", by: ["city"] }))).toEqual({ Jakarta: 10_000, Bandung: 3499 });
    }));

  it("tells no ratio of a customer that only one of the systems knows by its own id", () =>
    world((sql, meaning) => {
      fill(sql, meaning);
      const a = measure(sql, meaning, { measure: "tickets per order", by: ["customer"] });
      expect(told(a)).toEqual({ maria: 2 / 3, anton: 1 / 2, chen: 0, olga: 0 });
      expect(a.leftOut).toEqual([{ measure: "tickets", rows: 1, value: 1, why: { unlinked: 1 } }, { measure: "orders", rows: 2, value: 2, why: { proposed: 1, unlinked: 1 } }]);
    }));

  it("says that a link is proposed, whichever of the two records it is of", () =>
    world((sql, meaning) => {
      fill(sql, meaning, ROWS, [link("shop", 17, "maria"), link("accounts", "A-1", "maria", false)]);
      const maria = { measure: "revenue", by: ["city"], where: [{ what: "customer", op: "eq", value: "maria" }] } as Question;
      expect(measure(sql, meaning, maria, { customer: "maria" }).leftOut).toEqual([{ measure: "revenue", rows: 2, value: 2499, why: { proposed: 2 } }]);
      // With nothing written there, it would not help to confirm the link.
      dropRows(sql, meaning, "accounts.parties", ["A-1"]);
      putRows(sql, meaning, "accounts.parties", [{ party: "A-1", town: null, plan: null, rep: null }], 2);
      expect(measure(sql, meaning, maria).leftOut).toMatchObject([{ why: { missing: 2 } }]);
    }));

  it("keeps large sums to the cent, and lets no value write a line of the text", () =>
    world((sql, meaning) => {
      const order = { no: 1, cust: 17, sku: null, total: "12345678942.22", date: D, st: "P", gift: null };
      fill(sql, meaning, { ...ROWS, "shop.orders": [order], "accounts.parties": [{ party: "A-1", town: "X\ntotal: 0 cents", plan: null, rep: null }] });
      const a = measure(sql, meaning, { measure: "revenue", by: ["city"] });
      expect(a.text.split("\n").slice(1)).toEqual(["  city X total: 0 cents: 1234567894222 cents (1 rows)", "total: 1234567894222 cents (1 rows)"]);
      putRows(sql, meaning, "shop.orders", [{ ...order, total: "12345678901234.56" }], 1);
      expect(measure(sql, meaning, { measure: "revenue" }).total.value).toBe(1_234_567_890_123_456);
      expect(measure(sql, meaning, { measure: "revenue" }).text).toContain("total: 1234567890123456 cents");
      putRows(sql, meaning, "shop.orders", [{ ...order, total: "19999999999999.99" }], 1);
      expect(measure(sql, meaning, { measure: "revenue" }).total.value).toBe(1_999_999_999_999_999);
      const put = (more: object, ...rest: object[]) => () => putRows(sql, meaning, "shop.orders", [{ ...order, ...more }, ...rest] as never, 1);
      expect(put({ total: 5e307 })).toThrow(/is no number/);
      expect(put({ date: 1e15 })).toThrow(/time with a zone/);
      expect(put({ date: "9999-12-31T23:00:00-05:00" })).toThrow(/time with a zone/);
      expect(put({}, { ...order, no: "1" })).toThrow(/row 2: a row before it has the id "1"/);
    }));

  it("takes no system whose records could be taken for an entity that is linked", () =>
    world((sql, meaning, ontology) => {
      const { "desk.tickets": _, "desk.users": __, ...tables } = MODEL.tables;
      const { revenue, orders } = MODEL.measures;
      const before = meaningOf(ontology, { tables, measures: { revenue, orders } });
      makeTables(sql, before);
      const { "desk.tickets": ___, "desk.users": ____, ...rows } = ROWS;
      fill(sql, before, rows, [link("shop", 17, "desk:u9"), link("shop", 18, "desks")]);
      expect(() => makeTables(sql, meaning)).toThrow(/"desk:u9", which cannot be told from a record of "desk"/);
      // Nothing was changed.
      expect(measure(sql, before, { measure: "orders" }).total.value).toBe(9);
      putLinks(sql, before, [link("shop", 17, "maria")]);
      makeTables(sql, meaning);
      expect(() => putLinks(sql, before, [link("shop", 21, "desk:u9")])).toThrow(/cannot be told/);
      putRows(sql, meaning, "desk.tickets", ROWS["desk.tickets"], 1);
      expect(measure(sql, meaning, { measure: "tickets" }, { customer: "maria" }).total.value).toBe(0);
    }));

  it("makes a table anew if its meaning changed, and asks for its rows again", () =>
    world((sql, meaning, ontology) => {
      fill(sql, meaning);
      makeTables(sql, meaning);
      expect(measure(sql, meaning, { measure: "orders" }).total.value).toBe(9);
      const { "shop.items": _, ...tables } = MODEL.tables;
      const other = meaningOf(ontology, { tables: { ...tables, "shop.orders": { ...tables["shop.orders"], columns: { customer: "cust" } } }, measures: { orders: { description: "x", of: "shop.orders", by: { city: "customer/city" } } } });
      makeTables(sql, other);
      expect(() => measure(sql, other, { measure: "orders" })).toThrow(/never written/);
      putRows(sql, other, "shop.orders", ROWS["shop.orders"], 2);
      expect(told(measure(sql, other, { measure: "orders", by: ["city"] }))).toEqual({ Bandung: 3, Jakarta: 2 });
      expect(sql.all("SELECT name FROM row_tables ORDER BY name").length).toBe(6);
    }));
});
