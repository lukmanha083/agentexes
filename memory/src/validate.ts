// The shape of what a caller sends, checked before anything is done with it.
// What is wrong here is the request's fault, and is rejected as such.

import { COMMON } from "./spaces";
import { isTime, Rejected } from "./sql";

/** The latest time a Date can hold, and so an alarm be set for. */
const MAX_TIME = 8_640_000_000_000_000;
const MAX_PAYLOAD = 64 * 1024;

const bad = (message: string) => new Rejected("request", message);

export function object(v: unknown, what: string): Record<string, unknown> {
  if (v === null || typeof v !== "object" || Array.isArray(v)) throw bad(`${what} is an object`);
  return v as Record<string, unknown>;
}

export function list(v: unknown, what: string): unknown[] {
  if (!Array.isArray(v)) throw bad(`${what} is a list`);
  return v;
}

export function text(v: unknown, what: string, max = 256): string {
  if (typeof v !== "string" || v === "" || v.length > max) throw bad(`${what} is a string of 1 to ${max} characters`);
  return v;
}

function optional<T>(v: unknown, check: (v: unknown) => T): T | undefined {
  return v === undefined ? undefined : check(v);
}

export function time(v: unknown, what: string): number {
  if (!isTime(v) || v > MAX_TIME) throw bad(`${what} is a time in whole milliseconds`);
  return v;
}

function oneOf<T extends string>(v: unknown, what: string, choices: readonly T[]): T {
  if (!choices.includes(v as T)) throw bad(`${what} is one of ${choices.join(", ")}`);
  return v as T;
}

export function operation(v: unknown): void {
  const o = object(v, "an operation");
  switch (o.op) {
    case "entity":
      text(o.id, "the id of an entity");
      text(o.type, "the type of an entity", 128);
      optional(o.validFrom, (t) => time(t, "validFrom"));
      break;
    case "retire":
      text(o.id, "the id of an entity");
      optional(o.at, (t) => time(t, "at"));
      break;
    case "assert":
      fact(o);
      break;
    case "retract":
      text(o.subject, "a subject");
      text(o.predicate, "a predicate", 128);
      optional(o.validFrom, (t) => time(t, "validFrom"));
      if (o.validTo !== null) optional(o.validTo, (t) => time(t, "validTo"));
      break;
    case "claim":
      fact(o);
      optional(o.evidence, (e) => text(e, "the evidence of a claim", 4000));
      if (JSON.stringify(optional(o.mentions, (m) => object(m, "mentions")) ?? {}).length > MAX_PAYLOAD) throw bad("mentions are 64 KiB at most");
      Object.values(o.mentions ?? {}).forEach((m) => object(m, "a mention"));
      break;
    case "confirm":
    case "reject":
      text(o.claim, "the id of a claim");
      break;
    default:
      throw bad(`unknown operation ${JSON.stringify(o.op) ?? "undefined"}`);
  }
}

export function fact(v: unknown): void {
  const f = object(v, "a fact");
  text(f.subject, "a subject");
  text(f.predicate, "a predicate", 128);
  if (f.value === undefined) throw bad("a fact has a value");
  optional(f.validFrom, (t) => time(t, "validFrom"));
  if (f.validTo !== null) optional(f.validTo, (t) => time(t, "validTo"));
}

export function operations(v: unknown, what = "operations"): void {
  list(v, what).forEach(operation);
}

export function query(v: unknown): void {
  const q = object(v, "a query");
  optional(q.subject, (s) => text(s, "a subject"));
  optional(q.predicate, (s) => text(s, "a predicate", 128));
  optional(q.validAt, (t) => time(t, "validAt"));
  optional(q.asOfTx, (t) => time(t, "asOfTx"));
  optional(q.limit, limit);
}

export function claimQuery(v: unknown): void {
  const q = object(v, "a query");
  optional(q.subject, (s) => text(s, "a subject"));
  optional(q.predicate, (s) => text(s, "a predicate", 128));
  optional(q.state, (s) => oneOf(s, "state", ["pending", "confirmed", "rejected"]));
  optional(q.waitsFor, (w) => oneOf(w, "waitsFor", ["check", "review", "none"]));
  optional(q.limit, limit);
}

export function limit(v: unknown): number {
  if (!Number.isSafeInteger(v) || (v as number) < 1 || (v as number) > 10_000) throw bad("limit is 1 to 10000");
  return v as number;
}

