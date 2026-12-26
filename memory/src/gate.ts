import { recall } from "./facts";
import { event, lifetime, nowKnownAs, predicate, type Predicate } from "./ontology";
import { canonical, END, Rejected, type Sql, type Tx } from "./sql";

export type Op = "eq" | "ne" | "in" | "exists" | "absent" | "gt" | "gte" | "lt" | "lte";

/**
 * A condition on the facts. `subject` and `value` may be "$actor", "$target"
 * or "$params.<name>", which stand for parts of the request. If the request
 * does not give one, it cannot be told whether the condition holds: see `judge`.
 * Claims are not facts: no condition sees one, to allow or to deny.
 */
export interface Condition {
  subject: string;
  predicate: string;
  op: Op;
  value?: unknown;
}

/**
 * What an action may write. `subject` is whose facts, or which entity:
 * "$actor", "$target", "$params.<name>", an id, or "*" for any. For what is
 * said of a fact or a claim, `predicate` is the predicate, or "*". To claim,
 * to confirm and to assert are granted apart. An event writes what its
 * definition says, of other things too, so it is granted by its name only,
 * never by "*".
 */
export interface EffectRule {
  op: "assert" | "retract" | "entity" | "retire" | "claim" | "confirm" | "reject";
  subject: string;
  predicate?: string;
}

/**
 * What an actor may read, of a policy for the action "read". `subject` is
 * whose facts: "$actor", an id, or "$target", which is every entity for which
 * the conditions hold; "*" is the same. `predicate` is a predicate, or "*". The
 * claims of an event are read by its name only, never by "*".
 */
export interface ReadRule {
  subject: string;
  predicate: string;
}

export interface Policy {
  id: string;
  /** The action it is about, or "*" for every action. */
  action: string;
  /** `ask`: a person is to say yes first. It outweighs a policy that allows, and grants what the action may write as that does. */
  effect: "allow" | "deny" | "ask";
  /** All must hold for the policy to apply. None: it always applies. */
  when?: Condition[];
  /** Of a policy that allows: what the action may write. Nothing, if not given. */
  effects?: EffectRule[];
  /** Of a policy that allows: the kinds of job the action may leave. */
  jobs?: string[];
  /** Of a policy that asks: what must hold of whoever decides, who is "$actor" here. Never is it who asked. */
  by?: Condition[];
  /** Of a policy that allows "read": what may be read. In `when`, "$target" is the entity a fact is about. */
  reads?: ReadRule[];
}

export interface ActionRequest {
  actor: string;
  action: string;
  target?: string | null;
  params?: Record<string, unknown>;
}

/** What TeslaDB asks the policies about by itself, by methods of its own. */
export const OWN: ReadonlySet<string> = new Set(["read", "readRuns", "readSessions", "writeSkill", "reviewSkill", "judgeRun", "settle", "merge", "erase", "extract"]);

/** A request, with the entities it would make, if it is to do more than ask. */
type Asked = ActionRequest & { effects?: { op: string; id?: string; type?: string }[] };

export interface Decision {
  decision: "allow" | "deny" | "ask";
  /** The policy that decided, if one did. */
  policy: string | null;
  reason: string;
}

/** A decision, with what the policies that allow the action grant it. */
export interface Verdict extends Decision {
  effects: EffectRule[];
  jobs: string[];
  /** What must hold of whoever says yes, if a person is asked. */
  by: Condition[];
}

/** An operation an action wants to write, as the gate sees it. */
export interface Effect {
  op: EffectRule["op"];
  /** The subject of a fact or a claim, or the id of an entity. */
  subject: string;
  predicate?: string;
  /**
   * The predicate is the name of an event, or of nothing yet: a job is granted
   * its writes before it makes them, and an event may be defined between.
   */
  byName?: boolean;
}

export function definePolicy(sql: Sql, tx: Tx, p: Policy): void {
  const when = p.when ?? [];
  // A rule about a predicate nobody defined is a mistake.
  for (const c of [...when, ...(p.by ?? [])]) predicate(sql, c.predicate);
  for (const e of [...(p.effects ?? []), ...(p.reads ?? [])]) {
    if (e.predicate !== undefined && e.predicate !== "*" && event(sql, e.predicate) === null) predicate(sql, e.predicate);
  }

  sql.run(`UPDATE policies SET tx_to = ? WHERE id = ? AND tx_to = ${END}`, tx.id, p.id);
  sql.run(
    "INSERT INTO policies (id, action, effect, conditions, grants, tx_from, tx_to) VALUES (?, ?, ?, ?, ?, ?, ?)",
    p.id,
    p.action,
    p.effect,
    JSON.stringify(when),
    JSON.stringify({ effects: p.effects ?? [], jobs: p.jobs ?? [], reads: p.reads ?? [], by: p.by ?? [] }),
    tx.id,
    END,
  );
}

