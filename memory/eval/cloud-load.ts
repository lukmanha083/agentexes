// The measurement of common-load.ts on Cloudflare: a Worker of its own that
// asks the shards from within, so that the way from home is not in it. See
// research.md §27.1 and §27.2. Of the vector index it has a stand-in that answers at once.
// It counts the rows it writes, which are what costs.
//
//   npx wrangler dev --config eval/cloud-load.jsonc --var LOAD_KEY:eval
//   LOAD_KEY=... node eval/cloud-load.mjs --url http://127.0.0.1:8787

import { Shard as Base } from "../src/index";
import { client, spaceClient } from "../src/client";
import { hashEmbedder } from "../src/vectors";

type Env = ConstructorParameters<typeof Base>[1] & { LOAD_KEY: string };

export class Shard extends Base {
  written: { rows: number };
  constructor(ctx: DurableObjectState, env: Env) {
    const written = { rows: 0 };
    const sql = ctx.storage.sql;
    const exec = sql.exec.bind(sql);
    (sql as any).exec = (query: string, ...args: any[]) => {
      const cursor = exec(query, ...args);
      return new Proxy(cursor, { get: (c, key) => {
        if (key !== "toArray") return (c as any)[key];
        return () => { const rows = c.toArray(); written.rows += c.rowsWritten; return rows; };
      } });
    };
    super(ctx, env);
    this.written = written;
    // `run` never asks for the answer of its statement, and so is counted here.
    const self = this as any;
    const run = (query: string, ...args: any[]) => { const c = exec(query, ...args); c.toArray(); written.rows += c.rowsWritten; };
    self.sql.run = run;
    // As long as those of the real model: a space goes through its own vectors.
    self.embedder = hashEmbedder(768);
    if (!ctx.id.name?.includes("/")) {
      let ids: string[] | undefined;
      // Vectorize gives 100 at most.
      self.vectors = {
        most: 100,
        upsert: async () => {}, remove: async () => {},
        query: async (_: number[], k: number, kind: string) => (kind === "f" ? (ids ??= self.sql.all("SELECT fact_id FROM facts WHERE predicate = 'says' LIMIT 100").map((r: { fact_id: string }) => r.fact_id))!.slice(0, k) : []),
      };
    }
  }
  rows() { return this.written.rows; }
}

const WORDS = Array.from({ length: 3000 }, (_, i) => `${"bdfgklmnprst"[i % 12]}${"aeiou"[i % 5]}${"bdfgklmnprst"[(i * 7 + (i / 12 | 0)) % 12]}${"aeiou"[(i / 5 | 0) % 5]}${(i / 60 | 0).toString(36)}`);
function texts(seed: number) {
  const pick = (n: number) => { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return (seed >> 8) % n; };
  return (n: number) => Array.from({ length: n }, () => WORDS[Math.floor(WORDS.length * (pick(1000) / 1000) ** 3)]).join(" ");
}

type Asked = { tenant: string; step: "open" | "facts" | "skills" | "spaces" | "cost" | "rows"; from?: number; to?: number; what?: string; calls?: number; at?: number; spaces?: number; group?: string; groups?: string[] };