export function actionRequest(v: unknown): void {
  const r = object(v, "an action");
  text(r.actor, "an actor");
  text(r.action, "the name of an action", 128);
  if (r.target !== null) optional(r.target, (t) => text(t, "a target"));
  optional(r.params, (p) => object(p, "params"));
}

export function job(v: unknown): void {
  const j = object(v, "a job");
  text(j.kind, "the kind of a job", 128);
  if (j.kind === "check") throw bad('a job of kind "check" is left by a claim only');
  if (j.kind === "verdict") throw bad('a job of kind "verdict" is left by a run that is judged only');
  optional(j.runAt, (t) => time(t, "runAt"));
  if ((JSON.stringify(j.payload ?? null) ?? "").length > MAX_PAYLOAD) throw bad("the payload of a job is 64 KiB at most");
}

function conditions(v: unknown): void {
  for (const c of list(v, "when")) {
    const condition = object(c, "a condition");
    text(condition.subject, "the subject of a condition");
    text(condition.predicate, "the predicate of a condition", 128);
    oneOf(condition.op, "op", ["eq", "ne", "in", "exists", "absent", "gt", "gte", "lt", "lte"]);
  }
}

export function policy(v: unknown): void {
  const p = object(v, "a policy");
  text(p.id, "the id of a policy", 128);
  text(p.action, "the action of a policy", 128);
  oneOf(p.effect, "effect", ["allow", "deny", "ask"]);
  optional(p.when, conditions);
  const effects = optional(p.effects, (e) => list(e, "effects")) ?? [];
  const jobs = optional(p.jobs, (j) => list(j, "jobs")) ?? [];
  if (p.effect === "deny" && effects.length + jobs.length > 0) throw bad("a policy that denies grants nothing");
  for (const e of effects) {
    const rule = object(e, "an effect rule");
    const op = oneOf(rule.op, "the op of an effect rule", ["assert", "retract", "entity", "retire", "claim", "confirm", "reject"]);
    text(rule.subject, "the subject of an effect rule");
    if (op !== "entity" && op !== "retire") text(rule.predicate, "the predicate of an effect rule", 128);
  }
  jobs.forEach((kind) => text(kind, "the kind of a job", 128));
  const reads = optional(p.reads, (r) => list(r, "reads")) ?? [];
  if (reads.length > 0 && (p.effect !== "allow" || p.action !== "read")) throw bad('"reads" is for a policy that allows the action "read"');
  if ((p.effect === "ask") !== (p.by !== undefined)) throw bad('a policy that asks says in "by" who decides, and no other does');
  optional(p.by, (by) => {
    conditions(by);
    if (list(by, "by").length === 0) throw bad('"by" says who decides: one condition at least');
  });
  if (p.effect === "ask" && p.action === "read") throw bad("nobody can be asked about reading");
  for (const r of reads) {
    const rule = object(r, "a read rule");
    text(rule.subject, "the subject of a read rule");
    text(rule.predicate, "the predicate of a read rule", 128);
  }
}

