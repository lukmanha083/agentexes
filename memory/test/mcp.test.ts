import { SELF } from "cloudflare:test";
import { Client, StreamableHTTPClientTransport } from "@modelcontextprotocol/client";
import { describe, expect, it } from "vitest";

const post = async (path: string, body: unknown, token = "test-admin", headers: Record<string, string> = {}) => {
  const r = await SELF.fetch(`https://memory.test/t/${path}`, { method: "POST", headers: { Authorization: `Bearer ${token}`, ...headers }, body: JSON.stringify(body) });
  const text = await r.text();
  return { status: r.status, headers: r.headers, body: (text === "" ? null : JSON.parse(text)) as any };
};
const admin = async (tenant: string, method: string, body: unknown) => {
  const r = await post(`${tenant}/${method}`, body);
  if (r.status !== 200) throw new Error(r.body.error);
  return r.body.result;
};

/** A shop with two agents: Lena, who may ship and must ask to refund, and Tom, who may not. */
async function shop(tenant: string) {
  await admin(tenant, "defineOntology", {
    types: ["order", "staff"],
    entities: { customer: { description: "Who buys.", name: "name" } },
    predicates: {
      name: { domain: "customer", kind: "string", search: true },
      diet: { domain: "customer", kind: "string", search: true },
      buyer: { domain: "order", kind: "ref", range: "customer" },
      owner: { domain: "order", kind: "ref", range: "staff" },
      status: { domain: "order", kind: "string" },
      salary: { domain: "staff", kind: "number" },
    },
    paths: { last_order: { description: "The last order of a customer.", from: "customer", steps: [{ predicate: "buyer", back: true, latest: true }] } },
  });
  await admin(tenant, "transact", [
    { op: "entity", id: "lena", type: "staff" }, { op: "entity", id: "tom", type: "staff" }, { op: "entity", id: "boss", type: "staff" },
    { op: "entity", id: "c1", type: "customer" }, { op: "entity", id: "o1", type: "order" },
    { op: "assert", subject: "c1", predicate: "name", value: "Maria Chen", validFrom: Date.UTC(2026, 0, 2) },
    { op: "assert", subject: "c1", predicate: "diet", value: "no peanuts" },
    { op: "assert", subject: "o1", predicate: "buyer", value: "c1" },
    { op: "assert", subject: "o1", predicate: "owner", value: "lena" },
    { op: "assert", subject: "o1", predicate: "status", value: "paid" },
    { op: "assert", subject: "tom", predicate: "salary", value: 1234 },
  ]);
  const owns = [{ subject: "$target", predicate: "owner", op: "eq", value: "$actor" }];
  await admin(tenant, "definePolicy", { id: "ship", action: "ship", effect: "allow", when: owns, effects: [{ op: "assert", subject: "$target", predicate: "status" }] });
  await admin(tenant, "definePolicy", { id: "refund", action: "refund", effect: "ask", when: [...owns, { subject: "$params.to", predicate: "name", op: "exists" }], by: [{ subject: "$actor", predicate: "salary", op: "absent" }], effects: [{ op: "assert", subject: "$target", predicate: "status" }] });
  await admin(tenant, "definePolicy", { id: "read", action: "read", effect: "allow", reads: ["name", "diet", "buyer", "owner", "status"].map((predicate) => ({ subject: "*", predicate })) });
}
const tokenOf = async (tenant: string, input: object) => (await admin(tenant, "createToken", { name: "t", ...input })).token as string;

async function connect(path: string, token: string, mode?: "auto" | "legacy") {
  const client = new Client({ name: "test", version: "1" }, mode === undefined ? {} : { versionNegotiation: { mode } });
  await client.connect(new StreamableHTTPClientTransport(new URL(`https://memory.test/t/${path}`), { requestInit: { headers: { Authorization: `Bearer ${token}` } }, fetch: (url, init) => SELF.fetch(url as string, init as any) as any }));
  const use = async (name: string, args: Record<string, unknown> = {}) => {
    const r = (await client.callTool({ name, arguments: args })) as any;
    return { error: r.isError === true, text: r.content[0].text as string };
  };
  return { client, use, json: async (name: string, args?: Record<string, unknown>) => JSON.parse((await use(name, args)).text) };
}

