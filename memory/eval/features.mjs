// Does every feature of docs/tesladb.md §1 work, on a TeslaDB that runs
// somewhere, asked over HTTP as other software would? No model is asked and
// nothing is paid, so `extract` and `settle`, which need one, are left to
// events.mjs and entities.mjs. The tools of MCP are in mcp-smoke.mjs.
// At the end it says which methods were not called.
//   CLOUD_ADMIN_TOKEN=... node eval/features.mjs --url http://127.0.0.1:8787
// Start `npx wrangler dev` as longmemeval.mjs says, with TOKEN_SECRET too.
// It makes a tenant of its own, with made-up data, and leaves it there.

import { readFileSync } from "node:fs";
import { args } from "./lme.mjs";

const ADMIN = process.env.CLOUD_ADMIN_TOKEN ?? "eval";
const tenant = `features-${Date.now()}`;
const DAY = 86_400_000;
const now = Date.now();
const called = new Set();
let bad = 0, good = 0;

async function send(method, body, { token = ADMIN, space, actor, key } = {}) {
  called.add(method);
  const r = await fetch(`${args.url}/t/${tenant}/${space ? `s/${space}/` : ""}${method}`, {
    method: "POST", body: JSON.stringify(body),
    headers: { Authorization: `Bearer ${token}`, ...(actor && { "X-Actor": actor }), ...(key && { "Idempotency-Key": key }) },
  });
  return { status: r.status, ...(await r.json()) };
}
async function call(method, body, how) {
  const r = await send(method, body, how);
  if (r.status !== 200) throw new Error(`${method}: ${r.status} ${r.error}`);
  return r.result;
}
const check = (what, ok, got) => {
  ok ? good++ : bad++;
  console.log(`${ok ? "ok  " : "FAIL"} ${what}${ok ? "" : `: ${JSON.stringify(got)?.slice(0, 500)}`}`);
};
async function feature(name, run) {
  console.log(`\n# ${name}`);
  try {
    await run();
  } catch (e) {
    check(`${name} runs`, false, e.message);
  }
}
const until = async (ask, ok, most = 40) => {
  let got;
  for (let i = 0; i < most && !ok((got = await ask())); i++) await new Promise((go) => setTimeout(go, 500));
  return got;
};
const fact = (subject, predicate, value, validFrom) => ({ op: "assert", subject, predicate, value, ...(validFrom && { validFrom }) });
const entity = (id, type) => ({ op: "entity", id, type });
const values = (facts) => facts.map((f) => f.value);

await feature("Ontology, with changes of state, paths and events", async () => {
  await call("defineOntology", {
    types: ["agent", "staff", "order"],
    entities: { customer: { description: "Who buys.", name: "name", refuses: "no_habit" } },
    predicates: {
      name: { domain: "customer", kind: "string", search: true }, email: { domain: "customer", kind: "string" }, diet: { domain: "customer", kind: "string", search: true },
      tier: { domain: "customer", kind: "string" }, no_habit: { domain: "customer", kind: "string", cardinality: "many" },
      role: { domain: "staff", kind: "string" }, status: { domain: "order", kind: "string" }, item: { domain: "order", kind: "string" }, amount: { domain: "order", kind: "number" },
      refunded: { domain: "order", kind: "boolean" }, buyer: { domain: "order", kind: "ref", range: "customer" }, owner: { domain: "order", kind: "ref", range: "agent" },
    },
    lifecycles: { status: [[null, "open"], ["open", "shipped"], ["shipped", "delivered"]] },
    paths: { last_order: { description: "The last order of a customer.", from: "customer", steps: [{ predicate: "buyer", back: true, latest: true }] } },
    events: {
      order_delivered: {
        description: "An order arrived.", fields: { order: { kind: "ref", type: "order" } }, about: "order",
        facts: [{ subject: "$order", predicate: "status", value: "delivered" }], when: [{ subject: "$order", predicate: "status", op: "eq", value: "shipped" }], confirm: "review",
      },
    },
  });
  await call("transact", [
    entity("bot", "agent"), entity("rob", "agent"), entity("mia", "staff"), entity("eve", "staff"), fact("mia", "role", "manager"), fact("eve", "role", "clerk"),
    entity("c1", "customer"), fact("c1", "name", "Maria Chen"), fact("c1", "diet", "allergic to peanuts"), entity("c2", "customer"), fact("c2", "name", "Tom Hardy"),
    ...[1, 2, 3, 4, 5, 6, 7, 8].flatMap((i) => {
      const at = now - (9 - i) * 30 * DAY + 5 * DAY;
      return [entity(`o${i}`, "order"), fact(`o${i}`, "buyer", "c1", at), fact(`o${i}`, "item", "coffee", at), fact(`o${i}`, "status", "open", at), fact(`o${i}`, "amount", i * 20, at), fact(`o${i}`, "owner", i === 7 ? "rob" : "bot", at)];
    }),
  ]);
  let r = await send("transact", [fact("c1", "amount", 5)]);
  check("a predicate of another type is refused", r.status === 422 && r.code === "ontology", r);
  r = await send("transact", [fact("c2", "tier", "gold"), fact("o1", "status", "delivered")]);
  check("a change of state that is not allowed is refused", r.status === 422, r);
  check("and nothing of that transaction is written", (await call("recall", { subject: "c2", predicate: "tier" })).length === 0);
  await call("transact", [fact("o1", "status", "shipped")]);
  await call("transact", [fact("o1", "order_delivered", { order: "o1" })]);
  check("an event writes its facts", values(await call("recall", { subject: "o1", predicate: "status" }))[0] === "delivered");
  r = await send("transact", [fact("o2", "order_delivered", { order: "o2" })]);
  check("an event out of its turn is refused", r.status === 422, r);
  r = await call("resolve", { type: "order", name: "Maria Chen", path: "last_order" });
  check("a path leads to the last order", r.id === "o8", r);
});