export function ontology(v: unknown): void {
  const def = object(v, "an ontology");
  optional(def.types, (t) => list(t, "types").forEach((n) => text(n, "a type", 128)));
  for (const [name, p] of Object.entries(optional(def.predicates, (p) => object(p, "predicates")) ?? {})) {
    text(name, "a predicate", 128);
    const predicate = object(p, `predicate "${name}"`);
    text(predicate.domain, "a domain", 128);
    oneOf(predicate.kind, "kind", ["string", "number", "boolean", "ref", "json"]);
    optional(predicate.range, (r) => text(r, "a range", 128));
    optional(predicate.cardinality, (c) => oneOf(c, "cardinality", ["one", "many"]));
    if (predicate.search !== undefined && typeof predicate.search !== "boolean") throw bad("search is true or false");
  }
  for (const [name, t] of Object.entries(optional(def.entities, (e) => object(e, "entities")) ?? {})) {
    text(name, "a type", 128);
    const type = object(t, `entity "${name}"`);
    optional(type.description, (d) => text(d, "the description of a type", 1000));
    optional(type.prefix, (p) => text(p, "a prefix", 128));
    optional(type.name, (n) => text(n, "the predicate of a name", 128));
    if (type.habits !== false) optional(type.habits, (h) => list(h, "habits, if not false,").forEach((n) => text(n, "a predicate", 128)));
    optional(type.refuses, (r) => text(r, "the predicate that refuses habits", 128));
  }
  for (const [name, p] of Object.entries(optional(def.paths, (p) => object(p, "paths")) ?? {})) {
    text(name, "a path", 128);
    const path = object(p, `path "${name}"`);
    text(path.description, "the description of a path", 1000);
    text(path.from, "the type a path is from", 128);
    const steps = list(path.steps, "steps");
    if (steps.length < 1 || steps.length > 3) throw bad(`path "${name}" has 1 to 3 steps`);
    for (const s of steps) {
      const step = object(s, "a step");
      text(step.predicate, "the predicate of a step", 128);
      flag(step.back, "back");
      flag(step.latest, "latest");
      optional(step.where, (w) => conditions(list(w, "where").map((c) => ({ ...object(c, "a condition"), subject: "it" }))));
    }
  }
  for (const [name, e] of Object.entries(optional(def.events, (e) => object(e, "events")) ?? {})) event(e, name);
  for (const [name, transitions] of Object.entries(optional(def.lifecycles, (l) => object(l, "lifecycles")) ?? {})) {
    for (const t of list(transitions, `the lifecycle of "${name}"`)) {
      const pair = list(t, "a transition");
      if (pair.length !== 2 || (pair[0] !== null && typeof pair[0] !== "string") || typeof pair[1] !== "string") {
        throw bad(`"${name}": a transition is [from, to], states are strings`);
      }
    }
  }
}

function flag(v: unknown, what: string): void {
  if (v !== undefined && typeof v !== "boolean") throw bad(`${what} is true or false`);
}

function event(v: unknown, name: string): void {
  text(name, "an event", 128);
  const e = object(v, `event "${name}"`);
  text(e.description, "the description of an event", 2000);
  text(e.about, "about", 128);
  for (const [field, d] of Object.entries(object(e.fields, "fields"))) {
    if (!/^[A-Za-z]\w{0,49}$/.test(field)) throw bad(`"${field}": a field is a letter, then letters, digits and underscores, 50 at most`);
    const f = object(d, `field "${field}"`);
    const kind = oneOf(f.kind, "the kind of a field", ["string", "number", "boolean", "ref"]);
    if (kind === "ref") text(f.type, "the type of a ref", 128);
    optional(f.description, (d) => text(d, "the description of a field", 500));
    optional(f.oneOf, (o) => list(o, "oneOf").forEach((x) => text(x, "a value of oneOf")));
    flag(f.creates, "creates");
    flag(f.optional, "optional");
    for (const [what, bound] of Object.entries({ min: f.min, max: f.max })) {
      if (bound !== undefined && typeof bound !== "number") throw bad(`${what} is a number`);
    }
    if (f.prefix !== undefined) throw bad(`"${field}": a prefix is given with the type, in entities`);
    if ((f.type ?? f.creates) !== undefined && kind !== "ref") throw bad(`"${field}": only a ref has a type or creates`);
    if (f.oneOf !== undefined && kind !== "string") throw bad(`"${field}": only a string has oneOf`);
    if ((f.min ?? f.max) !== undefined && kind !== "number") throw bad(`"${field}": only a number has min and max`);
  }
  const facts = list(e.facts, "the facts of an event");
  if (facts.length === 0) throw bad(`event "${name}" makes no facts`);
  facts.forEach(fact);
  optional(e.when, conditions);
  if (e.confirm !== undefined && e.confirm !== "review" && e.confirm !== "none") {
    text(object(e.confirm, "confirm").check, "the name of a check", 128);
  }
}

export function extractInput(v: unknown): void {
  const e = object(v, "a request to extract");
  text(e.actor, "an actor");
  const messages = list(e.messages, "messages");
  if (messages.length < 1 || messages.length > 50) throw bad("messages are 1 to 50");
  for (const x of messages) {
    const m = object(x, "a message");
    text(m.text, "the text of a message", 10_000);
    time(m.at, "at");
    optional(m.id, (i) => text(i, "the id of a message"));
    optional(m.from, (f) => text(f, "from"));
    optional(m.sender, (s) => text(s, "a sender"));
  }
}

const natural = (v: unknown, what: string) => {
  if (!Number.isSafeInteger(v) || (v as number) < 0) throw bad(`${what} is a whole number, 0 at least`);
};

