import { env, evictDurableObject, runInDurableObject, SELF } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { client } from "../src/client";
import { migrate, SCHEMA, STEPS } from "../src/schema";
import { getSkill } from "../src/skills";
import { countUse } from "../src/spaces";
import type { Sql, SqlValue } from "../src/sql";
import one from "./stores/1.json";

type Row = Record<string, unknown>;
type Store = { schema: string[]; rows: Record<string, Row[]> };

let n = 0;
const stubOf = (name: string) => env.SHARD.get(env.SHARD.idFromName(name));
const sqlOf = (state: DurableObjectState): Sql => ({
  all: <T>(query: string, ...args: SqlValue[]) => state.storage.sql.exec(query, ...args).toArray() as T[],
  run: (query, ...args) => void state.storage.sql.exec(query, ...args),
});
/** A store all to itself, with nothing in it. */
const inEmpty = (body: (sql: Sql, up: (steps?: typeof STEPS) => void) => void) =>
  runInDurableObject(stubOf(`empty-${n++}`), async (_, state) => {
    await state.storage.deleteAll();
    const sql = sqlOf(state);
    body(sql, (steps) => migrate(sql, (work) => state.storage.transactionSync(work), steps));
  });
const versionIn = (sql: Sql) => sql.all<{ value: string }>("SELECT value FROM about WHERE name = 'version'")[0]?.value;
const shapeOf = (sql: Sql) => sql.all("SELECT name, sql FROM sqlite_master WHERE name NOT LIKE '\\_cf\\_%' ESCAPE '\\' ORDER BY name");

/** Puts what a version left in place of the store of a shard, which then wakes with it. */
async function put(name: string, store: Store) {
  const stub = stubOf(name);
  await runInDurableObject(stub, async (_, state) => {
    await state.storage.deleteAll();
    for (const statement of store.schema) state.storage.sql.exec(statement);
    for (const [table, rows] of Object.entries(store.rows)) {
      for (const row of rows) {
        const values = Object.values(row).map((v) => (v !== null && typeof v === "object" ? Uint8Array.from(atob((v as { bytes: string }).bytes), (c) => c.charCodeAt(0)).buffer : (v as SqlValue)));
        state.storage.sql.exec(`INSERT INTO ${table} (${Object.keys(row).join(", ")}) VALUES (${values.map(() => "?").join(", ")})`, ...values);
      }
    }
  });
  await evictDurableObject(stub);
}

/** Skills as they were said before version 3: without what they did lately. */
const before = (skills: unknown) => (skills as { record: Row }[]).map((k) => ({ ...k, record: { ...k.record, lately: undefined } }));