await feature("Facts with two times", async () => {
  await call("remember", [{ subject: "c1", predicate: "tier", value: "silver", validFrom: now - 100 * DAY }]);
  const before = await call("head");
  await call("remember", [{ subject: "c1", predicate: "tier", value: "gold", validFrom: now - 10 * DAY }]);
  const tier = async (more) => values(await call("recall", { subject: "c1", predicate: "tier", ...more }))[0];
  check("now", (await tier()) === "gold");
  check("what was so then", (await tier({ validAt: now - 50 * DAY })) === "silver");
  check("what was believed then", (await tier({ asOfTx: before })) === "silver");
  const all = values(await call("history", { subject: "c1", predicate: "tier" }));
  check("the history keeps both", all.includes("silver") && all.includes("gold"), all);
  check("entity", (await call("entity", "c1"))?.type === "customer" && (await call("entity", "nobody")) === null);
});

await feature("Policies, asking a person, approvals that stand, audit", async () => {
  const mine = [{ subject: "$target", predicate: "owner", op: "eq", value: "$actor" }];
  const manager = [{ subject: "$actor", predicate: "role", op: "eq", value: "manager" }];
  const refunded = [{ op: "assert", subject: "$target", predicate: "refunded" }];
  for (const p of [
    { id: "ship", action: "ship", effect: "allow", when: mine, effects: [{ op: "assert", subject: "$target", predicate: "status" }], jobs: ["transact"] },
    { id: "refund", action: "refund", effect: "ask", when: mine, by: manager, effects: refunded },
    { id: "claim", action: "note", effect: "allow", effects: [{ op: "claim", subject: "$target", predicate: "diet" }] },
    ...["judgeRun", "reviewSkill", "merge", "erase"].map((action) => ({ id: action, action, effect: "allow", when: manager })),
    { id: "read-orders", action: "read", effect: "allow", when: mine, reads: ["status", "item", "owner"].map((predicate) => ({ subject: "$target", predicate })) },
    { id: "read-manager", action: "read", effect: "allow", when: manager, reads: [{ subject: "*", predicate: "*" }] },
  ]) await call("definePolicy", p);
  const ship = (actor, target, more) => call("act", { actor, action: "ship", target, effects: [fact(target, "status", "shipped")], ...more });
  let r = await call("checkAction", { actor: "bot", action: "ship", target: "o2" });
  check("checkAction, allowed", r.decision === "allow", r);
  check("and it writes nothing", values(await call("recall", { subject: "o2", predicate: "status" }))[0] === "open");
  r = await ship("bot", "o2");
  check("act, allowed and written", r.outcome === "allowed" && values(await call("recall", { subject: "o2", predicate: "status" }))[0] === "shipped", r);
  const told = await call("explain", r.actionId);
  check("explain", told.action.outcome === "allowed" && told.facts.length === 1, told);
  r = await ship("bot", "o7");
  check("act, denied on the order of another", r.outcome === "denied", r);
  r = await call("act", { actor: "bot", action: "ship", target: "o3", effects: [fact("o3", "amount", 1)] });
  check("an effect that is not granted is denied", r.outcome === "denied", r);
  r = await call("act", { actor: "bot", action: "drop", target: "o3" });
  check("what no policy allows is denied", r.outcome === "denied", r);

  const refund = (target) => call("act", { actor: "bot", action: "refund", target, effects: [fact(target, "refunded", true)] });
  const asked = await refund("o3");
  check("a policy asks a person", asked.outcome === "waiting" && (await call("recall", { subject: "o3", predicate: "refunded" })).length === 0, asked);
  check("the inbox shows it to who may decide", JSON.stringify(await call("inbox", {}, { actor: "mia" })).includes(asked.actionId));
  const decide = (actor, more) => send("decide", { actor, actions: [asked.actionId], approve: true, ...more });
  r = await decide("eve");
  check("who may not decide does not", r.status === 422 && /"eve" may not decide/.test(r.error), r);
  r = await decide("mia", { standing: { until: now + DAY, uses: 1, any: ["$target"] } });
  check("a yes runs it", r.result?.[0].outcome === "allowed" && values(await call("recall", { subject: "o3", predicate: "refunded" }))[0] === true, r);
  check("the yes stands for one more", (await refund("o4")).outcome === "allowed");
  check("and not for a second", (await refund("o5")).outcome === "waiting");
  const [standing] = await call("approvals");
  check("approvals", standing?.used === 1, standing);
  await call("decide", { actor: "mia", actions: [(await refund("o6")).actionId], approve: true, standing: { until: now + DAY, any: ["$target"] } });
  const open = (await call("approvals")).find((a) => a.id !== standing.id);
  await call("revokeApproval", { actor: "mia", id: open.id });
  check("a revoked approval stands no more", (await refund("o8")).outcome === "waiting");

  const seen = await call("recall", { predicate: "status", limit: 50 }, { actor: "bot" });
  check("limited reading: an actor sees its own", seen.length > 0 && !seen.some((f) => f.subject === "o7"), seen);
  check("limited reading: and no customer", (await call("recall", { subject: "c1", predicate: "diet" }, { actor: "bot" })).length === 0);
  check("a manager sees all", (await call("recall", { subject: "c1", predicate: "diet" }, { actor: "mia" })).length === 1);

  r = await ship("bot", "o4", { effects: [], job: { kind: "transact", payload: { ops: [fact("o4", "status", "shipped")] } } });
  check("an action leaves a job", r.outcome === "allowed" && r.jobId != null, r);
  const status = await until(async () => values(await call("recall", { subject: "o4", predicate: "status" }))[0], (v) => v === "shipped");
  check("the job is done by itself", status === "shipped" && (await call("jobs", { state: "done" })).length === 1, await call("jobs", {}));
});