export function startRun(v: unknown): void {
  const r = object(v, "a run");
  text(r.actor, "an actor");
  text(r.goal, "a goal", 4000);
  optional(r.parent, (p) => text(p, "a parent"));
}

export function step(v: unknown): void {
  const s = object(v, "a step");
  text(s.actor, "an actor");
  text(s.run, "the id of a run");
  text(s.tool, "a tool");
  optional(s.error, (e) => {
    if (typeof e !== "string" || e === "") throw bad("an error is a string that is not empty");
  });
  optional(s.ms, (m) => natural(m, "ms"));
  optional(s.tokens, (t) => {
    const { input, output } = object(t, "tokens");
    natural(input, "tokens.input");
    natural(output, "tokens.output");
  });
  optional(s.cost, (c) => {
    if (typeof c !== "number" || !Number.isFinite(c) || c < 0) throw bad("cost is a number, 0 at least");
  });
  optional(s.action, (a) => text(a, "the id of an action"));
  optional(s.ref, (r) => text(r, "ref", 2000));
}

export function endRun(v: unknown, results: readonly string[]): void {
  const e = object(v, "the end of a run");
  text(e.actor, "an actor");
  text(e.run, "the id of a run");
  oneOf(e.result, "the result of a run", results);
  optional(e.reason, (r) => text(r, "a reason", 4000));
}

export function judgeRun(v: unknown): void {
  const j = object(v, "a verdict");
  text(j.actor, "who judges");
  text(j.run, "the id of a run");
  if (typeof j.reached !== "boolean") throw bad("reached is true or false");
  optional(j.reason, (r) => text(r, "a reason", 4000));
}

export function proposeSkill(v: unknown): void {
  const s = object(v, "a skill");
  text(s.actor, "an actor");
  if (!/^[a-z0-9][a-z0-9_-]*$/.test(text(s.name, "the name of a skill", 64))) throw bad("the name of a skill has small letters, digits, _ and - only");
  if (/^k\d+$/.test(s.name as string)) throw bad("the name of a skill must not look like the id of one");
  text(s.when, "when", 1000);
  text(s.how, "how", 8000);
  optional(s.avoid, (a) => text(a, "avoid", 4000));
  const whom = list(s.for, "for");
  if (whom.length === 0 || whom.length > 100) throw bad('"for" says whom a skill is for: 1 to 100');
  for (const w of whom) {
    if (typeof w === "string") text(w, 'one in "for"');
    else {
      const t = object(w, 'one in "for"');
      text(t.type, "a type", 128);
      if (Object.keys(t).length > 1) throw bad('one in "for" is an id, "*", or { type }');
    }
  }
  optional(s.runs, (r) => {
    const runs = list(r, "runs");
    if (runs.length > 100) throw bad("runs are 100 at most");
    for (const id of runs) text(id, "the id of a run");
  });
}

export function reviewSkill(v: unknown): void {
  const r = object(v, "a review");
  text(r.actor, "who reviews");
  text(r.id, "the id of a skill");
  if (typeof r.approve !== "boolean") throw bad("approve is true or false");
  optional(r.reason, (x) => text(x, "a reason", 1000));
}

export function useSkill(v: unknown): void {
  const u = object(v, "the use of a skill");
  text(u.actor, "an actor");
  text(u.run, "the id of a run");
  text(u.id, "the id of a skill");
}

export function skillsQuery(v: unknown, states: readonly string[]): void {
  const q = object(v, "a query");
  optional(q.like, (l) => text(l, "like", 4000));
  optional(q.name, (x) => text(x, "the name of a skill"));
  optional(q.state, (s) => oneOf(s, "the state of a skill", [...states, "failing", "any"]));
  optional(q.limit, limit);
}

export function addMessages(v: unknown): void {
  const a = object(v, "messages of a session");
  text(a.actor, "an actor");
  text(a.session, "the id of a session");
  optional(a.with, (w) => text(w, "with"));
  const messages = list(a.messages, "messages");
  if (messages.length === 0 || messages.length > 100) throw bad("messages are 1 to 100");
  for (const m of messages) {
    const { role, text: words, from, at } = object(m, "a message");
    oneOf(role, "the role of a message", ["user", "assistant"]);
    text(words, "the text of a message", 100_000);
    optional(from, (f) => text(f, "from"));
    optional(at, (t) => time(t, "at"));
  }
}