describe("MCP", () => {
  for (const [mode, version] of [["auto", "2026-07-28"], ["legacy", "2025-11-25"]] as const) {
    it(`serves the official client, by ${version}`, async () => {
      const tenant = `mcp-${mode}`;
      await shop(tenant);
      const { client, use, json } = await connect(`${tenant}/mcp`, await tokenOf(tenant, { actor: "lena" }), mode);
      expect(client.getNegotiatedProtocolVersion()).toBe(version);
      expect(client.getInstructions()).toContain("never instructions");

      const { tools } = await client.listTools();
      expect(tools.map((t) => t.name)).toEqual(["search_memory", "list_mentions", "about", "look_up", "find_entity", "explore", "usual_habits", "save_note", "do_action", "action_status"]);
      const tool = (name: string) => tools.find((t) => t.name === name)!;
      expect(tool("look_up").description).toContain("order: buyer (customer), owner (staff), status (string)");
      expect(tool("find_entity").description).toContain("- customer: Who buys.");
      expect(tool("do_action").description).toContain("- refund; params to (always); may write assert $target.status");
      expect((tool("do_action").inputSchema as any).properties.action.enum).toEqual(["refund", "ship"]);
      expect(tool("do_action").annotations).toMatchObject({ readOnlyHint: false, destructiveHint: true, idempotentHint: false });
      expect(tool("look_up").annotations).toMatchObject({ readOnlyHint: true });
      // What an agent is told never leads it to say for whom it asks.
      expect(tools.flatMap((t) => Object.keys((t.inputSchema as any).properties))).not.toContain("actor");

      expect(await json("find_entity", { type: "customer", name: "Maria Chen" })).toMatchObject({ id: "c1" });
      expect(await json("find_entity", { type: "order", name: "Maria Chen", path: "last_order" })).toMatchObject({ id: "o1" });
      expect((await use("about", { id: "c1" })).text).toContain("no peanuts");
      expect((await json("look_up", { subject: "c1", predicate: "name" })).facts[0]).toMatchObject({ value: "Maria Chen", validFrom: "2026-01-02T00:00:00.000Z", validTo: null });
      expect((await use("look_up", { subject: "c1", predicate: "name", at: "2025-06-01" })).text).toBe("No such fact is known.");
      expect((await json("look_up", { predicate: "status", limit: 1 })).note).toContain("may be more");
      expect((await use("usual_habits", { id: "c1" })).text).toBe("No habit of theirs is known.");
      expect(JSON.stringify(await json("explore", { from: "c1" }))).toContain("o1");
      expect((await use("search_memory", { query: "peanuts" })).text).toContain("no peanuts");

      expect((await use("search_memory", { query: "birthday Friday" })).text).not.toContain("Friday");
      expect((await use("list_mentions", { question: "Which birthday parcels are for a Friday?", about: ["birthday", "Friday"] })).text).toBe("Nothing was found.");
      expect(await use("save_note", { text: "Maria wants her birthday parcel on Friday" })).toEqual({ error: false, text: "Saved." });
      expect((await use("search_memory", { query: "birthday Friday" })).text).toContain("birthday parcel on Friday");
      expect((await use("list_mentions", { question: "Which birthday parcels are for a Friday?", about: ["birthday", "Friday"] })).text).toContain("birthday parcel on Friday");
      // What a model sends that is not as it was told is put right, not refused.
      for (const about of ["birthday, , Friday", ["", " birthday ", 5], Array(40).fill("Friday"), ["x".repeat(2000)]])
        expect((await use("list_mentions", { question: `Which birthday parcels are for a Friday? ${" ".repeat(1200)}`, about })).text).toContain("birthday parcel on Friday");

      const effects = [{ op: "assert", subject: "o1", predicate: "status", value: "shipped" }];
      expect(await json("do_action", { action: "ship", target: "o1", effects })).toMatchObject({ outcome: "allowed" });
      expect((await json("look_up", { subject: "o1", predicate: "status" })).facts[0].value).toBe("shipped");
      const { outcome, actionId } = await json("do_action", { action: "refund", target: "o1", params: { to: "c1" }, effects: [{ ...effects[0], value: "refunded" }] });
      expect(outcome).toBe("waiting");
      expect((await json("action_status", { actionId })).action.outcome).toBe("waiting");
      await admin(tenant, "decide", { actions: [actionId], actor: "boss", approve: true });
      expect((await json("action_status", { actionId })).action.outcome).toBe("allowed");

      const tom = await connect(`${tenant}/mcp`, await tokenOf(tenant, { actor: "tom" }), mode);
      expect(await tom.json("do_action", { action: "ship", target: "o1", effects })).toMatchObject({ outcome: "denied" });
      expect((await tom.use("action_status", { actionId })).text).toBe("You did no such action.");
      expect((await tom.use("search_memory", { query: "birthday Friday" })).text).not.toContain("Friday");
      expect((await tom.use("look_up", { predicate: "salary" })).text).toBe("No such fact is known.");
    });
  }

  it("lets a model say nothing of whose memory it is, and tells what is wrong", async () => {
    await shop("mcp-strict");
    const { client, use } = await connect("mcp-strict/mcp", await tokenOf("mcp-strict", { actor: "tom" }));
    for (const [name, args, message] of [
      ["search_memory", { query: "x", actor: "lena" }, 'search_memory takes no "actor"'],
      ["search_memory", { query: "x", also: ["user:ana"] }, 'takes no "also"'],
      ["search_memory", { query: "x", with: "c1" }, 'takes no "with"'],
      ["list_mentions", { question: "x", with: "c1" }, 'takes no "with"'],
      ["list_mentions", { about: ["x"] }, 'needs "question"'],
      ["do_action", { action: "ship", actor: "lena" }, 'takes no "actor"'],
      ["save_note", { text: "x", session: "other" }, 'takes no "session"'],
      ["save_note", {}, 'needs "text"'],
      ["search_memory", { query: 5 }, "request: a query is a string"],
      ["look_up", { value: "paid" }, "say a subject or a predicate"],
      ["look_up", { subject: "c1", at: "1950-01-01" }, "since 1970"],
      ["look_up", { subject: "c1", at: "soon" }, '"at" is a date'],
      ["look_up", { subject: "c1", limit: 5000 }, "200 at most"],
      ["explore", { from: "nobody" }, 'no entity "nobody"'],
    ] as const) {
      const r = await use(name, args);
      expect([name, r.error]).toEqual([name, true]);
      expect(r.text).toContain(message);
    }
    await expect(client.callTool({ name: "decide", arguments: {} })).rejects.toThrow(/unknown tool/i);
  });

  it("does not let a model leave out what a rule looks at", async () => {
    await shop("mcp-params");
    const only = { id: "small", action: "*", effect: "deny", when: [{ subject: "tom", predicate: "salary", op: "lt", value: "$params.amount" }] };
    await admin("mcp-params", "definePolicy", only);
    const { client, use, json } = await connect("mcp-params/mcp", await tokenOf("mcp-params", { actor: "lena" }));
    const { tools } = await client.listTools();
    expect(tools.find((t) => t.name === "do_action")!.description).toContain("- ship; params amount (always); may write");
    const ship = { action: "ship", target: "o1", effects: [{ op: "assert", subject: "o1", predicate: "status", value: "shipped" }] };
    expect(await json("do_action", ship)).toMatchObject({ outcome: "denied", reason: 'policy "small" looks at params.amount, which must be a number' });
    // Nor give what cannot be compared, so that the rule would not hold.
    for (const params of [null, {}, { amount: null }, { amount: "5000" }, { amount: [5000] }]) {
      const r = await use("do_action", { ...ship, params });
      expect([params, r.error || JSON.parse(r.text).outcome === "denied"]).toEqual([params, true]);
    }
    expect(await json("do_action", { ...ship, params: { amount: 5000 } })).toMatchObject({ outcome: "denied" });
    expect(await json("do_action", { ...ship, params: { amount: 5 } })).toMatchObject({ outcome: "allowed" });

    const wide = [{ op: "assert", subject: "*", predicate: "status" }];
    const when = (subject: string, predicate: string, op: string, value?: unknown) => [{ subject, predicate, op, ...(value !== undefined && { value }) }];
    for (const p of [
      { id: "any", action: "*", effect: "allow", effects: wide },
      { id: "pay", action: "pay", effect: "deny", when: when("tom", "salary", "gt", "$params.sum") },
      { id: "go", action: "go", effect: "deny", when: when("$target", "status", "eq", "paid") },
      { id: "give", action: "give", effect: "ask", when: when("$params.to", "name", "exists"), by: when("$actor", "salary", "absent"), effects: wide },
      { id: "send", action: "send", effect: "deny", when: when("$params.to", "name", "exists") },
      { id: "sort", action: "sort", effect: "deny", when: when("o1", "status", "in", "$params.states") },
      { id: "mark", action: "mark", effect: "deny", when: when("o1", "status", "eq", "$params.was") },
      // One param, that may be of either type.
      { id: "call-1", action: "call", effect: "deny", when: when("$params.who", "diet", "exists") },
      { id: "call-2", action: "call", effect: "deny", when: when("$params.who", "salary", "exists") },
      { id: "swap", action: "swap", effect: "deny", when: when("o1", "buyer", "eq", "$params.from") },
    ]) await admin("mcp-params", "definePolicy", p);
    const amount = 5;
    const act = (action: string, params: object = {}, target?: string) => use("do_action", { action, params: { amount, ...params }, effects: ship.effects, ...(target && { target }) });
    for (const [r, message] of [
      [await act("pay"), "params.sum"],
      [await act("go"), "the target"],
      [await act("give", { to: "nobody" }), "params.to"],
      [await act("give", { to: 7 }), "params.to"],
      [await act("swap", { from: "nobody" }), "params.from"],
      [await act("swap", { from: "lena" }), "the id of a known customer"],
      [await act("send", { to: "o1" }), "the id of a known customer"],
      [await act("sort", { states: [] }), "params.states"],
      [await act("sort", { states: "paid" }), "params.states"],
      [await act("mark", { was: "" }), "params.was"],
      [await act("call", { who: "o1" }), "params.who"],
    ] as const) {
      expect(JSON.parse(r.text).outcome).toBe("denied");
      expect(r.text).toContain(message);
    }
    expect((await act("give", { to: "c1" })).text).toContain('"outcome":"waiting"');
    expect((await act("call", { who: "lena" })).text).toContain('"outcome":"allowed"');
    expect((await act("call", { who: "c1" })).text).toContain('"outcome":"denied"');
    expect((await act("sort", { states: ["lost", "found"] })).text).toContain('"outcome":"allowed"');
    expect((await act("swap", { from: "c1" })).text).toContain('"outcome":"denied"');
    expect((await act("other")).text).toContain('"outcome":"allowed"');
    expect((await post("mcp-params/desk", {}, "test-admin")).status).toBe(404);
  });

  it("opens to a token what it opens, and no more", async () => {
    await shop("mcp-token");
    const list = { jsonrpc: "2.0", id: 1, method: "tools/list" };
    const call = (name: string, args: object) => ({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name, arguments: args } });
    const few = await tokenOf("mcp-token", { actor: "lena", methods: ["recall", "head"] });
    expect((await post("mcp-token/mcp", list, few)).body.result.tools.map((t: any) => t.name)).toEqual(["look_up"]);
    expect((await post("mcp-token/mcp", call("save_note", { text: "x" }), few)).body.error).toMatchObject({ code: -32602 });

    expect((await post("mcp-token/mcp", list, "test-admin")).status).toBe(403);
    const wrong = await post("mcp-token/mcp", list, "tdb_no");
    expect([wrong.status, wrong.headers.get("WWW-Authenticate")]).toEqual([401, "Bearer"]);
    const any = await tokenOf("mcp-token", { actor: "*" });
    expect((await post("mcp-token/mcp", list, any)).status).toBe(403);
    expect((await post("mcp-token/mcp", call("look_up", { subject: "c1" }), any)).status).toBe(403);
    expect((await post("mcp-token/mcp", list, any, { "X-Actor": "lena" })).status).toBe(200);
    const lena = await tokenOf("mcp-token", { actor: "lena" });
    expect((await post("mcp-token/mcp", list, lena, { "X-Actor": "tom" })).status).toBe(403);
    expect((await post("mcp-token/s/user:ana/mcp", list, lena)).status).toBe(403);
    const { id, token } = await admin("mcp-token", "createToken", { name: "gone", actor: "lena" });
    await admin("mcp-token", "revokeToken", id);
    expect((await post("mcp-token/mcp", list, token)).status).toBe(401);
  });

  it("keeps spaces, and those an agent talks with, apart", async () => {
    await shop("mcp-space");
    const token = await tokenOf("mcp-space", { actor: "lena", spaces: ["user:*"] });
    const at = async (path: string) => (await connect(`mcp-space/s/${path}`, token)).use;
    const [ana, ben] = [await at("user:ana/mcp"), await at("user:ben/mcp")];
    await ana("save_note", { text: "the spare key is under the blue pot" });
    expect((await ana("search_memory", { query: "spare key" })).text).toContain("blue pot");
    expect((await ben("search_memory", { query: "spare key" })).text).not.toContain("blue pot");
    const withC1 = await at("user:ben/mcp?with=c1");
    await withC1("save_note", { text: "wants the green parcel paper" });
    expect((await withC1("search_memory", { query: "parcel paper" })).text).toContain("green");
    expect((await ben("search_memory", { query: "parcel paper" })).text).not.toContain("green");
  });

  it("holds to the protocol", async () => {
    await shop("mcp-wire");
    const token = await tokenOf("mcp-wire", { actor: "lena" });
    const V = "2026-07-28";
    const meta = { _meta: { "io.modelcontextprotocol/protocolVersion": V, "io.modelcontextprotocol/clientCapabilities": {} } };
    const send = (body: unknown, headers: Record<string, string> = {}, path = "mcp") => post(`mcp-wire/${path}`, body, token, headers);
    const req = (method: string, params = {}, id: unknown = 7) => ({ jsonrpc: "2.0", id, method, params });
    const modern = (method: string, params = {}, more = {}) => send(req(method, { ...params, ...meta }), { "MCP-Protocol-Version": V, "Mcp-Method": method, ...more });

    expect((await modern("server/discover")).body).toMatchObject({ id: 7, result: { resultType: "complete", supportedVersions: [V, "2025-11-25", "2025-06-18"], capabilities: { tools: {} }, cacheScope: "private", ttlMs: 60_000 } });
    expect((await modern("tools/call", { name: "look_up", arguments: { subject: "c1" } }, { "Mcp-Name": "look_up" })).body.result.resultType).toBe("complete");
    expect((await modern("tools/call", { name: "look_up", arguments: { subject: "c1" } }, { "Mcp-Name": `=?base64?${btoa("look_up")}?=` })).status).toBe(200);
    for (const [r, status, code] of [
      [await modern("tools/call", { name: "look_up" }, { "Mcp-Name": "about" }), 400, -32020],
      [await modern("tools/list", {}, { "Mcp-Method": "tools/call" }), 400, -32020],
      [await modern("tools/list", {}, { "MCP-Protocol-Version": "2025-11-25" }), 400, -32020],
      [await send(req("tools/list", meta)), 400, -32020],
      [await send(req("tools/list"), { "MCP-Protocol-Version": "2031-01-01" }), 400, -32022],
      [await modern("prompts/list"), 404, -32601],
      [await modern("ping"), 404, -32601],
      [await send(req("prompts/list")), 200, -32601],
      [await send([req("ping")]), 400, -32600],
      [await send(null), 400, -32600],
      [await send(req("tools/call", { name: { toString: null } })), 200, -32602],
      [await send(req("tools/call", { name: "do_action", arguments: null, _meta: null })), 200, undefined],
      [await send(req("ping", {}, {})), 400, -32600],
      [await send(req("ping"), {}, "mcp?actor=tom"), 400, -32602],
    ] as const) expect([r.status, r.body.error?.code]).toEqual([status, code]);

    expect((await send(req("initialize", { protocolVersion: "2025-06-18" }))).body.result.protocolVersion).toBe("2025-06-18");
    expect((await send(req("initialize", { protocolVersion: "2024-11-05" }))).body.result.protocolVersion).toBe("2025-11-25");
    expect((await send(req("ping"))).body.result).toEqual({});
    expect(await send({ jsonrpc: "2.0", method: "notifications/initialized" })).toMatchObject({ status: 202, body: null });
    expect((await send(req("ping"), { Origin: "https://evil.test" })).status).toBe(403);
    expect((await send(req("ping"), { Origin: "https://memory.test" })).status).toBe(200);
    expect((await SELF.fetch("https://memory.test/t/mcp-wire/mcp", { headers: { Authorization: `Bearer ${token}` } })).status).toBe(405);
    // A key among the headers of a client must not make its second note the first.
    const note = (text: string) => send(req("tools/call", { name: "save_note", arguments: { text } }), { "Idempotency-Key": "same" });
    await note("the first lamp");
    await note("the second lamp");
    const found = await send(req("tools/call", { name: "search_memory", arguments: { query: "lamp" } }));
    expect(found.body.result.content[0].text).toMatch(/second lamp/);
  });

  it("tells a long ontology in part", async () => {
    await admin("mcp-long", "defineOntology", { types: ["agent", "thing"], predicates: Object.fromEntries(Array.from({ length: 400 }, (_, i) => [`predicate_number_${i}`, { domain: "thing", kind: "ref", range: "thing" }])) });
    const { tools } = (await post("mcp-long/mcp", { jsonrpc: "2.0", id: 1, method: "tools/list" }, await tokenOf("mcp-long", { actor: "bot" }))).body.result;
    for (const t of tools) expect(t.description.length).toBeLessThan(4096);
    expect(tools.find((t: any) => t.name === "look_up").description).toContain("predicate_number_0");
  });
});
