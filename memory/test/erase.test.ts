import { env, evictDurableObject, runInDurableObject } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { client } from "../src/client";
import { Words } from "../src/words";

const SECRET = "Quorvex Zylthar";
const RIGHT = [{ subject: "$actor", predicate: "rights", op: "eq" as const, value: "erase" }];
let n = 0;

/** A shop in which one value is said in every way there is to say it. */
async function shop(value: string | number = SECRET) {
  const stub = env.SHARD.get(env.SHARD.idFromName(`erase-${n++}`));
  const s = client(stub);
  const kind = typeof value === "number" ? "number" : "string";
  await s.defineOntology({
    types: ["agent", "staff"],
    entities: { customer: { description: "Buys.", name: "full_name" } },
    predicates: {
      full_name: { domain: "customer", kind: "string" },
      allergy: { domain: "customer", kind, cardinality: "many", ...(kind === "string" && { search: true }) },
      vip: { domain: "customer", kind: "boolean" },
      helped_by: { domain: "customer", kind: "ref", range: "staff" },
      rights: { domain: "staff", kind: "string" },
      stage: { domain: "customer", kind: "string" },
      address: { domain: "customer", kind: "json" },
    },
    lifecycles: { stage: [[null, "new"], ["new", "known"], ["known", "gone"]] },
    events: { told: { description: "They told of an allergy.", about: "who", fields: { who: { kind: "ref", type: "customer" }, what: { kind } }, facts: [{ subject: "$who", predicate: "allergy", value: "$what" }], confirm: "review" } },
  } as never);
  await s.transact([{ op: "entity", id: "c1", type: "customer" }, { op: "entity", id: "c2", type: "customer" }, { op: "entity", id: "bot", type: "agent" }, { op: "entity", id: "mia", type: "staff" }, { op: "entity", id: "tom", type: "staff" }, { op: "assert", subject: "mia", predicate: "rights", value: "erase" }]);
  const writes = { allow: "allow" as const, effects: [{ op: "assert" as const, subject: "*", predicate: "*" }, { op: "claim" as const, subject: "*", predicate: "*" }, { op: "claim" as const, subject: "*", predicate: "told" }, { op: "confirm" as const, subject: "*", predicate: "*" }, { op: "confirm" as const, subject: "*", predicate: "told" }] };
  await s.definePolicy({ id: "note", action: "note", effect: "allow", effects: writes.effects, jobs: ["transact"] });
  await s.definePolicy({ id: "big", action: "big", effect: "ask", effects: writes.effects, by: RIGHT });
  await s.definePolicy({ id: "judge", action: "judgeRun", effect: "allow" });
  return { s, stub };
}
const only = (s: ReturnType<typeof client>, _: "mia") => s.definePolicy({ id: "eraser", action: "erase", effect: "allow", when: RIGHT });

/** Everywhere the store holds a text: all tables there are, the words of the indexes too. */
const everywhere = (stub: ReturnType<typeof env.SHARD.get>, ...parts: string[]) =>
  runInDurableObject(stub, (_, state) => {
    const { sql } = state.storage;
    const found: string[] = [];
    for (const { name } of sql.exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite%' AND name NOT LIKE '\\_cf%' ESCAPE '\\'").toArray()) {
      for (const row of sql.exec(`SELECT * FROM "${name}"`).toArray()) {
        const text = Object.values(row).map((v) => (v instanceof ArrayBuffer ? new TextDecoder("latin1").decode(v) : String(v))).join("\n").toLowerCase();
        // The index keeps a word without the start it shares with the one before.
        if (parts.some((p) => text.includes(p.toLowerCase()))) found.push(name);
      }
    }
    return [...new Set(found)].sort();
  });