describe("the version of a store", () => {
  it("opens what version 1 left, from before versions were kept: it answers the same, and goes on", async () => {
    for (const [name, store] of Object.entries(one.stores)) await put(name, store as unknown as Store);
    const ask = async (path: string, method: string, arg: unknown, headers?: Record<string, string>) => {
      const response = await SELF.fetch(`http://x/t/${path}/${method}`, { method: "POST", headers: { Authorization: "Bearer test-admin", ...headers }, body: JSON.stringify(arg) });
      return response.json<{ result: unknown; error?: string }>();
    };
    for (const { path, method, arg, headers, answer } of one.reads as unknown as { path: string; method: string; arg: unknown; headers?: Record<string, string>; answer: unknown }[]) {
      const { result } = await ask(path, method, arg, headers);
      const what = `${path} ${method} ${JSON.stringify(arg)}`;
      // How a context is put together may change, and not what it is made of.
      if (method === "context") {
        for (const part of ["recent", "past", "runs"] as const) expect((result as Row)[part], what).toEqual((answer as Row)[part]);
        expect(before((result as Row).skills), what).toEqual(before((answer as Row).skills));
      }
      // So may the rough count of tokens.
      else if (method === "compile") {
        const { tokens: _t, ...rest } = result as { tokens: number; items: Row[] };
        const { tokens: _u, ...before } = answer as typeof rest & { tokens: number };
        const uncounted = (c: typeof rest) => ({ ...c, items: c.items.map(({ tokens: _, ...i }) => i) });
        expect(uncounted(rest), what).toEqual(uncounted(before));
      }
      // Since version 3 a skill also says what it did lately.
      else if (method === "skills") {
        expect(before(result), what).toEqual(before(answer));
        for (const k of result as { record: { reached: number; failed: number; lately: { reached: number; failed: number } } }[]) {
          expect(k.record.lately, what).toEqual({ reached: Math.min(k.record.reached, 5), failed: Math.min(k.record.failed, 5) });
        }
      }
      // Since version 2 it also says what of it was erased: nothing.
      else expect(result, what).toEqual(method === "explain" && answer !== null ? { ...(answer as Row), erased: [] } : answer);
    }
    // Every row is still there.
    for (const [name, store] of Object.entries(one.stores)) {
      await runInDurableObject(stubOf(name), (_, state) => {
        const sql = sqlOf(state);
        expect(versionIn(sql)).toBe(String(STEPS.length + 1));
        for (const [table, rows] of Object.entries(store.rows)) {
          if (table !== "about") expect(sql.all(`SELECT 1 FROM ${table}`).length, table).toBe(rows.length);
        }
      });
    }
    expect((await ask("old", "transact", [{ op: "entity", id: "order-3", type: "order" }, { op: "assert", subject: "order-3", predicate: "customer", value: "c2" }])).error).toBeUndefined();
    expect((await ask("old", "recall", { subject: "order-3" })).result).toMatchObject([{ value: "c1" }]);
  });

  it("keeps version 1 as it was released: a change is a step, not an edit", async () => {
    const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(SCHEMA.join("\n")));
    expect([...new Uint8Array(hash)].map((b) => b.toString(16).padStart(2, "0")).join("")).toBe("dcd0988ede0a8eed2f37c808d3f91b5e1b9e0668527573d20bf0593ca78b9fd2");
  });

  it("counts what a space said of a skill before version 3 as its oldest runs", async () => {
    await inEmpty((sql, up) => {
      up(STEPS.slice(0, 1));
      sql.run("INSERT INTO skills (name, version, actor, at, use_when, how, audience, runs, state) VALUES ('pack', 1, 'bot', 1, 'Pack', 'So.', '[\"*\"]', '[]', 'active')");
      for (let run = 1; run <= 4; run++) sql.run("INSERT INTO space_uses (skill, space, run, reached) VALUES (1, 'user:ana', ?, 1)", `r${run}`);
      up();
      expect(versionIn(sql)).toBe(String(STEPS.length + 1));
      expect(sql.all("SELECT DISTINCT at FROM space_uses")).toEqual([{ at: null }]);
      expect(getSkill(sql, "k1")!.record).toEqual({ reached: 4, failed: 0, unjudged: 0, lately: { reached: 4, failed: 0 } });
      sql.run("INSERT INTO spaces (space, opened_at) VALUES ('user:ana', 1)");
      for (let run = 5; run <= 7; run++) countUse(sql, "user:ana", `r${run}`, false, ["k1"], 10 + run);
      expect(getSkill(sql, "k1")!.record).toEqual({ reached: 4, failed: 3, unjudged: 0, lately: { reached: 2, failed: 3 } });
    });
  });

  it("takes an old store through the steps it lacks, and a new one through all, to the same shape", async () => {
    const steps: typeof STEPS = [
      (sql) => sql.run("ALTER TABLE skills ADD COLUMN lang TEXT"),
      (sql) => {
        sql.run("CREATE TABLE seen (id TEXT PRIMARY KEY)");
        sql.run("INSERT INTO seen SELECT id FROM tokens");
      },
    ];
    let fresh: unknown;
    await inEmpty((sql, up) => {
      up(steps);
      fresh = shapeOf(sql);
      expect(versionIn(sql)).toBe("3");
    });
    await inEmpty((sql, up) => {
      up([]);
      expect(versionIn(sql)).toBe("1");
      sql.run("INSERT INTO tokens VALUES ('t1', 'a', '*', '[]', 'all', '[]', 1, NULL, NULL)");
      up(steps.slice(0, 1));
      expect(versionIn(sql)).toBe("2");
      up(steps);
      up(steps);
      expect(versionIn(sql)).toBe("3");
      expect(shapeOf(sql)).toEqual(fresh);
      expect(sql.all("SELECT id FROM seen")).toEqual([{ id: "t1" }]);
    });
  });

  it("takes all the steps or none", async () => {
    await inEmpty((sql, up) => {
      up([]);
      const before = shapeOf(sql);
      const broken: typeof STEPS = [(s) => s.run("ALTER TABLE skills ADD COLUMN lang TEXT"), (s) => s.run("INSERT INTO nowhere VALUES (1)")];
      expect(() => up(broken)).toThrow(/could not be brought to version 3, and is as it was: .*nowhere/);
      expect(shapeOf(sql)).toEqual(before);
      expect(versionIn(sql)).toBe("1");
    });
    await inEmpty((sql, up) => {
      expect(() => up([(s) => s.run("INSERT INTO nowhere VALUES (1)")])).toThrow(/version 2/);
      expect(shapeOf(sql)).toEqual([]);
    });
  });

  it("refuses a store of another shape from before there were versions, and leaves it", async () => {
    await inEmpty((sql, up) => {
      sql.run("CREATE TABLE facts (row INTEGER PRIMARY KEY, subject TEXT)");
      const before = shapeOf(sql);
      expect(() => up()).toThrow(/its "facts" is of another shape/);
      expect(shapeOf(sql)).toEqual(before);
    });
  });

  it("refuses a store whose version is no number, and leaves it", async () => {
    for (const version of ["abc", "", "0", "1.5", "-1"]) {
      await inEmpty((sql, up) => {
        up([]);
        sql.run("UPDATE about SET value = ? WHERE name = 'version'", version);
        const before = shapeOf(sql);
        expect(() => up()).toThrow(/which is none/);
        expect(shapeOf(sql)).toEqual(before);
        expect(versionIn(sql)).toBe(version);
      });
    }
  });

  it("refuses a store that is too new, says so, and leaves it", async () => {
    const stub = stubOf("too-new");
    await client(stub).defineOntology({ types: ["person"] });
    const set = (version: string) => runInDurableObject(stub, (_, state) => void state.storage.sql.exec("UPDATE about SET value = ? WHERE name = 'version'", version));
    await set("99");
    await evictDurableObject(stub);
    const response = await SELF.fetch("http://x/t/too-new/head", { method: "POST", headers: { Authorization: "Bearer test-admin" } });
    expect(response.status).toBe(503);
    expect(await response.json()).toEqual({ error: expect.stringMatching(/is of version 99, and this TeslaDB knows \d+ at most/) });
  });

  it("lets a space that cannot be opened be deleted, and keeps its alarm until it can be", async () => {
    const ask = async (path: string, arg?: unknown) => {
      const response = await SELF.fetch(`http://x/t/${path}`, { method: "POST", headers: { Authorization: "Bearer test-admin" }, body: JSON.stringify(arg) });
      return { status: response.status, ...(await response.json<{ result?: unknown; error?: string }>()) };
    };
    await ask("shut/defineOntology", { types: ["person"] });
    await ask("shut/s/ana/transact", [{ op: "entity", id: "ana", type: "person" }]);
    const space = stubOf("shut/ana");
    await runInDurableObject(space, (_, state) => void state.storage.sql.exec("UPDATE about SET value = '99' WHERE name = 'version'"));
    await evictDurableObject(space);
    expect(await ask("shut/s/ana/head")).toMatchObject({ status: 503, error: expect.stringMatching(/version 99/) });
    await runInDurableObject(space, async (shard, state) => {
      await state.storage.deleteAlarm();
      await shard.alarm();
      expect(await state.storage.getAlarm()).toBeGreaterThan(Date.now());
      expect(state.storage.sql.exec("SELECT id FROM entities").toArray()).toEqual([{ id: "ana" }]);
    });
    expect((await ask("shut/deleteSpace", { space: "ana" })).status).toBe(200);
    expect(await ask("shut/spaces")).toMatchObject({ result: [] });
    await runInDurableObject(stubOf("shut/ana"), (_, state) => expect(state.storage.sql.exec("SELECT name FROM sqlite_master WHERE name = 'entities'").toArray()).toEqual([]));
    await expect(runInDurableObject(stubOf("shut"), (shard) => shard.wipe())).rejects.toThrow(/not deleted so/);
  });
});
