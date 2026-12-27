import { applyD1Migrations, env, evictDurableObject, runInDurableObject, SELF } from "cloudflare:test";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import contract from "../../../docs/edge/contracts/06-cloud-link.md?raw";
import { link } from "../src/link";
import { register, REMEMBERED } from "../src/registry";
import { batch, Device } from "./device.mjs";
import type { Site, Trouble } from "./worker";

const SERVER = Uint8Array.fromHex("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c");
const MINUTE = 60_000;
const LAST = 2 ** 42 - 1;

const siteOf = (name: string) => (env.SITE as unknown as DurableObjectNamespace<Site>).getByName(name);
const post = (path: string, body: BodyInit, headers = {}) => SELF.fetch(`https://gateway${path}`, { method: "POST", body, headers });
const admin = (path: string, body: unknown, token = env.TOKEN) => post(path, JSON.stringify(body), { Authorization: `Bearer ${token}` });
const rows = (site: string) => runInDurableObject(siteOf(site), (object) => object.rows);
const trouble = (site: string, ...troubles: Trouble[]) => runInDurableObject(siteOf(site), (object) => void (object.troubles = troubles));

/** A device that is registered. */
async function registered(site: string) {
  const device = await Device.make(SERVER);
  const response = await admin("/v1/devices", await device.registration(site, "apac"));
  expect(response.status).toBe(200);
  const { source } = await response.json<{ source: number }>();
  return { device, source };
}

/** One sync, whose answer the device takes. */
async function sync(device: Device) {
  const request = await device.request();
  const response = await post("/v1/link", request);
  expect(response.status).toBe(200);
  expect(response.headers.get("Content-Type")).toBe("application/cose");
  return device.take(request, await response.bytes());
}

/** 5 rows of 2 channels, a minute apart, the `nth` of its kind. */
const T = Math.floor(Date.now() / MINUTE) * MINUTE - 24 * 60 * MINUTE;
const five = (nth: number) => batch(T + nth * 5 * MINUTE, MINUTE, [[2137, 2138, 2138, 2135, nth], [500, 501, 502, 503, nth]]);
const times = (count: number) => Array.from({ length: count }, (_, i) => T + i * MINUTE);
const stored = async (site: string, source: number, channel = 0) => (await siteOf(site).read(source, channel, 0, LAST)).readings;

beforeAll(() => applyD1Migrations(env.DEVICES, (env as unknown as { MIGRATIONS: Parameters<typeof applyD1Migrations>[1] }).MIGRATIONS));
afterEach(() => vi.restoreAllMocks());

