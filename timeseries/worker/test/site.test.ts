import { env, evictDurableObject, runDurableObjectAlarm, runInDurableObject, SELF } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { Module } from "../src/module";
import type { Reading, Site } from "../src/site";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
/** Midnight, 1 November 2026. */
const START = 1_793_491_200_000;
/** The last time a key holds, in 2109. */
const LAST = 2 ** 42 - 1;

/** The example of contract C6 §6.5.1, of the times from `t` on. */
const batch = (t: number): Uint8Array => {
  const hex =
    "a5616e04617382a3616300616484190859010022616502a361630161648319019c082464736b6970810261741b000001a19467e800617601626474192710";
  const bytes = Uint8Array.from(hex.match(/../g)!, (byte) => parseInt(byte, 16));
  new DataView(bytes.buffer).setBigUint64(45, BigInt(t));
  return bytes;
};

const site = (name: string): DurableObjectStub<Site> => env.SITE.getByName(name);

const readings = (from: number, step: number, count: number): Reading[] =>
  Array.from({ length: count }, (_, i) => [from + i * step, (i % 50) / 10]);

const wide = (r: Reading[]) => [r.length, ...r.flat()];

/** Does `work` with a database in an object that nobody else asks. */
const over = <T>(name: string, work: (module: Module, state: DurableObjectState) => T): Promise<T> =>
  runInDurableObject(site(name), (_, state) => work(new Module(state.storage.sql), state));

describe("the database over the SQLite of an object", () => {
  it("writes the rows the native test counts", async () => {
    await over("count", (module) => {
      const all = readings(START, 10_000, 8640);
      const { store } = module;
      for (let i = 0; i < 288; i += 1) {
        const sent = wide(all.slice(i * 30, (i + 1) * 30));
        const channels = Array.from({ length: 8 }, (_, channel) => [channel, ...sent]).flat();
        module.call("write", [START + (i + 1) * 300_000, 0, ...channels]);
      }
      // As `an_arrival_is_a_row_and_a_block_another` of timeseries-sqlite.
      expect(store.rows_written).toBe(288 + 536);
      expect([...module.call("close", [START + DAY + HOUR])]).toEqual([START / DAY + 1]);
      expect(store.rows_written).toBe(288 + 536 + 24 + 1);
      expect([...module.call("read", [0, 7, 0, LAST, 10_000])]).toEqual([0, ...all.flat()]);
      const hours = module.call("summaries", [0, 7, 1, START, START + DAY]);
      expect(hours.length).toBe(24 * 5);
      expect([...hours.subarray(0, 4)]).toEqual([START, 360, 0, 4.9]);
    });
  });

  it("keeps keys exact at both ends of their bits", async () => {
    await over("keys", (module, state) => {
      // Times one apart, at the first and the last series and time.
      const ends: [number, number, number][] = [
        [0, 0, 0],
        [0, 0, LAST - 299],
        [32_767, 63, 0],
        [32_767, 63, LAST - 299],
      ];
      for (const [source, channel, from] of ends) {
        module.call("write", [LAST, source, channel, ...wide(readings(from, 1, 300))]);
      }
      for (const again of [module, new Module(state.storage.sql)]) {
        for (const [source, channel, from] of ends) {
          const out = again.call("read", [source, channel, from, from + 299, 1000]);
          expect([...out]).toEqual([0, ...readings(from, 1, 300).flat()]);
        }
      }
      const { low, high } = state.storage.sql
        .exec("SELECT CAST(min(key) AS TEXT) AS low, CAST(max(key) AS TEXT) AS high FROM t_block")
        .one();
      // The last block has the 44 readings that the 300 before it left over,
      // so the blocks after it end at the 84th and the 212th of the last 300.
      expect(low).toBe("127");
      expect(high).toBe(String((((32_767n << 6n) | 63n) << 42n) | BigInt(LAST - 300 + 212)));
    });
  });

  it("deletes what is old and no other series", async () => {
    await over("delete", (module) => {
      const now = START + 3 * DAY;
      const all = readings(START, MINUTE, 2 * 1440);
      for (const source of [6, 7, 8]) module.call("write", [now, source, 0, ...wide(all)]);
      module.call("close", [now]);
      expect([...module.call("delete", [-1, START + DAY])]).toEqual([3 * Math.floor(1440 / 128)]);
      expect([...module.call("read", [7, 0, 0, LAST, 1e4])]).toEqual([0, ...all.slice(1440).flat()]);
      expect([...module.call("delete", [0, START + DAY])]).toEqual([3]);
      expect(module.call("summaries", [7, 0, 0, START, now]).length).toBe(1440 * 5);
      expect(module.call("summaries", [7, 0, 1, START, now]).length).toBe(48 * 5);
    });
  });

  it("refuses numbers that are none of its own, and goes on", async () => {
    await over("refuse", (module) => {
      const bad: [Parameters<Module["call"]>[0], number[]][] = [
        ["write", [START]],
        ["write", [START, 32_768]],
        ["write", [START, -1]],
        ["write", [START, 0.5]],
        ["write", [START, 0, 64, 0]],
        ["write", [START, 0, 0, 2, START, 1]],
        ["write", [START, 0, 0, 1, START + 0.5, 1]],
        ["write", [START, 0, 0, 1e300]],
        ["read", [0, 0, NaN, 0, 1]],
        ["read", [0, 0, 0, Infinity, 1]],
        ["read", [0, 0, 0, 0, -1]],
        ["summaries", [0, 0, 3, 0, 0]],
        ["close", []],
        ["delete", [-2, 0]],
      ];
      for (const [name, input] of bad) expect(() => module.call(name, input), `${name} ${input}`).toThrow("not whole");
      expect(module.store.rows_written).toBe(0);
      expect([...module.call("write", [START, 0, 0, 2, START, 1, START, NaN])]).toEqual([1, 0, 0, 1]);
    });
  });
});