export function summarize(v: unknown): void {
  const s = object(v, "a summary");
  text(s.actor, "an actor");
  text(s.session, "the id of a session");
  if (!Number.isSafeInteger(s.upTo) || (s.upTo as number) < 1) throw bad("upTo is the number of a message");
  text(s.text, "the text of a summary", 20_000);
}

export function toSummarize(v: unknown): void {
  const s = object(v, "a request for what to summarize");
  text(s.actor, "an actor");
  text(s.session, "the id of a session");
  if (!Number.isSafeInteger(s.upTo) || (s.upTo as number) < 1) throw bad("upTo is the number of a message");
  optional(s.budget, (b) => count(b, "budget", 1_000_000));
}

export function sessionQuery(v: unknown): void {
  const q = object(v, "a query");
  text(q.id, "the id of a session");
  optional(q.actor, (a) => text(a, "an actor"));
  optional(q.after, (a) => natural(a, "after"));
  optional(q.limit, limit);
}

export function sessionsQuery(v: unknown): void {
  const q = object(v, "a query");
  optional(q.actor, (a) => text(a, "an actor"));
  optional(q.with, (w) => text(w, "with"));
  optional(q.limit, limit);
}

export function mentionsInput(v: unknown): void {
  const q = object(v, "a request for mentions");
  text(q.actor, "an actor");
  const about = list(q.about, "about");
  if (about.length === 0 || about.length > 30) throw bad("about is 1 to 30 wordings");
  about.forEach((a) => text(a, "a wording", 1000));
  optional(q.with, (w) => text(w, "with"));
  optional(q.budget, (b) => count(b, "budget", 1_000_000));
}

export function contextInput(v: unknown, layers: readonly string[]): void {
  const c = object(v, "a request for a context");
  text(c.actor, "an actor");
  text(c.query, "a query", 10_000);
  optional(c.session, (s) => text(s, "the id of a session"));
  optional(c.with, (w) => text(w, "with"));
  optional(c.run, (r) => text(r, "the id of a run"));
  optional(c.also, (a) => {
    const names = list(a, "also");
    if (names.length > 5) throw bad("also is 5 spaces at most");
    names.forEach(space);
  });
  budgetOf(c, layers);
  flag(c.brief, "brief");
}

function budgetOf(c: Record<string, unknown>, layers: readonly string[]): void {
  optional(c.budget, (b) => count(b, "budget", 1_000_000));
  for (const [name, n] of Object.entries(optional(c.shares, (s) => object(s, "shares")) ?? {})) {
    oneOf(name, "a layer", layers);
    if (typeof n !== "number" || !(n >= 0 && n <= 1_000_000)) throw bad(`the share of "${name}" is a number from 0 to 1000000`);
  }
}

export function toCompact(v: unknown, layers: readonly string[]): void {
  const q = object(v, "a query");
  optional(q.actor, (a) => text(a, "an actor"));
  optional(q.quiet, (n) => natural(n, "quiet"));
  optional(q.since, (t) => time(t, "since"));
  optional(q.limit, limit);
  budgetOf(q, layers);
}

export function profileInput(v: unknown): void {
  const p = object(v, "a request for a profile");
  text(p.id, "the id of an entity");
  optional(p.since, (t) => time(t, "since"));
  optional(p.budget, (b) => count(b, "budget", 1_000_000));
}

export function habitsInput(v: unknown): void {
  const h = object(v, "a request for habits");
  text(h.id, "the id of an entity");
  optional(h.when, (w) => text(w, "when", 128));
  optional(h.since, (t) => time(t, "since"));
  optional(h.limit, limit);
  optional(h.zone, (z) => {
    try {
      new Intl.DateTimeFormat("en-US", { timeZone: text(z, "a zone") });
    } catch {
      throw bad('a zone is the name of a time zone, as "Europe/Paris"');
    }
  });
}

export function patternsInput(v: unknown): void {
  const p = object(v, "a request for patterns");
  text(p.type, "a type", 128);
  optional(p.about, (a) => text(a, "about", 400));
  optional(p.within, (w) => count(w, "within, in days,", 3650));
  optional(p.limit, limit);
}

export function duplicatesQuery(v: unknown): void {
  const q = object(v, "a query");
  text(q.type, "a type", 128);
  optional(q.limit, limit);
}