describe("a sync", () => {
  it("stores the telemetry and says so, signed", async () => {
    const { device, source } = await registered("sync");
    device.publish("telemetry/env", five(0));
    device.publish("telemetry", five(1));
    const before = Date.now();
    const told = await sync(device);
    expect(told).toMatchObject({ v: 1, up_ack: 2, events_ack: 0, down: [] });
    expect(told.error).toBeUndefined();
    expect(told.now_ms).toBeGreaterThanOrEqual(before);
    expect(device.kept).toEqual([]);
    expect((await stored("sync", source)).map(([t]) => t)).toEqual(times(10));
    expect((await stored("sync", source, 1))[1]).toEqual([T + MINUTE, 5.01]);
    // With nothing to say it is answered too, for the time.
    expect((await sync(device)).up_ack).toBeUndefined();
  });

  it("answers the example of the contract with the example", async () => {
    const example = (heading: string) => Uint8Array.fromHex(contract.slice(contract.indexOf(heading)).split("```")[1]!.replace(/\s/g, ""));
    const [request, response] = [example("The request, 328 bytes"), example("The response, 189 bytes")];
    const id = "01936f8e2c007abc8def0123456789ab";
    const public_key = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
    expect((await admin("/v1/devices", { id, public_key, site: "example", hint: "weur" })).status).toBe(200);
    vi.spyOn(Date, "now").mockReturnValue(1_793_491_260_000);
    const answered = await link(new Request("https://gateway/v1/link", { method: "POST", body: request }), env);
    expect((await answered.bytes()).toHex()).toBe(response.toHex());
  });

  it("acknowledges up to what it does not take yet", async () => {
    const { device, source } = await registered("others");
    device.publish("telemetry/env", five(0));
    device.publish("telemetryx", five(1));
    device.publish("telemetry/env", five(2));
    const told = await sync(device);
    expect([told.up_ack, told.error![0]]).toEqual([1, 9]);
    expect(device.kept.map(([seq]) => seq)).toEqual([2, 3]);
    // The telemetry after it is stored all the same, and once.
    expect((await stored("others", source)).map(([t]) => t)).toEqual([...times(5), ...times(15).slice(10)]);
    const wrote = await rows("others");
    // What is first is not acknowledged at all.
    expect((await sync(device)).up_ack).toBeUndefined();
    expect(await rows("others")).toBe(wrote);
  });

  it("has a device drop a batch that is wrong, and says why", async () => {
    const { device, source } = await registered("wrong");
    device.publish("telemetry/env", Uint8Array.of(0xff));
    device.publish("telemetry/env", five(0));
    const told = await sync(device);
    expect(told.up_ack).toBe(2);
    expect(told.error).toEqual([2, "message 1: cbor"]);
    expect(await stored("wrong", source)).toHaveLength(5);
    // Also if nothing comes after it.
    device.publish("telemetry/env", Uint8Array.of(0xff));
    expect((await sync(device)).up_ack).toBe(3);
  });

  it("says that readings were left out by their time", async () => {
    const { device, source } = await registered("ahead");
    device.publish("telemetry", batch(Date.now() + 9 * MINUTE, 10 * MINUTE, [[1, 2]]));
    const told = await sync(device);
    expect([told.up_ack, told.error]).toEqual([1, [2, "message 1: 0 old, 1 of a wrong time"]]);
    expect(await stored("ahead", source)).toHaveLength(1);
  });

  it("takes 64 messages of a request, and the others the next time", async () => {
    const { device, source } = await registered("many");
    for (let i = 0; i < 70; i += 1) device.publish("telemetry", five(i));
    expect((await sync(device)).up_ack).toBe(64);
    expect((await sync(device)).up_ack).toBe(70);
    expect((await stored("many", source)).map(([t]) => t)).toEqual(times(350));
  });

  it("answers what is signed and no request, and stores nothing", async () => {
    const { device } = await registered("version");
    device.publish("telemetry", five(0));
    const request = await device.request({ document: { ...device.document(), v: 2 } });
    const response = await post("/v1/link", request);
    const told = await device.take(request, await response.bytes());
    expect([told.up_ack, told.error![0]]).toEqual([undefined, 2]);
    expect(await siteOf("version").series()).toEqual([]);
  });

  it("writes no row more than the batches alone", async () => {
    const { device } = await registered("rows");
    const direct = siteOf("rows-direct");
    await direct.where();
    const [before, alone] = [await rows("rows"), await rows("rows-direct")];
    for (let i = 0; i < 60; i += 1) {
      device.publish("telemetry", five(i));
      await sync(device);
      await direct.batch(0, five(i));
    }
    const wrote = (await rows("rows-direct")) - alone;
    expect(wrote).toBeGreaterThanOrEqual(60);
    expect((await rows("rows")) - before).toBe(wrote);
  });
});