await feature("Claims", async () => {
  const said = (value) => call("transact", [{ op: "claim", subject: "c2", predicate: "diet", value, evidence: `"${value}"` }]);
  const { claimIds: [a] } = await said("vegan");
  const { claimIds: [b] } = await said("eats all");
  check("a claim is no fact", (await call("recall", { subject: "c2", predicate: "diet" })).length === 0 && (await call("claims", { subject: "c2" })).length === 2);
  await call("transact", [{ op: "confirm", claim: a }, { op: "reject", claim: b }]);
  check("confirmed it is, rejected it is not", values(await call("recall", { subject: "c2", predicate: "diet" })).join() === "vegan" && (await call("claims", { subject: "c2" })).length === 0);
});

await feature("Safe retries", async () => {
  const op = [{ op: "claim", subject: "c1", predicate: "diet", value: "no milk" }];
  const [a, b] = [await call("transact", op, { key: "k-1" }), await call("transact", op, { key: "k-1" })];
  check("the same key gives the first answer, and writes once", a.tx === b.tx && (await call("claims", { subject: "c1" })).length === 1, [a, b]);
  const r = await send("transact", [fact("c1", "tier", "x")], { key: "k-1" });
  check("the same key for something else is refused", r.status === 422, r);
});

await feature("Resolution, graph, profile, habits, patterns", async () => {
  let r = await call("resolve", { type: "customer", name: "maria chén" });
  check("a name, whatever its accents", r.id === "c1" && r.match === "exact", r);
  await call("transact", [entity("c3", "customer"), fact("c3", "name", "Mark Chen")]);
  r = await call("resolve", { type: "customer", name: "M. Chen" });
  check("of two that fit neither is chosen", r.id === null && r.candidates.length === 2, r);
  r = await call("resolve", { type: "customer", name: "M. Chen", text: "M. Chen asks about o5" });
  check("a link tells them apart", r.id === "c1" && r.match === "linked", r);
  r = await call("graph", { from: "c1", to: "rob" });
  check("graph: how two are connected", JSON.stringify(r.ways).includes("o7"), r.ways);
  r = await call("graph", { from: "c1", hops: 1 });
  check("graph: what is around one", r.entities.length === 9, r.entities.length);
  r = await call("profile", { id: "c1" });
  check("profile, with what ended", /peanuts/.test(r.text) && r.ended.some((f) => f.value === "silver"), r);
  r = await call("habits", { id: "c1" });
  check("habits, with how often", /coffee/.test(r.text) && r.habits.some((h) => h.every === 30), r);
  await call("transact", [fact("c1", "no_habit", "*")]);
  check("a refused habit is not told", (await call("habits", { id: "c1" })).habits.length === 0);

  // 100 different customers with a lamp, 100 with a vase; lamps come back.
  const many = Array.from({ length: 240 }, (_, i) => [`p${i}`, i % 2 ? "lamp" : "vase", i % 2 ? i % 10 < 7 : i % 10 === 0]);
  for (let i = 0; i < many.length; i += 60)
    await call("transact", many.slice(i, i + 60).flatMap(([id, item, back]) => [entity(`c-${id}`, "customer"), entity(id, "order"), fact(id, "buyer", `c-${id}`), fact(id, "item", item), fact(id, "refunded", back)]));
  r = await call("patterns", { type: "order", about: "item" });
  check("patterns finds the one that is there", /lamp/.test(r.text), { notes: r.notes, pairs: r.pairs, text: r.text, things: r.things });
});