describe("the object", () => {
  it("stores the batch of a device, and once if it comes again", async () => {
    const stub = site("batch");
    const t = Date.now() - 60_000;
    for (let i = 0; i < 2; i += 1) {
      expect(await stub.batch(5, batch(t))).toEqual({ kept: 7, old: 0, wrong_time: 0, not_finite: 0 });
      await evictDurableObject(stub);
    }
    const values = async (channel: number) => (await stub.read(5, channel, 0, LAST)).readings;
    expect(await values(0)).toEqual([[t, 21.37], [t + 10_000, 21.38], [t + 20_000, 21.38], [t + 30_000, 21.35]]);
    expect(await values(1)).toEqual([[t, 412], [t + 10_000, 420], [t + 30_000, 415]]);
    await runInDurableObject(stub, async (_, state) => {
      expect(await state.storage.getAlarm()).not.toBeNull();
      const module = new Module(state.storage.sql);
      expect([...(module.batch(Date.now(), 5, batch(t)) as Float64Array)]).toEqual([7, 0, 0, 0]);
      expect(module.store.rows_written).toBe(0);
      module.batch(Date.now(), 5, batch(t + 1));
      expect(module.store.rows_written).toBe(1);
    });
  });

  it("says what is wrong with a batch, stores nothing of it and goes on", async () => {
    const stub = site("batch-wrong");
    const good = batch(Date.now() - 60_000);
    const but = (at: number, byte: number) => good.with(at, byte);
    expect(await stub.batch(0, good.subarray(0, 61))).toEqual({ wrong: "cbor" });
    expect(await stub.batch(0, new Uint8Array())).toEqual({ wrong: "cbor" });
    expect(await stub.batch(0, but(55, 2))).toEqual({ wrong: "version" });
    expect(await stub.batch(0, but(3, 5))).toEqual({ wrong: "layout" });
    await runInDurableObject(stub, (object) => expect(object.batch(32_768, good)).rejects.toThrow("not whole"));
    expect(await stub.series()).toEqual([]);
    expect(await stub.batch(0, good)).toMatchObject({ kept: 7 });
  });

  it("answers as before when it has lost its memory", async () => {
    const stub = site("lost");
    const from = Date.now() - 1000 * 1000;
    const all = readings(from, 1000, 1000);
    for (let i = 0; i < 10; i += 1) {
      const told = await stub.write(3, [{ channel: 1, readings: all.slice(i * 100, (i + 1) * 100) }]);
      expect(told).toEqual({ kept: 100, old: 0, wrong_time: 0, not_finite: 0 });
      if (i % 3 === 0) await evictDurableObject(stub);
    }
    expect(await stub.read(3, 1, 0, LAST)).toEqual({ readings: all, more: false });
    expect(await stub.read(3, 1, 0, LAST, 999)).toEqual({ readings: all.slice(0, 999), more: true });
    expect(await stub.series()).toEqual([{ source: 3, channel: 1 }]);
  });

  it("keeps nothing of a write that fails, and takes it when it comes again", async () => {
    const stub = site("fails");
    const from = Date.now() - 1000 * 1000;
    const all = readings(from, 1000, 600);
    await stub.write(0, [{ channel: 0, readings: all.slice(0, 200) }]);
    const later = [{ channel: 0, readings: all.slice(200) }];
    await runInDurableObject(stub, async (object, { storage }) => {
      const rows = () => storage.sql.exec("SELECT hex(value) AS v FROM t_block UNION ALL SELECT hex(value) FROM t_open").toArray();
      const before = rows();
      // The blocks are put before the open row, which is refused.
      storage.sql.exec("CREATE TRIGGER no BEFORE UPDATE ON t_open BEGIN SELECT RAISE(ABORT, 'no room'); END");
      await expect(object.write(0, later)).rejects.toThrow("the database failed");
      expect(rows()).toEqual(before);
      expect(object.read(0, 0, 0, LAST).readings).toEqual(all.slice(0, 200));
      storage.sql.exec("DROP TRIGGER no");
      await object.write(0, later);
      expect(object.read(0, 0, 0, LAST).readings).toEqual(all);
    });
  });

  it("closes the day and deletes what is not kept, by its alarm", async () => {
    const stub = site("alarm");
    const today = Math.floor(Date.now() / DAY) * DAY;
    const from = today - 4 * DAY;
    const alarm = () => runInDurableObject(stub, (_, state) => state.storage.getAlarm());
    await stub.write(0, [{ channel: 0, readings: readings(from, MINUTE, 3 * 1440) }]);
    await stub.keep({ readings: 1, minute: 3 });
    const due = (await alarm())!;
    expect(due).toBeGreaterThan(today + DAY + HOUR);
    expect(due).toBeLessThanOrEqual(today + DAY + 2 * HOUR);
    expect(await runDurableObjectAlarm(stub)).toBe(true);
    expect(await alarm()).toBe(due);
    expect((await stub.read(0, 0, 0, LAST)).readings).toEqual([]);
    expect((await stub.summaries(0, 0, "day", from, today)).map((s) => s.count)).toEqual([1440, 1440, 1440]);
    expect((await stub.summaries(0, 0, "minute", from, today)).length).toBe(2 * 1440);
  });

  it("goes on after an alarm that failed", async () => {
    const stub = site("alarm-fails");
    const from = Math.floor(Date.now() / DAY) * DAY - 4 * DAY;
    const days = () => stub.summaries(0, 0, "day", from, from + DAY);
    await stub.write(0, [{ channel: 0, readings: readings(from, MINUTE, 1440) }]);
    await runInDurableObject(stub, async (object, { storage }) => {
      await expect(object.keep({ readings: 200_000_000 })).rejects.toThrow("days");
      // Refused by the module after the day was closed.
      storage.kv.put("keep", { readings: 200_000_000 });
      await storage.deleteAlarm();
      await object.alarm();
      // It comes again soon, with nobody writing.
      const again = (await storage.getAlarm())! - Date.now();
      expect(again).toBeGreaterThan(HOUR - MINUTE);
      expect(again).toBeLessThanOrEqual(HOUR);
    });
    expect((await days()).map((s) => s.count)).toEqual([1440]);
    await runInDurableObject(stub, async (object) => {
      await object.keep({ readings: 30 });
      await object.alarm();
    });
    expect((await days()).map((s) => s.count)).toEqual([1440]);
  });
});