describe("erasing", () => {
  it("leaves a value in no table, whatever way it came there", async () => {
    const { s, stub } = await shop();
    const claim = { op: "claim" as const, subject: "c1", predicate: "allergy", value: SECRET, evidence: "all that Quorvex stuff" };
    // Written past the gate, by an action, as an event, corrected, asked for and refused, and waiting still.
    const { factIds } = await s.transact([{ op: "assert", subject: "c1", predicate: "allergy", value: SECRET, validFrom: 1000, validTo: 2000 }], "a key");
    const did = await s.act({ actor: "bot", action: "note", target: "c1", params: { what: SECRET, deep: [{ [SECRET]: 1 }] }, effects: [{ op: "assert", subject: "c1", predicate: "allergy", value: SECRET, validFrom: 3000 }], job: { kind: "transact", payload: { ops: [{ op: "assert", subject: "c1", predicate: "allergy", value: SECRET }] }, runAt: Date.now() + 1e9 } }, "another key");
    const told = await s.act({ actor: "bot", action: "note", effects: [{ op: "claim", subject: "c1", predicate: "told", value: { who: "c1", what: SECRET }, evidence: `I cannot eat ${SECRET}` }] });
    await s.act({ actor: "mia", action: "note", effects: [{ op: "confirm", claim: told.claimIds[0] }] });
    await s.act({ actor: "bot", action: "note", effects: [claim] });
    await s.transact([{ op: "retract", subject: "c1", predicate: "allergy", value: SECRET, validFrom: 5000 }]);
    const waits = await s.act({ actor: "bot", action: "big", params: { about: `it is ${SECRET}` }, effects: [claim], plan: `on ${SECRET}` });
    const passed = await s.act({ actor: "bot", action: "big", effects: [claim] });
    await s.decide({ actor: "mia", actions: [passed.actionId], approve: true, standing: { until: Date.now() + 1e9 } });
    // And only said.
    const run = await s.startRun({ actor: "bot", goal: `Find food without ${SECRET}` });
    await s.addStep({ actor: "bot", run: run.id, tool: "find", input: { no: `"${SECRET}"\n` }, output: SECRET.toUpperCase(), error: `no ${SECRET}` });
    await s.endRun({ actor: "bot", run: run.id, result: "failed", reason: `${SECRET} is in all` });
    await s.judgeRun({ actor: "mia", run: run.id, reached: false, reason: `still ${SECRET}` });
    await s.proposeSkill({ actor: "bot", name: "no-such-food", when: `They cannot eat ${SECRET}`, how: `Leave out ${SECRET}`, avoid: SECRET, for: ["*"] });
    await s.addMessages({ actor: "bot", session: "t", with: "c1", messages: [{ role: "user", text: `I cannot eat quorvex  zylthar!` }, { role: "user", text: "Nor milk." }] });
    await s.summarize({ actor: "bot", session: "t", upTo: 1, text: `Cannot eat ${SECRET}` }, "a third key");
    await s.transact([{ op: "assert", subject: "c2", predicate: "allergy", value: "milk" }]);
    await runInDurableObject(stub, (_, state) => {
      state.storage.sql.exec("INSERT INTO unclear (id, at, actor, message, claim, fields, same) VALUES ('u1', 1, 'bot', ?1, ?2, '{}', ?1)", `who eats ${SECRET}?`, JSON.stringify({ op: "claim", subject: "", predicate: "told", value: { what: SECRET } }));
    });
    await s.flushIndex();
    const before = await everywhere(stub, "vex zylthar", "uorvex", "ylthar");
    expect(before).toEqual(expect.arrayContaining(["actions", "answers", "approvals", "claims", "fact_text_content", "facts", "jobs", "message_text_content", "messages", "run_text_content", "runs", "sessions", "skill_text_content", "skills", "steps", "unclear", "waiting"]));

    await only(s, "mia");
    const ask = { actor: "mia", facts: factIds };
    const p = await s.erasure(ask);
    expect(new Set(p.sure.map((x) => x.in))).toEqual(new Set(["facts", "claims", "actions", "waiting", "jobs", "approvals"]));
    expect(new Set(p.perhaps.map((x) => x.in))).toEqual(new Set(["messages", "sessions", "runs", "steps", "skills", "unclear"]));
    expect(p.stays).toEqual([]);
    expect(p.perhaps.find((x) => x.in === "messages")).toMatchObject({ of: "bot / t, message 1", text: "I cannot eat quorvex  zylthar!" });
    expect(await everywhere(stub, "vex zylthar", "uorvex", "ylthar")).toEqual(before);

    const done = await s.erase({ ...ask, plan: p.plan, reason: "asked by the customer", also: p.perhaps.map((x) => x.id) });
    expect(done.outcome).toBe("allowed");
    expect(done.notes[0]).toMatch(/backup/);
    expect(done.erased).toMatchObject({ by: "mia", reason: "asked by the customer", about: [{ subject: "c1", predicate: "allergy" }] });
    await s.flushIndex();
    await evictDurableObject(stub);
    expect(await everywhere(stub, "vex zylthar", "uorvex", "ylthar")).toEqual([]);

    // That it was done can be read, and what is left goes on.
    expect(await s.erasures({ subject: "c1" })).toEqual([done.erased]);
    // What `explain` asks by is not asked from outside, whatever it is.
    for (const source of [{}, "a1", [1]]) expect(await s.erasures({ source } as never)).toEqual([done.erased]);
    const audit = (await s.explain(did.actionId))!;
    expect(audit.facts).toEqual([]);
    expect(audit.erased).toMatchObject([{ id: done.erased!.id }]);
    expect(audit.action).toMatchObject({ actor: "bot", params: { what: "[erased]", deep: [{ "[erased]": 1 }] } });
    expect((await s.claims({ state: "pending" } as never)).length).toBe(0);
    expect((await s.inbox()).actions).toEqual([]);
    expect((await s.explain(waits.actionId))!.action.outcome).toBe("refused");
    expect((await s.jobs()).length).toBe(0);
    expect((await s.approvals())[0].revokedAt).not.toBeNull();
    expect((await s.compile({ query: "milk" })).items.map((f) => f.value)).toEqual(["milk"]);
    expect((await s.context({ actor: "bot", query: "eat", session: "t" })).recent.map((m) => m.text)).toContain("Nor milk.");
    // A late copy of the first request does not write it again.
    await expect(s.transact([{ op: "assert", subject: "c1", predicate: "allergy", value: SECRET, validFrom: 1000, validTo: 2000 }], "a key")).rejects.toThrow(/another request/);
    expect(await s.recall({ subject: "c1", predicate: "allergy", validAt: 1500 })).toEqual([]);
    await expect(s.erase({ ...ask, plan: p.plan, reason: "again" })).rejects.toThrow(/no fact/);
  });

  it("does only what was shown, and leaves what only looks the same", async () => {
    const { s, stub } = await shop("gold leaf");
    const { factIds } = await s.transact([{ op: "assert", subject: "c1", predicate: "allergy", value: "gold leaf" }, { op: "assert", subject: "c2", predicate: "allergy", value: "gold leaf" }, { op: "assert", subject: "c1", predicate: "allergy", value: "milk" }]);
    await s.addMessages({ actor: "bot", session: "t", messages: [{ role: "user", text: "A frame in gold leaf, please" }] });
    await only(s, "mia");
    const ask = { actor: "mia", facts: [factIds[0]] };
    const p = await s.erasure(ask);
    expect(p.sure.map((x) => x.in)).toEqual(["facts"]);
    expect(p.stays).toMatchObject([{ in: "facts.value", count: 1 }]);
    await expect(s.erase({ ...ask, plan: p.plan, reason: "it said gold  leaf" })).rejects.toThrow(/reason is kept/);
    await expect(s.erase({ ...ask, plan: p.plan, reason: "x", also: ["messages:99"] })).rejects.toThrow(/none of the places/);
    await s.addMessages({ actor: "bot", session: "t", messages: [{ role: "user", text: "Gold leaf!" }] });
    await expect(s.erase({ ...ask, plan: p.plan, reason: "x" })).rejects.toThrow(/look again/);
    await s.erase({ ...ask, plan: (await s.erasure(ask)).plan, reason: "x" });
    expect((await s.recall({ predicate: "allergy" })).map((f) => [f.subject, f.value])).toEqual([["c1", "milk"], ["c2", "gold leaf"]]);
    expect((await s.session({ actor: "bot", id: "t" }))!.said[0].text).toBe("A frame in gold leaf, please");
    expect(await everywhere(stub, "gold leaf")).toEqual(expect.arrayContaining(["facts", "messages"]));
  });

  it("is for who may, and can wait for a person, without a word of what goes", async () => {
    const { s, stub } = await shop();
    const { factIds } = await s.transact([{ op: "assert", subject: "c1", predicate: "allergy", value: SECRET }]);
    const ask = { actor: "bot", facts: factIds };
    await expect(s.erasure(ask)).rejects.toThrow(/may not erase/);
    expect(await s.erase({ ...ask, plan: "p", reason: "x" })).toMatchObject({ outcome: "denied", erased: null });
    await expect(s.act({ actor: "bot", action: "erase", params: {} })).rejects.toThrow(/method of its own/);
    expect(await client(stub, "bot").erasures()).toEqual([]);

    await s.definePolicy({ id: "ask", action: "erase", effect: "ask", by: RIGHT });
    const waits = await s.erase({ ...ask, plan: (await s.erasure(ask)).plan, reason: "asked for" });
    expect(waits).toMatchObject({ outcome: "waiting", erased: null });
    expect((await s.recall({ subject: "c1", predicate: "allergy" })).length).toBe(1);
    expect(JSON.stringify((await s.inbox()).actions)).not.toMatch(/Quorvex/);
    expect((await s.decide({ actor: "mia", actions: [waits.actionId], approve: true }))[0].outcome).toBe("allowed");
    expect(await everywhere(stub, "uorvex")).toEqual([]);
    expect((await s.erasures())[0]).toMatchObject({ by: "bot", actionId: waits.actionId });
    // Words are what is to go, so they are not written down to wait.
    await s.addMessages({ actor: "bot", session: "t", messages: [{ role: "user", text: "my word is hunter-two" }] });
    const p = await s.erasure({ actor: "bot", words: "hunter-two" });
    expect(await s.erase({ actor: "bot", words: "hunter-two", plan: p.plan, reason: "a password", also: [p.perhaps[0].id] })).toMatchObject({ outcome: "denied" });
  });

  it("does not do on a yes what is no more what was shown", async () => {
    const { s } = await shop();
    const { factIds } = await s.transact([{ op: "assert", subject: "c1", predicate: "allergy", value: SECRET }]);
    await s.definePolicy({ id: "ask", action: "erase", effect: "ask", by: RIGHT });
    const ask = { actor: "bot", facts: factIds };
    const { actionId } = await s.erase({ ...ask, plan: (await s.erasure(ask)).plan, reason: "x" });
    await s.addMessages({ actor: "bot", session: "t", messages: [{ role: "user", text: SECRET }] });
    await expect(s.decide({ actor: "mia", actions: [actionId], approve: true })).rejects.toThrow(/look again/);
    expect((await s.recall({ subject: "c1", predicate: "allergy" })).length).toBe(1);
  });

  it("erases numbers, yes and no, and whom one knows, and takes no part of another number", async () => {
    const { s, stub } = await shop(4712);
    const { factIds } = await s.transact([{ op: "assert", subject: "c1", predicate: "allergy", value: 4712 }, { op: "assert", subject: "c1", predicate: "vip", value: true }, { op: "assert", subject: "c1", predicate: "helped_by", value: "tom" }]);
    await s.addMessages({ actor: "bot", session: "t", messages: [{ role: "user", text: "It is 4712." }, { role: "user", text: "Not 14712 or 47123" }] });
    await only(s, "mia");
    const ask = { actor: "mia", facts: factIds };
    const p = await s.erasure(ask);
    expect(p.perhaps.map((x) => x.text)).toEqual(["It is 4712."]);
    expect(p.notes.join()).toMatch(/only where a link leads/);
    await s.erase({ ...ask, plan: p.plan, reason: "x", also: [p.perhaps[0].id] });
    expect((await s.session({ actor: "bot", id: "t" }))!.said.map((m) => m.text)).toEqual(["It is [erased].", "Not 14712 or 47123"]);
    expect(await everywhere(stub, "is 4712")).toEqual([]);
    expect((await s.profile({ id: "c1" }))!.facts).toEqual([]);
    expect(await s.entity("tom")).not.toBeNull();
  });

  it("does not tear a state out of its row, and erases a claim that was never a fact", async () => {
    const { s, stub } = await shop();
    const { factIds } = await s.transact([{ op: "assert", subject: "c1", predicate: "stage", value: "new", validFrom: 1000 }, { op: "assert", subject: "c1", predicate: "stage", value: "known", validFrom: 2000 }, { op: "assert", subject: "c1", predicate: "stage", value: "gone", validFrom: 3000 }]);
    const { claimIds } = await s.transact([{ op: "claim", subject: "c1", predicate: "allergy", value: SECRET }]);
    await only(s, "mia");
    const ask = { actor: "mia", facts: [factIds[1]] };
    await expect(s.erase({ ...ask, plan: (await s.erasure(ask)).plan, reason: "x" })).rejects.toThrow(/would have no state/);
    expect((await s.history({ subject: "c1", predicate: "stage" })).length).toBeGreaterThan(2);
    const whole = { actor: "mia", facts: factIds };
    expect((await s.erase({ ...whole, plan: (await s.erasure(whole)).plan, reason: "x" })).outcome).toBe("allowed");
    const claimed = { actor: "mia", claims: claimIds };
    await s.erase({ ...claimed, plan: (await s.erasure(claimed)).plan, reason: "x" });
    expect(await everywhere(stub, "uorvex")).toEqual([]);
  });

  it("takes what was shared from what new spaces are told, and says the others are not looked through", async () => {
    const { s, stub } = await shop();
    const { factIds } = await s.share([{ op: "entity", id: "c9", type: "customer" }, { op: "assert", subject: "c9", predicate: "allergy", value: "milk" }, { op: "assert", subject: "c9", predicate: "allergy", value: SECRET }]);
    await only(s, "mia");
    const ask = { actor: "mia", facts: [factIds.at(-1)!] };
    const p = await s.erasure(ask);
    expect(p.sure.map((x) => x.in).sort()).toEqual(["base", "facts"]);
    await s.erase({ ...ask, plan: p.plan, reason: "x" });
    expect(await everywhere(stub, "uorvex")).toEqual([]);
  });

  it("knows one who was merged by both ids, and acts for whom it is asked for", async () => {
    const { s, stub } = await shop();
    const { factIds } = await s.transact([{ op: "assert", subject: "c2", predicate: "allergy", value: SECRET }]);
    await s.definePolicy({ id: "m", action: "merge", effect: "allow" });
    expect((await s.merge({ actor: "mia", from: "c2", into: "c1" })).outcome).toBe("allowed");
    await only(s, "mia");
    const mia = client(stub, "mia");
    const ask = { facts: factIds } as never as { actor: string; facts: string[] };
    await expect(client(stub, "bot").erasure(ask)).rejects.toThrow(/may not erase/);
    await expect(mia.erasure({ ...ask, actor: "bot" })).rejects.toThrow(/for "mia" only/);
    expect((await mia.erase({ ...ask, plan: (await mia.erasure(ask)).plan, reason: "x" })).outcome).toBe("allowed");
    expect(await everywhere(stub, "uorvex")).toEqual([]);
    expect((await mia.erasures({ subject: "c2" }))[0].about).toEqual([{ subject: expect.stringMatching(/^c[12]$/), predicate: "allergy" }]);
  });

  it("takes out what was on its way to the vector index when it was erased", async () => {
    const { s, stub } = await shop();
    const { factIds } = await s.transact([{ op: "assert", subject: "c1", predicate: "allergy", value: SECRET }]);
    await s.addMessages({ actor: "bot", session: "t", messages: [{ role: "user", text: `No ${SECRET} please` }] });
    await only(s, "mia");
    await runInDurableObject(stub, async (shard) => {
      const inside = shard as unknown as { embedder: { embed(texts: string[]): Promise<number[][]> } };
      const real = inside.embedder;
      const seen: string[] = [];
      let go = () => {};
      const held = new Promise<void>((done) => (go = done));
      inside.embedder = { embed: async (texts) => { seen.push(...texts); await held; return real.embed(texts); } };
      const sending = shard.flushIndex();
      const ask = { actor: "mia", facts: factIds };
      const p = shard.erasure(ask);
      if (!p.ok) throw new Error(p.error);
      const erasing = shard.erase({ ...ask, plan: p.value.plan, reason: "x", also: p.value.perhaps.map((x) => x.id) });
      go();
      await Promise.all([sending, erasing]);
      inside.embedder = real;
      await shard.flushIndex();
      expect(seen).toContain("No [erased] please");
    });
    await runInDurableObject(stub, (_, state) => {
      const ids = state.storage.sql.exec("SELECT fact_id FROM vectors").toArray().map((r) => r.fact_id);
      expect(ids).toContain("m1");
      expect(ids).not.toContain(factIds[0]);
      expect(state.storage.sql.exec("SELECT * FROM outbox").toArray()).toEqual([]);
    });
  });

  type Shop = Awaited<ReturnType<typeof shop>>["s"];
  /** Erases what is named, with all or none of what only has the same words. */
  const wipe = async (s: Shop, ask: { facts?: string[]; claims?: string[]; words?: string }, all = true) => {
    const p = await s.erasure({ actor: "mia", ...ask });
    const done = await s.erase({ actor: "mia", ...ask, plan: p.plan, reason: "x", also: all ? p.perhaps.map((x) => x.id) : [] });
    return { p, done };
  };
  const said = (value: unknown, subject = "c1", predicate = "allergy") => ({ op: "assert" as const, subject, predicate, value }) as never;

  it("leaves what another said of themselves, though it is the same", async () => {
    const { s } = await shop();
    const mine = await s.transact([said("gold leaf")]);
    const other = await s.act({ actor: "bot", action: "note", params: { a: 1 }, effects: [{ op: "claim", subject: "c2", predicate: "allergy", value: "gold leaf", evidence: "gold leaf, they said" }] });
    await s.act({ actor: "mia", action: "note", effects: [{ op: "confirm", claim: other.claimIds[0] }] });
    await only(s, "mia");
    const { p } = await wipe(s, { facts: mine.factIds });
    expect(p.sure.map((x) => x.in)).toEqual(["facts"]);
    expect((await s.explain(other.actionId))!.claims[0]).toMatchObject({ value: "gold leaf", evidence: "gold leaf, they said" });
    expect((await s.recall({ predicate: "allergy" })).map((f) => f.subject)).toEqual(["c2"]);
  });

  it("does not get it back from an embedder that refuses, and does not send half a character for ever", async () => {
    const { s, stub } = await shop();
    const { factIds } = await s.transact([said(SECRET)]);
    await only(s, "mia");
    await runInDurableObject(stub, async (shard) => {
      const inside = shard as unknown as { embedder: { embed(texts: string[]): Promise<number[][]> } };
      const real = inside.embedder;
      let go = () => {};
      const held = new Promise<void>((done) => (go = done));
      inside.embedder = { embed: async () => { await held; throw new Error("no"); } };
      const sending = shard.flushIndex();
      const p = shard.erasure({ actor: "mia", facts: factIds });
      if (!p.ok) throw new Error(p.error);
      const erasing = shard.erase({ actor: "mia", facts: factIds, plan: p.value.plan, reason: "x" });
      go();
      await Promise.all([sending, erasing]);
      inside.embedder = real;
    });
    expect(await everywhere(stub, "uorvex")).toEqual([]);
    await s.addMessages({ actor: "bot", session: "t", messages: [{ role: "user", text: `${"a".repeat(3999)}😀b` }] });
    await runInDurableObject(stub, async (shard) => {
      const inside = shard as unknown as { embedder: { embed(texts: string[]): Promise<number[][]> } };
      const real = inside.embedder;
      let sent = 0;
      inside.embedder = { embed: async (texts) => { if (++sent > 5) throw new Error("again and again"); return real.embed(texts); } };
      await shard.flushIndex();
      expect(sent).toBe(1);
    });
  });

  it("is decided alone, and by a reason that does not hold it", async () => {
    const { s, stub } = await shop();
    const { factIds } = await s.transact([said(SECRET)]);
    const waits = await s.act({ actor: "bot", action: "big", effects: [said(SECRET)] });
    await s.definePolicy({ id: "ask", action: "erase", effect: "ask", by: RIGHT });
    const ask = { actor: "bot", facts: factIds };
    const { actionId } = await s.erase({ ...ask, plan: (await s.erasure(ask)).plan, reason: "x" });
    await expect(s.decide({ actor: "mia", actions: [actionId, waits.actionId], approve: true })).rejects.toThrow(/decided alone/);
    await expect(s.decide({ actor: "mia", actions: [actionId], approve: true, reason: `yes, ${SECRET} must go` })).rejects.toThrow(/reason is kept/);
    await s.decide({ actor: "mia", actions: [actionId], approve: true });
    await expect(s.decide({ actor: "mia", actions: [waits.actionId], approve: true })).rejects.toThrow(/waits to be decided/);
    expect(await everywhere(stub, "uorvex")).toEqual([]);
  });

  it("erases a value of several parts, in whatever order they stand", async () => {
    const { s, stub } = await shop();
    const claim = { op: "claim" as const, subject: "c1", predicate: "address", value: { street: "Quorvex Lane 5", city: "Zylthar" } };
    const told = await s.act({ actor: "bot", action: "note", params: { to: { street: "Quorvex Lane 5", city: "Zylthar" } }, effects: [claim] });
    const { factIds } = await s.act({ actor: "mia", action: "note", effects: [{ op: "confirm", claim: told.claimIds[0] }] });
    await s.act({ actor: "bot", action: "big", effects: [claim] });
    await only(s, "mia");
    const p = await s.erasure({ actor: "mia", facts: factIds });
    await expect(s.erase({ actor: "mia", facts: factIds, plan: p.plan, reason: "moved from quorvex lane 5" })).rejects.toThrow(/reason is kept/);
    await wipe(s, { facts: factIds });
    expect(await everywhere(stub, "uorvex", "ylthar")).toEqual([]);
    expect((await s.inbox()).actions).toEqual([]);
  });

  it("looks also under names that an operation uses, and keeps the operation as it is", async () => {
    const { s, stub } = await shop();
    const did = await s.act({ actor: "bot", action: "note", params: { subject: `About ${SECRET}`, type: SECRET, body: SECRET, target: "x" }, effects: [said(SECRET)] });
    await only(s, "mia");
    await wipe(s, { facts: did.factIds });
    expect(await everywhere(stub, "uorvex")).toEqual([]);
    expect((await s.explain(did.actionId))!.action.params).toEqual({ subject: "About [erased]", type: "[erased]", body: "[erased]", target: "x" });
  });

  it("asks the gate of each whose value it is, also of one who is gone", async () => {
    const { s, stub } = await shop();
    const { factIds } = await s.transact([said("milk"), said(SECRET, "c2"), said(true, "c2", "vip")]);
    await only(s, "mia");
    await s.definePolicy({ id: "not-vip", action: "erase", effect: "deny", when: [{ subject: "$target", predicate: "vip", op: "eq", value: true }] });
    await expect(s.erasure({ actor: "mia", facts: [factIds[1]] })).rejects.toThrow(/may not erase/);
    await expect(s.erasure({ actor: "mia", facts: factIds.slice(0, 2) })).rejects.toThrow(/may not erase/);
    const no = await s.erase({ actor: "mia", facts: factIds.slice(0, 2), plan: SECRET, reason: `take out ${SECRET}`, also: [SECRET] });
    expect(no).toMatchObject({ outcome: "denied", erased: null });
    expect(await everywhere(stub, "uorvex")).not.toContain("actions");
    await s.transact([{ op: "retract", subject: "c2", predicate: "vip", value: true } as never]);
    await expect(s.erasure({ actor: "mia", facts: factIds.slice(0, 2) })).rejects.toThrow(/one entity/);
    await s.transact([{ op: "retire", id: "c2" } as never]);
    expect((await wipe(s, { facts: [factIds[1]] })).done.outcome).toBe("allowed");
    expect(await everywhere(stub, "uorvex")).toEqual([]);
  });

  it("shows a rule that names it, and the reason of an erasure before", async () => {
    const { s } = await shop();
    const { factIds } = await s.transact([said(SECRET), said("milk")]);
    await only(s, "mia");
    await s.definePolicy({ id: "rule", action: "note", effect: "deny", when: [{ subject: "c1", predicate: "allergy", op: "eq", value: SECRET }] });
    const milk = { actor: "mia", facts: [factIds[1]] };
    await s.erase({ ...milk, plan: (await s.erasure(milk)).plan, reason: `like ${SECRET}` });
    const p = await s.erasure({ actor: "mia", facts: [factIds[0]] });
    expect(p.stays.map((x) => x.in)).toEqual(expect.arrayContaining(["base.body", "policies.conditions"]));
    expect(p.perhaps.map((x) => x.in).sort()).toEqual(["actions", "erased"]);
    await wipe(s, { facts: [factIds[0]] });
    expect((await s.erasures()).map((x) => x.reason).sort()).toEqual(["like [erased]", "x"]);
  });

  it("does not tear a state out after a merge", async () => {
    const { s } = await shop();
    const { factIds } = await s.transact([{ op: "assert", subject: "c2", predicate: "stage", value: "new", validFrom: 1000 }, { op: "assert", subject: "c2", predicate: "stage", value: "known", validFrom: 2000 }, { op: "assert", subject: "c2", predicate: "stage", value: "gone", validFrom: 3000 }]);
    await s.definePolicy({ id: "m", action: "merge", effect: "allow" });
    await s.merge({ actor: "mia", from: "c2", into: "c1" });
    await only(s, "mia");
    await expect(wipe(s, { facts: [factIds[1]] })).rejects.toThrow(/would have no state/);
  });

  it("takes no more than the value where a link leads", async () => {
    const { s } = await shop();
    const did = await s.act({ actor: "bot", action: "note", params: { urgent: true, credit: 5, text: "a hundred reduced, one Red" }, effects: [said(true, "c1", "vip"), said(true, "c2", "vip"), said("red")] });
    await only(s, "mia");
    await wipe(s, { facts: [did.factIds[0]] });
    await wipe(s, { facts: [did.factIds[2]] }, false);
    expect((await s.explain(did.actionId))!.action.params).toEqual({ urgent: true, credit: 5, text: "a hundred reduced, one [erased]" });
    expect((await s.recall({ predicate: "vip" })).map((f) => f.subject)).toEqual(["c2"]);

    const { s: t } = await shop(4712);
    const n = await t.act({ actor: "bot", action: "note", params: { a: 4712.5, b: 4712, c: "4712.50 or 4712." }, effects: [said(4712)] });
    await only(t, "mia");
    await wipe(t, { facts: n.factIds });
    expect((await t.explain(n.actionId))!.action.params).toEqual({ a: 4712.5, b: "[erased]", c: "4712.50 or [erased]." });
  });

  it("finds it over a line break, in JSON in JSON, cut short, and in other letters", async () => {
    const { s, stub } = await shop();
    const long = `Quorvex ${"many words of it ".repeat(300)}Zylthar`;
    const { factIds } = await s.transact([said(SECRET), said(long), said('5" "Zylthar" pipe'), said("Ünal Çelik")]);
    const run = await s.startRun({ actor: "bot", goal: "look" });
    await s.addStep({ actor: "bot", run: run.id, tool: "a", input: { text: "Quorvex\nZylthar" }, output: long });
    await s.addMessages({ actor: "bot", session: "t", messages: [{ role: "user", text: JSON.stringify({ a: JSON.stringify({ b: '5" "Zylthar" pipe' }) }) }, { role: "user", text: "ÜNAL ÇELİK" }, { role: "user", text: "Ünal Çelik".normalize("NFD") }] });
    await only(s, "mia");
    await wipe(s, { facts: factIds });
    await s.flushIndex();
    expect(await everywhere(stub, "uorvex", "ylthar", "elik", "ELİK")).toEqual([]);
  });

  it("takes whom one knows by all their ids", async () => {
    const { s } = await shop();
    const { factIds } = await s.transact([{ op: "entity", id: "s1", type: "staff" }, { op: "entity", id: "s2", type: "staff" }, said("s2", "c1", "helped_by")] as never);
    await s.definePolicy({ id: "m", action: "merge", effect: "allow" });
    await s.merge({ actor: "mia", from: "s2", into: "s1" });
    await only(s, "mia");
    await wipe(s, { facts: [factIds.at(-1)!] });
    expect(await s.history({ subject: "c1", predicate: "helped_by" })).toEqual([]);
  });

  it("is refused if what was shown now says more", async () => {
    const { s } = await shop();
    const { factIds } = await s.transact([said(SECRET)]);
    await s.addMessages({ actor: "bot", session: "t", messages: [{ role: "user", text: "a" }, { role: "user", text: "b" }] });
    await s.summarize({ actor: "bot", session: "t", upTo: 1, text: `No ${SECRET}` });
    await only(s, "mia");
    const ask = { actor: "mia", facts: factIds };
    const p = await s.erasure(ask);
    await s.summarize({ actor: "bot", session: "t", upTo: 2, text: `No ${SECRET}, and they moved` });
    await expect(s.erase({ ...ask, plan: p.plan, reason: "x", also: p.perhaps.map((x) => x.id) })).rejects.toThrow(/look again/);
  });

  it("asks the gate of words too, though they stand beside a fact", async () => {
    const { s } = await shop();
    const { factIds } = await s.transact([said("milk")]);
    await s.addMessages({ actor: "bot", session: "t", with: "c2", messages: [{ role: "user", text: "Verysecret" }] });
    await s.definePolicy({ id: "of-milk", action: "erase", effect: "allow", when: [{ subject: "$target", predicate: "allergy", op: "eq", value: "milk" }] });
    expect((await s.erasure({ actor: "mia", facts: factIds })).sure.length).toBeGreaterThan(0);
    await expect(s.erasure({ actor: "mia", facts: factIds, words: "Verysecret" })).rejects.toThrow(/may not erase/);
  });

  it("is not stopped by its own record, and forgets no answer to another", async () => {
    const { s } = await shop();
    const { factIds } = await s.transact([said("low"), said("policy")]);
    const other = { actor: "bot", action: "note", effects: [said("milk", "c2")] };
    const first = await s.act(other, "of another");
    await only(s, "mia");
    expect((await wipe(s, { facts: [factIds[0]] }, false)).done.outcome).toBe("allowed");
    expect((await wipe(s, { facts: [factIds[1]] }, false)).done.outcome).toBe("allowed");
    expect(await s.act(other, "of another")).toEqual(first);
  });

  it("knows whose a row is after an id was given up to another", async () => {
    const { s, stub } = await shop();
    const { factIds } = await s.transact([said(SECRET, "c2")]);
    await s.definePolicy({ id: "m", action: "merge", effect: "allow" });
    await s.merge({ actor: "mia", from: "c2", into: "c1" });
    // As a space does when a shared entity takes the id.
    await runInDurableObject(stub, (_, state) => {
      state.storage.sql.exec("INSERT INTO given_up (id, into_id, names, tx) SELECT id, into_id, names, tx + 1 FROM merged WHERE id = 'c2'");
      state.storage.sql.exec("DELETE FROM merged WHERE id = 'c2'");
    });
    const mine = await s.transact([{ op: "entity", id: "c2", type: "customer" }, said(SECRET, "c2")] as never);
    await only(s, "mia");
    const { p, done } = await wipe(s, { facts: mine.factIds });
    expect(p.sure.filter((x) => x.in === "facts").length).toBe(1);
    expect(done.erased!.about[0].subject).toBe("c2");
    await s.definePolicy({ id: "not-c1", action: "erase", effect: "deny", when: [{ subject: "$target", predicate: "allergy", op: "eq", value: SECRET }] });
    await expect(s.erasure({ actor: "mia", facts: factIds })).rejects.toThrow(/may not erase/);
    await s.definePolicy({ id: "not-c1", action: "note", effect: "allow" });
    await wipe(s, { facts: factIds });
    expect(await everywhere(stub, "uorvex")).toEqual([]);
  });

  it("knows whom a link led to when it was written", async () => {
    const { s, stub } = await shop();
    const helped = (value: string) => ({ op: "assert" as const, subject: "c1", predicate: "helped_by", value });
    const old = await s.act({ actor: "bot", action: "note", target: "c1", params: { who: "tom" }, effects: [helped("tom")], job: { kind: "transact", payload: { ops: [helped("tom")] }, runAt: Date.now() + 1e9 } });
    // Asked for and said yes to, for some time.
    const { actionId } = await s.act({ actor: "bot", action: "big", effects: [helped("tom")] });
    await s.decide({ actor: "mia", actions: [actionId], approve: true, standing: { until: Date.now() + 1e9 } });
    await s.definePolicy({ id: "m", action: "merge", effect: "allow" });
    await s.transact([{ op: "entity", id: "tom2", type: "staff" }]);
    await s.merge({ actor: "mia", from: "tom", into: "tom2" });
    await runInDurableObject(stub, (_, state) => {
      state.storage.sql.exec("INSERT INTO given_up (id, into_id, names, tx) SELECT id, into_id, names, tx + 1 FROM merged WHERE id = 'tom'");
      state.storage.sql.exec("DELETE FROM merged WHERE id = 'tom'");
    });
    // Another is Tom now, and helped c2; and c1 was helped once more by the one of old.
    const other = await s.transact([{ op: "entity", id: "tom", type: "staff" }, { ...helped("tom"), subject: "c2" }] as never);
    await s.transact([{ op: "retract", subject: "c1", predicate: "helped_by" }]);
    // It names the Tom of now too.
    const again = await s.act({ actor: "bot", action: "note", target: "c1", params: { by: "tom2", told: "tom" }, effects: [helped("tom2")] });
    await s.transact([{ op: "retract", subject: "c1", predicate: "helped_by" }]);
    const newer = await s.transact([helped("tom")]);
    await only(s, "mia");
    const p = await s.erasure({ actor: "mia", facts: old.factIds });
    const rows = new Set(p.sure.filter((x) => x.in === "facts").map((x) => x.of.split(", ")[1]));
    for (const id of [...old.factIds, ...again.factIds]) expect(rows).toContain(id);
    for (const id of [...other.factIds, ...newer.factIds]) expect(rows).not.toContain(id);
    await s.erase({ actor: "mia", facts: old.factIds, plan: p.plan, reason: "x", also: p.perhaps.map((x) => x.id) });
    expect((await s.explain(old.actionId))!.action.params).toEqual({ who: "[erased]" });
    expect((await s.explain(again.actionId))!.action.params).toEqual({ by: "[erased]", told: "tom" });
    await runInDurableObject(stub, (_, state) => {
      const left = [["waiting", "request"], ["approvals", "request"], ["jobs", "payload"]].map(([table, column]) => state.storage.sql.exec(`SELECT ${column} AS text FROM ${table}`).toArray().map((x) => String(x.text)));
      for (const texts of left) {
        expect(texts.length).toBeGreaterThan(0);
        for (const text of texts) expect(text).toMatch(/"value":"\[erased\]"/);
      }
    });
    expect(await s.recall({ subject: "c1", predicate: "helped_by" })).toMatchObject([{ factId: newer.factIds[0], value: "tom" }]);
    expect(await s.recall({ subject: "c2", predicate: "helped_by" })).toMatchObject([{ factId: other.factIds[0], value: "tom" }]);
  });

  it("finds a value whose letters are written by their numbers, or their marks in another order", async () => {
    const { s, stub } = await shop("Tr\u1eadnvex Zylthar");
    const { factIds } = await s.transact([said("Tr\u1eadnvex Zylthar")]);
    const ways = ["eat Tr\u00e2\u0323nvex Zylthar", "eat Tra\u0302\u0323nvex Zylthar", "eat Tra\u0323\u0302nvex Zylthar", "eat Tr\\u1eadnvex \\u005aylthar", "eat Tr\u1eadnvex \\u005a\\u0079lthar"];
    await s.addMessages({ actor: "bot", session: "t", messages: ways.map((text) => ({ role: "user" as const, text })) });
    await only(s, "mia");
    const p = await s.erasure({ actor: "mia", facts: factIds });
    expect(p.perhaps.filter((x) => x.in === "messages").length).toBe(ways.length);
    await wipe(s, { facts: factIds });
    expect((await s.session({ actor: "bot", id: "t" }))!.said.map((m) => m.text)).toEqual(ways.map(() => "eat [erased]"));
    expect(await everywhere(stub, "nvex", "lthar")).toEqual([]);
  });

  it("finds a word of which only some letters are written by their numbers", async () => {
    const { s } = await shop();
    const { factIds } = await s.transact([said("\u6771\u4eac\u90fd\u5e81")]);
    const ways = ["\u6771\\u4eac\u90fd\u5e81", "\\u6771\u4eac\u90fd\u5e81", "\u6771\u4eac\u90fd\\u5E81"];
    await s.addMessages({ actor: "bot", session: "t", messages: ways.map((text) => ({ role: "user" as const, text })) });
    await only(s, "mia");
    expect((await s.erasure({ actor: "mia", facts: factIds })).perhaps.filter((x) => x.in === "messages").length).toBe(ways.length);
  });

  it("takes what is very long, and one of very many ids", async () => {
    const { s, stub } = await shop();
    const long = `Quorvex ${"many words ".repeat(5400)}`;
    const { factIds } = await s.transact([said(long)]);
    await s.addMessages({ actor: "bot", session: "t", messages: [{ role: "user", text: `so: ${long}` }] });
    await runInDurableObject(stub, (_, state) => {
      for (let i = 0; i < 150; i++) state.storage.sql.exec("INSERT INTO merged (id, into_id, names, tx) VALUES (?, 'c1', '[]', 1)", `old-${i}`);
    });
    await only(s, "mia");
    await wipe(s, { facts: factIds });
    expect(await everywhere(stub, "uorvex")).toEqual([]);
  });

  it("sees that a text of the same length says something else, and that another has it now", async () => {
    const { s } = await shop();
    const { factIds } = await s.transact([said(SECRET)]);
    await s.addMessages({ actor: "bot", session: "t", messages: [{ role: "user", text: "a" }, { role: "user", text: "b" }] });
    await s.summarize({ actor: "bot", session: "t", upTo: 1, text: `No ${SECRET}` });
    await only(s, "mia");
    const ask = { actor: "mia", facts: factIds };
    let { plan } = await s.erasure(ask);
    await s.summarize({ actor: "bot", session: "t", upTo: 2, text: `Ok ${SECRET}` });
    await expect(s.erase({ ...ask, plan, reason: "x" })).rejects.toThrow(/look again/);
    ({ plan } = await s.erasure(ask));
    await s.transact([said(SECRET, "c2")]);
    await expect(s.erase({ ...ask, plan, reason: "x" })).rejects.toThrow(/look again/);
  });

  it("erases a number that is said as words", async () => {
    const { s } = await shop();
    const did = await s.act({ actor: "bot", action: "note", params: { pin: 4711228 } });
    await only(s, "mia");
    await wipe(s, { words: "4711228" });
    expect((await s.explain(did.actionId))!.action.params).toEqual({ pin: "[erased]" });
  });
});