await feature("Duplicates made one", async () => {
  await call("transact", [entity("d1", "customer"), fact("d1", "name", "Ines Alvarez"), fact("d1", "email", "ines@example.org"), entity("d2", "customer"), fact("d2", "name", "I. Alvarez"), fact("d2", "email", "ines@example.org"), entity("o99", "order"), fact("o99", "buyer", "d2")]);
  const pairs = await call("duplicates", { type: "customer" });
  check("found by the same email", pairs.some((p) => [p.a, p.b].sort().join() === "d1,d2"), pairs);
  check("an agent may not merge", (await call("merge", { actor: "bot", from: "d2", into: "d1" })).outcome === "denied");
  const r = await call("merge", { actor: "mia", from: "d2", into: "d1", reason: "the same person" });
  check("a person merges them", r.outcome === "allowed", r);
  check("what pointed to one points to the other", values(await call("recall", { subject: "o99", predicate: "buyer" }))[0] === "d1");
  check("the old id goes on to work", values(await call("recall", { subject: "d2", predicate: "email" }))[0] === "ines@example.org");
});

await feature("Runs, steps and skills", async () => {
  const { id: run } = await call("startRun", { actor: "bot", goal: "Fix the login of the shop" });
  const step = () => call("addStep", { actor: "bot", run, tool: "test", input: { file: "login" }, error: "timeout" });
  check("the first step was not done before", (await step()).before === null);
  const again = await step();
  check("the same step again is noticed", again.before?.times === 1);
  check("a step that fails is told that its tool failed so before", again.seen?.times === 1 && again.seen.last.n === 1, again);
  await call("addStep", { actor: "bot", run, tool: "test", input: { file: "login", wait: 60 } });
  const { troubles } = await call("troubles", { actor: "bot" });
  check("the troubles of its tools are counted, with what then worked", troubles.length === 1 && troubles[0].times === 2 && troubles[0].then?.n === 3, troubles);
  const skill = await call("proposeSkill", { actor: "bot", name: "fix-login", when: "Fix a problem with the login", how: "1. Run the login test. 2. Read the session code.", for: [{ type: "agent" }], runs: [run] });
  check("a skill begins on trial", skill.state === "trial", skill);
  check("another agent is not given it", (await call("skills", { like: "login" }, { actor: "rob" })).length === 0);
  await call("useSkill", { actor: "bot", run, id: skill.id });
  await call("endRun", { actor: "bot", run, result: "reached" });
  const own = await send("judgeRun", { actor: "bot", run, reached: true });
  check("nobody judges their own run", own.status === 422 && /nobody judges their own run/.test(own.error), own);
  check("a person judges it", (await call("judgeRun", { actor: "mia", run, reached: true })).outcome === "allowed");
  const r = await call("reviewSkill", { actor: "mia", id: skill.id, approve: true });
  check("a person approves the skill", r.outcome === "allowed", r);
  const [given] = await call("skills", { like: "login" }, { actor: "rob" });
  check("then another agent is given it, with its record", given?.state === "active" && given.record.reached === 1, given);
  const kept = await call("run", { id: run });
  check("the trace is kept", kept.trace.length === 3 && kept.skills.length === 1, kept);
  check("runs with a goal like it", (await call("runs", { like: "login broken", reached: true })).length === 1);
});