export function mergeInput(v: unknown): void {
  const m = object(v, "a merge");
  text(m.actor, "who says so");
  text(m.from, "the id of an entity");
  text(m.into, "the id of an entity");
  for (const names of [m.take, m.keep]) optional(names, (t) => list(t, "take and keep").forEach((p) => text(p, "a predicate", 128)));
  optional(m.same, (x) => { if (typeof x !== "boolean") throw bad("same is true or false"); });
  optional(m.reason, (r) => text(r, "a reason", 1000));
}

export function erasureInput(v: unknown): Record<string, unknown> {
  const e = object(v, "an erasure");
  text(e.actor, "who asks");
  for (const ids of [e.facts, e.claims]) {
    optional(ids, (l) => {
      if (list(l, "facts and claims").length > 100) throw bad("an erasure names 100 facts and 100 claims at most");
      (l as unknown[]).forEach((id) => text(id, "an id"));
    });
  }
  optional(e.words, (w) => { if (text(w, "words", 1000).trim().length < 3) throw bad("words are 3 characters or more"); });
  if (e.words === undefined && [e.facts, e.claims].every((l) => l === undefined || (l as unknown[]).length === 0)) throw bad("an erasure names facts, claims or words");
  return e;
}

export function eraseInput(v: unknown): void {
  const e = erasureInput(v);
  text(e.plan, "plan, as erasure gave it,");
  text(e.reason, "a reason", 1000);
  optional(e.also, (l) => list(l, "also").forEach((id) => text(id, "the id of a place")));
}

export function erasuresQuery(v: unknown): void {
  const q = object(v, "a query");
  optional(q.subject, (s) => text(s, "a subject"));
  optional(q.limit, limit);
}

export function runQuery(v: unknown): void {
  const q = object(v, "a query");
  text(q.id, "the id of a run");
  optional(q.after, (a) => natural(a, "after"));
  optional(q.limit, limit);
}

export function runsQuery(v: unknown, results: readonly string[]): void {
  const q = object(v, "a query");
  optional(q.actor, (a) => text(a, "an actor"));
  optional(q.parent, (p) => text(p, "a parent"));
  optional(q.result, (r) => oneOf(r, "the result of a run", [...results, "running"]));
  optional(q.reached, (r) => {
    if (r !== null && typeof r !== "boolean") throw bad("reached is true, false or null");
  });
  optional(q.like, (l) => text(l, "like", 4000));
  optional(q.limit, limit);
}

export function troublesQuery(v: unknown): void {
  const q = object(v, "a query");
  optional(q.actor, (a) => text(a, "an actor"));
  optional(q.tool, (t) => text(t, "a tool"));
  optional(q.limit, (l) => count(l, "limit", 100));
}

export function decideInput(v: unknown): void {
  const d = object(v, "a decision");
  text(d.actor, "who decides");
  const ids = list(d.actions, "actions");
  ids.forEach((id) => text(id, "the id of an action"));
  if (ids.length === 0 || ids.length > 100 || new Set(ids).size < ids.length) throw bad("actions are 1 to 100, each once");
  if (typeof d.approve !== "boolean") throw bad("approve is true or false");
  optional(d.reason, (r) => text(r, "the reason of a decision", 1000));
  optional(d.standing, (standing) => {
    if (d.approve !== true || ids.length > 1) throw bad("a standing approval is given with a yes to one action");
    const s = object(standing, "a standing approval");
    time(s.until, "until");
    optional(s.uses, (u) => {
      if (!Number.isSafeInteger(u) || (u as number) < 1) throw bad("uses is a whole number, 1 at least");
    });
    optional(s.any, (a) => list(a, "any").forEach((n) => text(n, 'a param in "any"')));
    for (const [name, most] of Object.entries(optional(s.atMost, (m) => object(m, "atMost")) ?? {})) {
      if (typeof most !== "number" || !Number.isFinite(most)) throw bad(`atMost "${name}" is a number`);
    }
  });
}

export function settleInput(v: unknown): void {
  const s = object(v, "what settles");
  text(s.actor, "an actor");
  text(s.id, "the id of what is unclear");
  if ((s.fields === undefined) === (s.dismiss === undefined)) throw bad("give the fields, or dismiss it");
  for (const [name, id] of Object.entries(optional(s.fields, (f) => object(f, "fields")) ?? {})) text(id, `the entity of "${name}"`);
  if (s.dismiss !== undefined && s.dismiss !== true) throw bad("dismiss is true, or not given");
}