describe("finding words", () => {
  const out = (said: (string | number)[], text: string, whole = false) => new Words(said).out(text, whole);
  const G = "[erased]";

  it("takes the longer of two, and what they share", () => {
    expect(out(["Quorvex", "Quorvex Zylthar"], "I am Quorvex Zylthar.")).toBe(`I am ${G}.`);
    expect(out(["one two", "two three"], "one two three four")).toBe(`${G} four`);
  });
  it("knows how JSON writes a letter, once and within itself", () => {
    expect(out(["https://ex.com/Zylthar"], '"https:\\/\\/ex.com\\/Zylthar"')).toBe(`"${G}"`);
    expect(out(["Ünal Zyltharé"], '{"a":"\\u00dcnal Zylthar\\u00e9"}')).toBe(`{"a":"${G}"}`);
    expect(out(["a\fb\u0007c"], JSON.stringify("x a\fb\u0007c"))).toBe(`"x ${G}"`);
    expect(out(["东京都"], "\\u4e1c\\u4eac\\u90fd")).toBe(G);
    expect(new Words(["东京都"]).parts.some((p) => "\\u4E1C\\u4EAC".toLowerCase().includes(p))).toBe(true);
    const mixed = new Words(["3丁目15号棟"]);
    const escaped = "3\\u4e01\\u76ee15\\u53f7\\u68df";
    expect(mixed.out(escaped)).toBe(G);
    expect(mixed.parts.some((p) => escaped.includes(p))).toBe(true);
    expect(out(["ΝΙΚΟΣ"], "ο Νικος")).toBe(`ο ${G}`);
    const path = "C:\\new\\\\srv";
    for (let text = path, k = 0; k < 4; k++, text = JSON.stringify(text)) expect(out([path], text)).toContain(G);
  });
  it("takes no part of a letter, a word or a number", () => {
    expect(out(["Ce", "하나"], "Çe, C\u0327e, 한")).toBe("Çe, C\u0327e, 한");
    expect(out(["בית"], "הביתה בית", true)).toBe(`הביתה ${G}`);
    expect(out(["京都"], "東京都に", true)).toBe(`東${G}に`);
    expect(out([5], "12,5 kg, -5, 5, 5.5 and 5.", true)).toBe(`12,5 kg, -5, ${G}, 5.5 and ${G}.`);
    // A person is shown what may be two numbers.
    expect(out([4712], "[1,4712,3]")).toBe(`[1,${G},3]`);
  });
  it("finds what is left of it at every cut", () => {
    const value = 'Quorvex"Zylthar"Password-1234';
    const cut = "\n[99 characters left out]\n";
    expect(out([value], `a ${value.slice(0, 15)}${cut}${value.slice(-9)} b ${value.slice(0, 20)}${cut}c`)).toBe(`a ${G}${cut}${G} b ${G}${cut}c`);
    expect(out([value], `${JSON.stringify(value).slice(1, 20)}${cut}`)).toBe(`${G}${cut}`);
    expect(out([value], `${"x".repeat(3988)}${value.slice(0, 12)}`)).toBe(`${"x".repeat(3988)}${G}`);
    expect(out([value], `none${cut}none`)).toBe(`none${cut}none`);
  });
  it("is quick on what repeats", () => {
    const start = Date.now();
    for (const [v, t] of [["\\\\srv\\Zylthar", "\\".repeat(1e5)], ['"Zylthar', "\\".repeat(1e5)], ["a".repeat(5000), `${"a".repeat(4999)}b`.repeat(20)], ["many ".repeat(1e4), `${"many ".repeat(9999)}\n[9 characters left out]\n`]]) out([v], t);
    expect(Date.now() - start).toBeLessThan(3000);
  });
});