await feature("Sessions, long talks, layers, search", async () => {
  const say = (session, text, more) => call("addMessages", { actor: "bot", session, messages: [{ role: "user", text }], ...more });
  await say("s1", "The green lamp goes to Mr Okafor", { with: "c1" });
  await say("s2", "Here is a basic template for the letters", { with: "c2" });
  check("a message is kept as it was said", (await call("session", { id: "s2", actor: "bot" })).said[0].text === "Here is a basic template for the letters");
  await say("s2", "login: Authorization: Basic bWFyaWE6aHVudGVyMjI=");
  check("a login is not", !JSON.stringify(await call("session", { id: "s2", actor: "bot" })).includes("bWFyaWE6"));
  check("sessions", (await call("sessions", { with: "c1" })).length === 1);
  await call("flushIndex");
  const turn = (more) => call("context", { actor: "bot", session: "new", query: "Who gets the green lamp?", ...more });
  check("context brings up what was said with one", (await turn({ with: "c1" })).text.includes("Okafor"));
  check("and never with another", !JSON.stringify(await turn({ with: "c2" })).includes("Okafor"));
  const lamps = (who) => call("mentions", { actor: "bot", about: ["lamp", "Okafor"], with: who });
  check("mentions lists what was said with one", (await lamps("c1")).text.includes("Okafor"));
  check("and not with another", !(await lamps("c2")).text.includes("Okafor"));
  const whole = JSON.stringify(await turn({ with: "c1", query: "Fix the login" }));
  check("context has the skill", whole.includes("fix-login"), whole);
  for (let i = 0; i < 20; i++) await say("long", `Message ${i}: ${"we talk about the garden and the fence. ".repeat(20)}`);
  let c = await call("context", { actor: "bot", session: "long", query: "the fence", budget: 8000 });
  check("a long talk says when to make room", c.compact != null, c.spent);
  check("also while nobody waits", (await call("toCompact", { actor: "bot", budget: 8000, quiet: 0 })).some((s) => s.session === "long"));
  const part = await call("toSummarize", { actor: "bot", session: "long", upTo: c.compact.upTo });
  check("what a summary must stand for", part.text.includes("Message 0") && part.left === 0, part.left);
  await call("summarize", { actor: "bot", session: "long", upTo: part.upTo, text: "They planned the garden, and the fence is to be blue and two metres high." });
  c = await call("context", { actor: "bot", session: "long", query: "the fence", budget: 8000 });
  check("the summary stands for them", c.standing.includes("two metres") && c.compact == null && c.unsummarized === 0, c.compact);
  const fits = (c) => c.items.some((i) => i.value === "allergic to peanuts");
  // Vectorize takes a while until it finds what it was given.
  const found = await until(() => call("compile", { query: "what must not be in the food" }), fits, 400);
  check("compile finds a fact by meaning", fits(found), found.notes);
});