async function answer(env: Env, q: Asked): Promise<unknown> {
  const stub = env.SHARD.get(env.SHARD.idFromName(q.tenant));
  const s = stub as unknown as Record<string, (...a: unknown[]) => Promise<any>>;
  const common = client(stub as never);
  const { from = 0, to = 0 } = q;
  const space = (i: number) => ({ tenant: q.tenant, space: `user:${i}` });
  if (q.step === "open") {
    await common.defineOntology({ types: ["agent", "staff", "product", "person"], predicates: {
      says: { domain: "product", kind: "string", search: true }, role: { domain: "staff", kind: "string" }, likes: { domain: "person", kind: "string", search: true },
    } } as never);
    await common.share([{ op: "entity", id: "bot", type: "agent" }, { op: "entity", id: "ci", type: "staff" }, { op: "assert", subject: "ci", predicate: "role", value: "lead" }]);
    await common.definePolicy({ id: "w", action: "writeSkill", effect: "allow", when: [{ subject: "$actor", predicate: "role", op: "eq", value: "lead" }] } as never);
  } else if (q.step === "facts") {
    // Of the common memory, or of a group: a space whose facts others name in `also`.
    const text = texts(from + 1), of = q.group === undefined ? common : spaceClient(env.SHARD as never, { tenant: q.tenant, space: q.group });
    await of.transact(Array.from({ length: to - from }, (_, i) => [
      { op: "entity" as const, id: `p${from + i}`, type: "product" }, { op: "assert" as const, subject: `p${from + i}`, predicate: "says", value: text(15) },
    ]).flat());
    // A group goes through its own vectors, so one that lacks some would look faster than it is.
    if (q.group !== undefined) {
      const { pending, leftOut, error } = await of.flushIndex();
      if (pending > 0 || leftOut > 0 || error !== null) throw new Error(`the index is not whole: ${pending} wait, ${leftOut} left out, ${error}`);
    }
  } else if (q.step === "skills") {
    const text = texts(77);
    for (let i = from; i < to; i++) await common.proposeSkill({ actor: "ci", name: `skill-${i}`, when: text(12), how: text(80), for: ["*"] });
  } else if (q.step === "spaces") {
    for (let i = from; i < to; i++) await spaceClient(env.SHARD as never, space(i)).transact([{ op: "entity", id: "ana", type: "person" }, { op: "assert", subject: "ana", predicate: "likes", value: texts(i)(8) }]);
  } else if (q.step === "rows") {
    let rows = await s.rows();
    for (let i = 0; i < (q.spaces ?? 0); i++) rows += await (env.SHARD.get(env.SHARD.idFromName(`${q.tenant}/user:${i}`)) as any).rows();
    for (const g of q.groups ?? []) rows += await (env.SHARD.get(env.SHARD.idFromName(`${q.tenant}/${g}`)) as any).rows();
    return rows;
  } else {
    const { calls = 300, at = 20, spaces = 40 } = q;
    const text = texts(4242), goals = Array.from({ length: 200 }, () => text(10));
    const head = q.what === "rules" ? (await s.forSpace("user:0", 0, "")).entries.at(-1).seq : 0;
    const clients = Array.from({ length: spaces }, (_, i) => spaceClient(env.SHARD as never, space(i)));
    const offer = (more: object) => async (i: number) => { const a = await s.offer({ actor: "bot", query: goals[i % 200], budget: 8000, ...more }, [1]); if (!a.ok) throw new Error(a.error); };
    const call = {
      nothing: () => s.skillFor("bot", "no-such"),
      rules: (i: number) => s.forSpace(`user:${i % spaces}`, head, ""),
      offer: offer({}),
      bare: offer({ shares: { facts: 0 } }),
      turn: async (i: number) => { const c = await clients[i % spaces].context({ actor: "bot", query: goals[i % 200], ...(q.groups && { also: [q.groups[i % q.groups.length]] }) }); if (c.notes.length > 0) throw new Error(c.notes.join("; ")); },
    }[q.what!] as (i: number) => Promise<unknown>;
    const took: number[] = [];
    let next = 0;
    const began = Date.now();
    await Promise.all(Array.from({ length: at }, async () => { while (next < calls) { const t = Date.now(); await call(next++); took.push(Date.now() - t); } }));
    const ms = Date.now() - began;
    took.sort((a, b) => a - b);
    return { ms, calls, each: ms / calls, median: took[took.length >> 1], p95: took[Math.floor(took.length * 0.95)] };
  }
  return null;
}

export default {
  async fetch(request, env) {
    if (!env.LOAD_KEY || request.headers.get("Authorization") !== `Bearer ${env.LOAD_KEY}`) return new Response(null, { status: 401 });
    try {
      return Response.json({ result: await answer(env, await request.json()), colo: (request as any).cf?.colo });
    } catch (e) {
      return Response.json({ error: String(e) }, { status: 500 });
    }
  },
} satisfies ExportedHandler<Env>;