/** The policies of now. */
export const policies = (sql: Sql): Policy[] =>
  sql
    .all<Pick<Policy, "id" | "action" | "effect"> & { conditions: string; grants: string }>(`SELECT id, action, effect, conditions, grants FROM policies WHERE tx_to = ${END} ORDER BY id`)
    .map(({ conditions, grants, ...p }) => ({ ...p, when: JSON.parse(conditions) as Condition[], ...(JSON.parse(grants) as Pick<Policy, "effects" | "jobs" | "reads" | "by">) }));

function resolve(operand: unknown, req: ActionRequest): unknown {
  if (operand === "$actor") return req.actor;
  if (operand === "$target") return req.target ?? null;
  if (typeof operand === "string" && operand.startsWith("$params.")) {
    return req.params?.[operand.slice("$params.".length)] ?? null;
  }
  return operand;
}

/** The names of the params among the operands of conditions and rules. */
export const paramsOf = (operands: unknown[]): string[] => operands.flatMap((o) => (typeof o === "string" && o.startsWith("$params.") ? [o.slice("$params.".length)] : []));

/** What a condition compares with, if it compares. */
export const against = (c: Condition): unknown => (c.op === "exists" || c.op === "absent" ? undefined : c.value);

/**
 * Why it cannot be told whether a condition holds: the request does not give
 * what it looks at, or gives what cannot be that. Null if it can be told.
 * `all` are the conditions of all policies about the action: a param may be an
 * entity of any type that one of them is about. A target of another type than
 * the condition is about is told apart: nothing of the kind is known of it.
 * So is an entity that the request itself makes.
 */
function untold(sql: Sql, c: Condition, all: (Condition & { of: Predicate })[], req: Asked): string | null {
  const value = against(c);
  if ((c.subject === "$target" || value === "$target") && req.target == null) return "the target, which is not given";
  // Only numbers are more or less, also where a fact may hold anything.
  const kind = ["gt", "gte", "lt", "lte"].includes(c.op) ? "number" : predicate(sql, c.predicate).kind;
  for (const operand of [c.subject, value]) {
    const [name] = paramsOf([operand]);
    if (name === undefined) continue;
    const given = req.params !== undefined && Object.hasOwn(req.params, name) ? req.params[name] : undefined;
    const isRef = operand === c.subject || kind === "ref";
    const types = all.flatMap((x) => [...(x.subject === operand ? [x.of.domain] : []), ...(against(x) === operand && x.of.kind === "ref" ? [x.of.range] : [])]);
    const fits = (v: unknown) => {
      if (v === undefined || v === null || v === "" || Number.isNaN(v)) return false;
      if (!isRef) return kind === "json" || typeof v === kind;
      const type = typeof v === "string" ? (lifetime(sql, nowKnownAs(sql, v))?.type ?? req.effects?.find((e) => e.op === "entity" && e.id === v)?.type) : undefined;
      return type !== undefined && (types.includes(null) || types.includes(type));
    };
    const many = c.op === "in" && operand === value;
    if (many ? Array.isArray(given) && given.length > 0 && given.every(fits) : fits(given)) continue;
    const one = isRef ? `the id of a known ${types.includes(null) ? "entity" : [...new Set(types)].join(" or ")}` : `a ${kind}`;
    return `params.${name}, which must be ${many ? `a list, each ${one}` : one}`;
  }
  return null;
}

/** What a condition compares with. An entity is itself by any id it went by. */
export function wantedOf(sql: Sql, c: Pick<Condition, "predicate">, value: unknown): unknown {
  if (predicate(sql, c.predicate).kind !== "ref") return value;
  const now = (v: unknown) => (typeof v === "string" ? nowKnownAs(sql, v) : v);
  return Array.isArray(value) ? value.map(now) : now(value);
}

/** `resolve` gives what the operands of the condition stand for. */
export function holds(sql: Sql, c: Condition, resolve: (operand: unknown) => unknown, headTx: number, at: number): boolean {
  const said = resolve(c.subject);
  if (typeof said !== "string") return false;
  const subject = nowKnownAs(sql, said);
  // All of them, as the one that denies may be the last.
  const values = recall(sql, { subject, predicate: c.predicate, validAt: at, limit: -1 }, headTx, at).map((f) => f.value);
  const wanted = wantedOf(sql, c, resolve(c.value));
  const same = (a: unknown, b: unknown) => canonical(a) === canonical(b);
  const compare = (test: (a: number, b: number) => boolean) =>
    typeof wanted === "number" && values.some((v) => typeof v === "number" && test(v, wanted));

  switch (c.op) {
    case "exists":
      return values.length > 0;
    case "absent":
      return values.length === 0;
    case "eq":
      return values.some((v) => same(v, wanted));
    case "ne":
      return !values.some((v) => same(v, wanted));
    case "in":
      return Array.isArray(wanted) && values.some((v) => wanted.some((w) => same(v, w)));
    case "gt":
      return compare((a, b) => a > b);
    case "gte":
      return compare((a, b) => a >= b);
    case "lt":
      return compare((a, b) => a < b);
    case "lte":
      return compare((a, b) => a <= b);
  }
}