describe("nobody else gets in", () => {
  /** The status, with no word in the answer. */
  const status = async (request: Uint8Array) => {
    const response = await post("/v1/link", request);
    if (response.status !== 200) expect(await response.text()).toBe("");
    return response.status;
  };

  it("by another key, id, type or key id", async () => {
    const [{ device }, { device: other }] = [await registered("locked"), await registered("locked")];
    const unknown = await Device.make(SERVER);
    for (const one of [device, other, unknown]) one.publish("telemetry", five(0));
    const before = await rows("locked");
    expect(await status(await unknown.request())).toBe(403);
    // A device that is registered, as another.
    expect(await status(await device.request({ key: other.keys.privateKey }))).toBe(403);
    expect(await status(await device.request({ document: { ...device.document(), device: other.id }, kid: other.id.subarray(0, 8) }))).toBe(403);
    expect(await status(await device.request({ kid: other.id.subarray(0, 8) }))).toBe(400);
    expect(await status(await device.request({ type: "edge-link-res" }))).toBe(400);
    expect(await status(new Uint8Array())).toBe(400);
    // Before the object is asked, which makes its tables.
    expect(await rows("locked")).toBe(before);
    expect(await siteOf("locked").series()).toEqual([]);
    expect(await status(await device.request())).toBe(200);
  });

  it("with a request of which any byte was changed", async () => {
    const { device } = await registered("changed");
    device.publish("telemetry", five(0));
    const request = await device.request();
    const seen = new Set<number>();
    for (let at = 0; at < request.length; at += 1) seen.add(await status(request.with(at, request[at]! ^ 1)));
    expect([...seen].sort()).toEqual([400, 403]);
    expect(await siteOf("changed").series()).toEqual([]);
  });

  it("once it is revoked, here at once and elsewhere within a minute", async () => {
    const [{ device }, { device: other }] = [await registered("revoked"), await registered("revoked")];
    await sync(device);
    await sync(other);
    expect((await admin(`/v1/devices/${device.id.toHex()}/revoke`, {})).status).toBe(200);
    expect(await status(await device.request())).toBe(403);
    expect((await admin("/v1/devices", await device.registration("revoked"))).status).toBe(409);
    // As if another instance of the gateway had been asked.
    await env.DEVICES.prepare("UPDATE devices SET revoked = 1 WHERE id = ?").bind(other.id.toHex()).run();
    expect(await status(await other.request())).toBe(200);
    const now = Date.now();
    vi.spyOn(Date, "now").mockReturnValue(now + REMEMBERED);
    const late = await link(new Request("https://gateway/v1/link", { method: "POST", body: await other.request() }), env);
    expect(late.status).toBe(403);
  });

  it("with more than 64 KiB", async () => {
    expect(await status(new Uint8Array((1 << 16) + 1))).toBe(413);
    expect(await status(new Uint8Array(1 << 16))).toBe(400);
  });

  it("to the register without its token", async () => {
    const asked = await (await Device.make(SERVER)).registration("shut", "apac");
    for (const token of ["", "wrong", `${env.TOKEN}x`]) {
      expect((await admin("/v1/devices", asked, token)).status).toBe(401);
      expect((await admin(`/v1/devices/${asked.id}/revoke`, {}, token)).status).toBe(401);
    }
    expect((await SELF.fetch("https://gateway/v1/devices")).status).toBe(404);
    expect((await post("/v1/other", "")).status).toBe(404);
  });
});

describe("a response", () => {
  it("is refused by the device if it was changed or answers another request", async () => {
    const { device } = await registered("response");
    const [one, two] = [await device.request(), await device.request()];
    const response = await (await post("/v1/link", one)).bytes();
    await device.take(one, response);
    await expect(device.take(two, response)).rejects.toThrow("another request");
    for (let at = 0; at < response.length; at += 1) {
      await expect(device.take(one, response.with(at, response[at]! ^ 1))).rejects.toThrow();
    }
  });
});

describe("what is lost", () => {
  /** Has a device send until all is acknowledged, its answers lost as `lost`
   *  says, and the object without its memory after each failure. Gives how
   *  often it was sent, and the rows that were written. */
  async function until(device: Device, site: string, lost: boolean[] = []) {
    let tries = 0;
    let wrote = 0;
    while (device.kept.length > 0) {
      if ((tries += 1) > 20) throw new Error("it is never acknowledged");
      const request = await device.request();
      const response = await post("/v1/link", request);
      if (response.status === 503) {
        wrote += await rows(site);
        await evictDurableObject(siteOf(site));
        continue;
      }
      expect(response.status).toBe(200);
      const answer = await response.bytes();
      if (lost.shift()) continue;
      await device.take(request, answer);
    }
    return { tries, wrote: wrote + (await rows(site)) };
  }

  it("is sent again, and stored once", async () => {
    const without = await registered("lost-none");
    for (let i = 0; i < 3; i += 1) without.device.publish("telemetry", five(i));
    const { wrote } = await until(without.device, "lost-none");
    const expected = await stored("lost-none", without.source);

    // The object lost before and after each of three batches, and the answer.
    const troubles: Trouble[][] = [];
    for (let at = 0; at < 3; at += 1) for (const kind of ["before", "after"] as const) troubles.push([...Array<Trouble>(at).fill("none"), kind]);
    for (const [nth, all] of [[], ...troubles].entries()) {
      for (const answers of [[], [true], [true, true]]) {
        const site = `lost-${nth}-${answers.length}`;
        const { device, source } = await registered(site);
        for (let i = 0; i < 3; i += 1) device.publish("telemetry", five(i));
        await trouble(site, ...all);
        const tries = 1 + answers.length + (all.length > 0 ? 1 : 0);
        expect(await until(device, site, [...answers]), site).toEqual({ tries, wrote });
        await evictDurableObject(siteOf(site));
        expect(await stored(site, source), site).toEqual(expected);
      }
    }
  });

  it("is never acknowledged: a request that failed has no answer", async () => {
    const { device } = await registered("no-answer");
    device.publish("telemetry", five(0));
    device.publish("telemetry", five(1));
    await trouble("no-answer", "none", "before");
    const response = await post("/v1/link", await device.request());
    expect([response.status, await response.text()]).toEqual([503, ""]);
  });
});

