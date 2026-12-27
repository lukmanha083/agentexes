// How many turns of its spaces can one common memory serve? See research.md §27.
//   npx vitest run --config eval/common-load.config.ts
//
// It costs nothing: the local Workers runtime, no model. All objects share one
// thread here, so this tells what a call costs the common memory, and not how
// much a platform bears.

import { env, runInDurableObject } from "cloudflare:test";
import { it } from "vitest";
import { client, spaceClient } from "../src/client";

const WORDS = Array.from({ length: 3000 }, (_, i) => `${"bdfgklmnprst"[i % 12]}${"aeiou"[i % 5]}${"bdfgklmnprst"[(i * 7 + (i / 12 | 0)) % 12]}${"aeiou"[(i / 5 | 0) % 5]}${(i / 60 | 0).toString(36)}`);
let seed = 1;
const pick = (n: number) => { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return (seed >> 8) % n; };
// Some words are in many texts, as in any language.
const text = (n: number) => Array.from({ length: n }, () => WORDS[Math.floor(WORDS.length * (pick(1000) / 1000) ** 3)]).join(" ");

/** Milliseconds a call, with 20 on their way at any time; the best of three. */
async function cost(calls: number, call: (i: number) => Promise<unknown>): Promise<number> {
  const once = async () => {
    let next = 0;
    const began = performance.now();
    await Promise.all(Array.from({ length: 20 }, async () => { while (next < calls) await call(next++); }));
    return (performance.now() - began) / calls;
  };
  const all = [await once(), await once(), await once()];
  return Math.min(...all);
}

async function platform(facts: number, skills: number) {
  const tenant = `load-${facts}`;
  const stub = env.SHARD.get(env.SHARD.idFromName(tenant));
  const common = client(stub);
  await common.defineOntology({ types: ["agent", "staff", "product", "person"], predicates: {
    says: { domain: "product", kind: "string", search: true }, price: { domain: "product", kind: "number" }, role: { domain: "staff", kind: "string" }, likes: { domain: "person", kind: "string", search: true },
  } } as never);
  await common.share([{ op: "entity", id: "bot", type: "agent" }, { op: "entity", id: "ci", type: "staff" }, { op: "assert", subject: "ci", predicate: "role", value: "lead" }]);
  await common.definePolicy({ id: "w", action: "writeSkill", effect: "allow", when: [{ subject: "$actor", predicate: "role", op: "eq", value: "lead" }] } as never);
  const ids: string[] = [];
  for (let at = 0; at < facts; at += 200) {
    await common.transact(Array.from({ length: Math.min(200, facts - at) }, (_, i) => [
      { op: "entity" as const, id: `p${at + i}`, type: "product" }, { op: "assert" as const, subject: `p${at + i}`, predicate: "says", value: text(15) },
    ]).flat());
  }
  for (let i = 0; i < skills; i++) await common.proposeSkill({ actor: "ci", name: `skill-${i}`, when: text(12), how: text(80), for: ["*"] });
  for (const f of await common.recall({ predicate: "says", limit: 1000 })) ids.push(f.factId);
  return { tenant, stub, common, ids };
}

it("what a call costs the common memory", async () => {
  const rows: string[] = [];
  for (const [facts, skills] of [[20, 5], [1000, 20], [10_000, 50]]) {
    const { tenant, stub, ids } = await platform(facts, skills);
    const s = stub as unknown as Record<string, (...a: unknown[]) => Promise<any>>;
    const goals = Array.from({ length: 200 }, () => text(10));
    const n = 600;
    const head = (await s.forSpace("user:0", 0, "")).entries.at(-1).seq;
    for (let i = 0; i < 200; i++) await s.forSpace(`user:${i}`, head, "");
    const ask = (i: number) => ({ actor: "bot", query: goals[i % 200], budget: 8000 });
    const offer = (query: number[] | null, more: object = {}) => async (i: number) => { const a = await s.offer({ ...ask(i), ...more }, query); if (!a.ok) throw new Error(a.error); };
    const nothing = await cost(n, () => s.skillFor("bot", "no-such"));
    const rules = await cost(n, (i) => s.forSpace(`user:${i % 200}`, head, ""));
    const words = await cost(n, offer(null));
    // As with Vectorize, which searches outside of the object: at once here, with as many hits as are asked for.
    await runInDurableObject(stub, (x) => { (x as any).vectors = { query: async (_: number[], k: number, kind: string) => (kind === "f" ? ids.slice(0, k) : []) }; });
    const meaning = await cost(n, offer([1]));
    const small = await cost(n, offer([1], { budget: 1000 }));
    const none = await cost(n, offer([1], { shares: { facts: 0 } }));
    const size = JSON.stringify((await s.offer(ask(0), [1])).value.offer).length / 1024;
    const skill = await cost(n, (i) => s.skillsAs({ like: goals[i % 200] }, "bot"));

    // Whole turns of 200 spaces, each with a little of its own.
    for (let i = 0; i < 200; i++) await spaceClient(env.SHARD, { tenant, space: `user:${i}` }).transact([{ op: "entity", id: "ana", type: "person" }, { op: "assert", subject: "ana", predicate: "likes", value: text(8) }]);
    const spaces = Array.from({ length: 200 }, (_, i) => spaceClient(env.SHARD, { tenant, space: `user:${i}` }));
    const turn = await cost(n, (i) => spaces[i % 200].context({ actor: "bot", query: goals[i % 200] }));
    const f = (x: number) => x.toFixed(2);
    rows.push(`| ${facts} facts, ${skills} skills | ${f(nothing)} | ${f(rules)} | ${f(words)} | ${f(meaning)} | ${f(small)} | ${f(none)} | ${Math.round(size)} | ${f(skill)} | ${f(turn)} | ${Math.round(1000 / (rules + meaning))} |`);
  }
  console.log(["", "| Common memory | a call that does nothing | rules | offer, by words | offer, by both | both, budget 1,000 | both, no facts | kB of one offer | skills | a whole turn, space and all | turns a second, 1000 / (rules + offer by both) |", "|---|---|---|---|---|---|---|---|---|---|---|", ...rows].join("\n"));
});