export function exists(sql: Sql, id: string, at: number): boolean {
  const e = lifetime(sql, id);
  return e !== null && e.valid_from <= at && at < e.valid_to;
}

/**
 * The gate, read at one time. The actor, and the target if one is named,
 * must exist then. What no policy allows is denied, a policy that denies
 * outweighs any other, and one that asks any that allows. The policies that
 * allow the action or ask about it together say what it may write.
 *
 * Where it cannot be told whether a policy applies, as the request does not
 * give what it looks at, it does not allow, and what it would deny or ask
 * about is denied. But a policy for every action does not apply where there
 * is no target, as there are actions without one. `own`: TeslaDB made the
 * request itself, so nobody left anything out.
 */
export function judge(sql: Sql, req: Asked, headTx: number, at: number, own = false): Verdict {
  const deny = (policy: string | null, reason: string): Verdict => ({ decision: "deny", policy, reason, effects: [], jobs: [], by: [] });
  if (!exists(sql, req.actor, at)) return deny(null, `the actor "${req.actor}" does not exist`);
  // Of one who is gone something may still have to be erased.
  const there = (id: string) => (req.action === "erase" ? lifetime(sql, id) !== null : exists(sql, id, at));
  if (req.target != null && !there(nowKnownAs(sql, req.target))) return deny(null, `the target "${req.target}" does not exist`);

  const about = policies(sql).filter((p) => p.action === req.action || p.action === "*");
  // Each predicate is read once here, and not again for each condition.
  const all = own ? [] : about.flatMap((p) => [...p.when!, ...(p.by ?? [])]).map((c) => ({ ...c, of: predicate(sql, c.predicate) }));
  const allowing: string[] = [];
  const effects: EffectRule[] = [];
  const jobs: string[] = [];
  const asking: string[] = [];
  const by: Condition[] = [];
  /** Of the policies that cannot be told: what the first of each kind looks at. */
  let stops: { id: string; reason: string } | null = null;
  let missed: string | null = null;
  for (const p of about.sort((a, b) => Number(b.effect === "deny") - Number(a.effect === "deny"))) {
    let open: string | null = null;
    const applies = p.when!.every((c) => {
      const why = own ? null : untold(sql, c, all, req);
      if (why === null) return holds(sql, c, (operand) => resolve(operand, req), headTx, at);
      if (p.action === "*" && req.target == null && [c.subject, against(c)].includes("$target")) return false;
      open ??= why;
      return true;
    });
    if (!applies) continue;
    // Who may say yes must be told too, or nobody could.
    if (p.effect === "ask" && !own) open ??= (p.by ?? []).map((c) => untold(sql, c, all, req)).find((why) => why !== null) ?? null;
    if (open !== null) {
      const reason = `policy "${p.id}" looks at ${open}`;
      if (p.effect === "allow") missed ??= reason;
      else stops ??= { id: p.id, reason };
      continue;
    }
    if (p.effect === "deny") return deny(p.id, `denied by policy "${p.id}"`);
    if (p.effect === "ask") {
      asking.push(p.id);
      by.push(...(p.by ?? []));
    } else allowing.push(p.id);
    effects.push(...p.effects!);
    jobs.push(...p.jobs!);
  }
  if (stops !== null) return deny(stops.id, stops.reason);
  if (asking.length > 0) return { decision: "ask", policy: asking[0], reason: `policy "${asking[0]}" asks a person`, effects, jobs, by };
  if (allowing.length === 0) return deny(null, `no policy allows it${missed === null ? "" : `: ${missed}`}`);
  return { decision: "allow", policy: allowing[0], reason: `allowed by policy "${allowing[0]}"`, effects, jobs, by };
}

/** Whether an actor may decide a request that a policy asks about. Nobody decides their own. */
export function mayDecide(sql: Sql, by: Condition[], req: ActionRequest, actor: string, headTx: number, at: number): boolean {
  return actor !== req.actor && exists(sql, actor, at) && by.every((c) => holds(sql, c, (operand) => resolve(operand, { ...req, actor }), headTx, at));
}

/** Whether the policies that allowed an action let it write this. */
export function permits(sql: Sql, verdict: Verdict, req: ActionRequest, effect: Effect): boolean {
  const now = (id: unknown) => (typeof id === "string" ? nowKnownAs(sql, id) : id);
  return verdict.effects.some((rule) => {
    if (rule.op !== effect.op) return false;
    if (rule.subject !== "*" && now(resolve(rule.subject, req)) !== now(effect.subject)) return false;
    if (effect.op === "entity" || effect.op === "retire") return true;
    return rule.predicate === effect.predicate || (rule.predicate === "*" && effect.byName !== true);
  });
}

export function describe(effect: Effect): string {
  return effect.predicate === undefined
    ? `${effect.op} "${effect.subject}"`
    : `${effect.op} "${effect.predicate}" of "${effect.subject}"`;
}

export function decision(verdict: Verdict): Decision {
  return { decision: verdict.decision, policy: verdict.policy, reason: verdict.reason };
}