await feature("Erasing", async () => {
  await call("transact", [fact("c2", "tier", "platinum")]);
  await tell("The tier of Tom is platinum");
  const [f] = await call("recall", { subject: "c2", predicate: "tier" });
  const what = { actor: "mia", facts: [f.factId] };
  const seen = await call("erasure", what);
  check("the preview shows the fact, and where only the words stand", seen.sure.length > 0 && seen.perhaps.length === 1, seen);
  const byBot = await call("erase", { ...what, actor: "bot", plan: seen.plan, reason: "asked" });
  check("an agent may not erase", byBot.outcome === "denied", byBot);
  const r = await call("erase", { ...what, plan: seen.plan, reason: "asked by the customer", also: seen.perhaps.map((p) => p.id) });
  check("a person erases it", r.outcome === "allowed", r);
  const left = JSON.stringify([await call("history", { subject: "c2", predicate: "tier" }), await call("session", { id: "s3", actor: "bot" })]);
  check("it is gone from the history and the messages", !left.includes("platinum") && left.includes("[erased]"), left);
  check("that it was erased stays", (await call("erasures", {}))[0]?.reason === "asked by the customer");
});
async function tell(text) {
  await call("addMessages", { actor: "bot", session: "s3", messages: [{ role: "user", text }] });
}

await feature("Spaces and tokens", async () => {
  await call("share", [entity("helper", "agent")]);
  const ana = { space: "user:ana" }, ben = { space: "user:ben" };
  await call("transact", [entity("a1", "customer"), fact("a1", "diet", "no garlic")], ana);
  check("what is in one space is in no other", (await call("recall", { subject: "a1", predicate: "diet" }, ana)).length === 1 && (await call("entity", "a1", ben)) === null && (await call("entity", "a1")) === null);
  check("who is shared is in every space", (await call("entity", "helper", ben))?.type === "agent");
  check("the ontology is that of the tenant", (await send("transact", [fact("a1", "amount", 1)], ana)).status === 422);
  check("spaces", (await call("spaces", { like: "user:" })).map((s) => s.space).join() === "user:ana,user:ben");
  const { id, token } = await call("createToken", { name: "ana", actor: "helper", spaces: ["user:ana"], reads: "all" });
  check("a token opens its space", (await send("recall", { subject: "a1", predicate: "diet" }, { ...ana, token })).result?.length === 1);
  check("and no other", (await send("recall", { subject: "a1", predicate: "diet" }, { ...ben, token })).status === 403);
  check("nor a method it was not given", (await send("transact", [], { ...ana, token })).status === 403);
  check("nor another actor", (await send("act", { actor: "mia", action: "ship", target: "a1" }, { ...ana, token })).status === 403);
  check("tokens lists it, without the token", (await call("tokens")).some((t) => t.id === id) && !JSON.stringify(await call("tokens")).includes(token));
  await call("revokeToken", id);
  const ended = await until(() => send("recall", { subject: "a1", predicate: "diet" }, { ...ana, token }), (r) => r.status === 401);
  check("a revoked token opens nothing", ended.status === 401, ended);
  await call("deleteSpace", { space: "user:ana" });
  const after = await until(() => send("entity", "a1", ana), (r) => r.status === 200);
  check("a deleted space holds nothing", after.status === 200 && after.result === null, after);
  check("another tenant holds nothing of this", (await fetch(`${args.url}/t/${tenant}-b/entity`, { method: "POST", headers: { Authorization: `Bearer ${ADMIN}` }, body: '"c1"' }).then((r) => r.json())).result === null);
});

const methods = [...readFileSync(new URL("../src/client.ts", import.meta.url), "utf8").match(/METHODS = \[([^\]]*)\]/)[1].matchAll(/"(\w+)"/g)].map((m) => m[1]);
const not = methods.filter((m) => !called.has(m));
console.log(`\n${bad === 0 ? "All is well" : `${bad} FAILED`}: ${good} of ${good + bad} checks, ${methods.length - not.length} of ${methods.length} methods called; not called: ${not.join(", ")}; tenant ${tenant}`);
process.exit(bad === 0 ? 0 : 1);