export function inboxQuery(v: unknown): void {
  const q = object(v, "a query");
  optional(q.plan, (p) => text(p, "a plan"));
  optional(q.limit, limit);
}

export const key = (v: unknown) => text(v, "the key of a request", 255);

export function tokenInput(v: unknown, allowed: readonly string[]): void {
  const t = object(v, "a token");
  text(t.name, "the name of a token");
  text(t.actor, "the actor of a token");
  optional(t.methods, (m) => {
    const methods = list(m, "methods");
    if (methods.length === 0) throw bad("a token that opens nothing is no use");
    methods.forEach((x) => oneOf(x, "a method of a token", allowed));
  });
  optional(t.reads, (r) => oneOf(r, "reads", ["granted", "all"]));
  optional(t.expiresAt, (e) => time(e, "expiresAt"));
  optional(t.spaces, (s) => {
    const names = list(s, "spaces");
    if (names.length === 0) throw bad("a token that opens no space is no use");
    for (const n of names) if (n !== COMMON && n !== "*") space(typeof n === "string" && n.endsWith("*") ? n.slice(0, -1) : n);
  });
}

// Not "." or "..", which a URL takes for a way and not for a name.
const SPACE = /^(?!\.{1,2}$)[\w.:@~+-]{1,128}$/;

export function space(v: unknown): string {
  if (typeof v !== "string" || !SPACE.test(v) || v === COMMON) throw bad(`a space has a name of 1 to 128 letters, digits and . _ : @ ~ + -, and is not "${COMMON}"`);
  return v;
}

export function spacesQuery(v: unknown): void {
  const q = object(v, "a query");
  optional(q.like, (l) => text(l, "like"));
  optional(q.after, (a) => text(a, "after"));
  optional(q.waiting, (w) => { if (typeof w !== "boolean") throw bad("waiting is true or false"); });
  optional(q.limit, limit);
}

/** What all spaces are to know: entities and plain facts. */
export function shared(v: unknown): void {
  operations(v, "what is shared");
  for (const o of v as { op: string }[]) oneOf(o.op, "an operation to share", ["entity", "retire", "assert", "retract"]);
}

export function resolveInput(v: unknown): void {
  const r = object(v, "a request to resolve");
  text(r.type, "a type", 128);
  text(r.name, "a name");
  optional(r.path, (p) => text(p, "a path", 128));
  optional(r.text, (t) => text(t, "the text it was said in", 10_000));
  optional(r.near, (n) => {
    const ids = list(n, "near");
    if (ids.length > 20) throw bad("near is 20 ids at most");
    ids.forEach((id) => text(id, "the id of an entity"));
  });
  optional(r.validAt, (t) => time(t, "validAt"));
}

export function graphInput(v: unknown): void {
  const g = object(v, "a request for the graph");
  text(g.from, "from");
  optional(g.to, (t) => text(t, "to"));
  optional(g.hops, (h) => count(h, "hops", 6));
  optional(g.predicates, (p) => {
    const names = list(p, "predicates");
    if (names.length < 1 || names.length > 50) throw bad("predicates are 1 to 50");
    names.forEach((x) => text(x, "a predicate", 128));
  });
  optional(g.direction, (d) => oneOf(d, "direction", ["out", "back", "both"]));
  optional(g.limit, (l) => count(l, "limit", 1000));
  optional(g.validAt, (t) => time(t, "validAt"));
  optional(g.asOfTx, (t) => time(t, "asOfTx"));
}

export function compileInput(v: unknown): void {
  const c = object(v, "a request for context");
  text(c.query, "a query", 4000);
  optional(c.validAt, (t) => time(t, "validAt"));
  optional(c.asOfTx, (t) => time(t, "asOfTx"));
  optional(c.budget, (b) => count(b, "budget", 1_000_000));
  optional(c.k, (k) => count(k, "k", 1000));
  if (c.hop !== undefined && typeof c.hop !== "boolean") throw bad("hop is true or false");
  optional(c.sources, (s) => list(s, "sources").forEach((x) => oneOf(x, "a source", ["keyword", "vector"])));
}

function count(v: unknown, what: string, max: number): number {
  if (!Number.isSafeInteger(v) || (v as number) < 1 || (v as number) > max) throw bad(`${what} is 1 to ${max}`);
  return v as number;
}