describe("the register", () => {
  /** The gateway's environment, with what the sites are asked for with. */
  function watched() {
    const asked: [string, unknown][] = [];
    const SITE = {
      getByName(name: string, options: unknown) {
        asked.push([name, options]);
        return siteOf(name);
      },
    };
    return { asked, env: { ...env, DEVICES: env.DEVICES, SITE } as unknown as Env };
  }

  it("makes the object of a site where it is to be, and asks for it there", async () => {
    const { asked, env } = watched();
    const device = await Device.make(SERVER);
    expect(await register(env, await device.registration("place", "weur"))).toEqual({ site: "place", source: 0, place: "TST" });
    expect(await runInDurableObject(siteOf("place"), (_, state) => state.storage.kv.get("made"))).toBe(true);
    device.publish("telemetry", five(0));
    await link(new Request("https://gateway/v1/link", { method: "POST", body: await device.request() }), env);
    expect(asked).toEqual(Array(2).fill(["place", { locationHint: "weur" }]));
  });

  it("gives every device of a site a source of its own, at once too", async () => {
    const devices = await Promise.all(Array.from({ length: 20 }, () => Device.make(SERVER)));
    const asked = await Promise.all(devices.map((device) => device.registration("sources", "apac")));
    // Each twice, as one whose answer was lost asks again.
    const told = await Promise.all([...asked, ...asked].map(async (one) => (await admin("/v1/devices", one)).json<{ source: number }>()));
    const sources = told.map(({ source }) => source);
    expect(sources.slice(0, 20)).toEqual(sources.slice(20));
    expect(sources.slice(0, 20).sort((a, b) => a - b)).toEqual(Array.from({ length: 20 }, (_, i) => i));
    // One that was revoked keeps its own.
    await admin(`/v1/devices/${asked[19]!.id}/revoke`, {});
    expect((await registered("sources")).source).toBe(20);
    expect((await registered("sources-other")).source).toBe(0);
  });

  it("gives an id to one of two devices that ask for it at once", async () => {
    for (let i = 0; i < 10; i += 1) {
      const [one, two] = await Promise.all([1, 2].map(async () => (await Device.make(SERVER)).registration("race", "apac")));
      const told = await Promise.all([one!, { ...two!, id: one!.id! }].map(async (asked) => (await admin("/v1/devices", asked)).status));
      expect(told.sort()).toEqual([200, 409]);
    }
  });

  it("refuses what it cannot do", async () => {
    const { device } = await registered("refuses");
    const good = await device.registration("refuses", "apac");
    const fresh = await (await Device.make(SERVER)).registration("refuses");
    const cases: [unknown, number][] = [
      [null, 400],
      [[], 400],
      [{ ...good, id: "AB" }, 400],
      [{ ...good, public_key: "00" }, 400],
      [{ ...good, site: "a/b" }, 400],
      [{ ...good, hint: "mars" }, 400],
      [{ ...good, more: 1 }, 400],
      // A device with another key or site, which does not make the site; a
      // new site without a hint; and one that is to move.
      [{ ...good, public_key: fresh.public_key }, 409],
      [{ ...good, site: "refuses-new", hint: "apac" }, 409],
      [{ ...fresh, site: "refuses-new" }, 400],
      [{ ...good, hint: "weur" }, 409],
    ];
    for (const [asked, status] of cases) expect((await admin("/v1/devices", asked)).status, JSON.stringify(asked)).toBe(status);
    expect((await admin(`/v1/devices/${"0".repeat(32)}/revoke`, {})).status).toBe(404);
    // A site that is known needs no hint; one that is full takes no more.
    expect((await admin("/v1/devices", fresh)).status).toBe(200);
    await env.DEVICES.prepare("UPDATE devices SET source = 32767 WHERE id = ?").bind(fresh.id).run();
    expect((await admin("/v1/devices", await (await Device.make(SERVER)).registration("refuses"))).status).toBe(409);
    // One that is there already still has its answer.
    expect((await admin("/v1/devices", fresh)).status).toBe(200);
  });
});