describe("the door", () => {
  const ask = (path: string, init: RequestInit = {}, token = env.TOKEN) =>
    SELF.fetch(`https://door/sites/${path}`, { ...init, headers: { Authorization: `Bearer ${token}` } });
  const send = (path: string, body: unknown, method = "POST") => ask(path, { method, body: JSON.stringify(body) });

  it("takes readings and gives them back", async () => {
    const t = Date.now() - 5000;
    const body = { source: 1, channels: [{ channel: 2, readings: [[t, 21.37], [t + 1000, 21.4]] }] };
    const sent = await send("a/readings", body);
    expect([sent.status, await sent.json()]).toEqual([200, { kept: 2, old: 0, wrong_time: 0, not_finite: 0 }]);
    const range = `source=1&channel=2&from=${t - 2 * DAY}&to=${t + 1000}`;
    expect(await (await ask(`a/readings?${range}`)).json()).toEqual({ readings: body.channels[0]!.readings, more: false });
    expect(await (await ask(`a/readings?${range}&limit=1`)).json()).toEqual({ readings: [[t, 21.37]], more: true });
    const { summaries } = await (await ask(`a/summaries?${range}&step=day`)).json<{ summaries: { max: number }[] }>();
    expect(summaries.at(-1)!.max).toBe(21.4);
    expect(await (await ask("a/series")).json()).toEqual({ series: [{ source: 1, channel: 2 }] });
    expect(await (await ask("b/series")).json()).toEqual({ series: [] });
    expect((await send("a/keep", { readings: 30 }, "PUT")).status).toBe(200);
  });

  it("takes the batch of a device", async () => {
    const t = Date.now() - 60_000;
    const post = (path: string, body: Uint8Array) => ask(path, { method: "POST", body });
    const sent = await post("c/batch?source=4", batch(t));
    expect([sent.status, await sent.json()]).toEqual([200, { kept: 7, old: 0, wrong_time: 0, not_finite: 0 }]);
    const got = await ask(`c/readings?source=4&channel=1&from=${t}&to=${t}`);
    expect(await got.json()).toEqual({ readings: [[t, 412]], more: false });
    const wrong = await post("c/batch?source=4", new Uint8Array(1 << 16));
    expect([wrong.status, await wrong.json()]).toEqual([400, { wrong: "cbor" }]);
    expect((await post("c/batch?source=4", new Uint8Array((1 << 16) + 1))).status).toBe(413);
    expect((await post("c/batch", batch(t))).status).toBe(400);
  });

  it("is shut without the token", async () => {
    for (const token of ["", "wrong", `${env.TOKEN}x`]) expect((await ask("a/series", {}, token)).status).toBe(401);
    expect((await SELF.fetch("https://door/sites/a/series")).status).toBe(401);
  });

  it("says what is wrong", async () => {
    const readings = "a/readings?source=1&channel=2";
    const asked: [Promise<Response>, number][] = [
      [ask("a/nothing"), 404],
      [ask("a%2Fb/series"), 404],
      [ask("a/series", { method: "DELETE" }), 404],
      [ask(readings), 400],
      [ask(`${readings}&from=0&to=1&limit=0`), 400],
      [ask(`${readings}&from=0&to=1&limit=100001`), 400],
      [ask("a/summaries?source=1&channel=2&from=0&to=1&step=week"), 400],
      [ask(`a/summaries?source=1&channel=2&from=0&to=${START}&step=minute`), 400],
      [ask("a/readings?source=99999&channel=2&from=0&to=1"), 400],
      [ask("a/readings", { method: "POST", body: "{" }), 400],
      [send("a/readings", null), 400],
      [send("a/readings", { source: 1, channels: [{ channel: 1, readings: [[1]] }] }), 400],
      [send("a/readings", { source: 1, channels: [null] }), 400],
      [send("a/readings", { source: 1, channels: [{ channel: 64, readings: [] }] }), 400],
      [send("a/readings", { source: 1, channels: [], more: "x".repeat(1 << 20) }), 413],
      [ask("a/keep", { method: "PUT", body: new ReadableStream({ start: (it) => (it.enqueue(new TextEncoder().encode("{}")), it.close()) }) }), 411],
      [send("a/keep", { weeks: 1 }, "PUT"), 400],
      [send("a/keep", { readings: 0 }, "PUT"), 400],
      [send("a/keep", { readings: null }, "PUT"), 400],
    ];
    for (const [nth, [response, status]] of asked.entries()) {
      const got = await response;
      expect(got.status, `${nth}: ${await got.text()}`).toBe(status);
    }
  });
});
