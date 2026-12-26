import type { Claim } from "./claims";
import type { EventClaim, Unclear } from "./extract";
import type { Condition } from "./gate";
import type { ActInput, Operation } from "./memory";
import type { Skill } from "./skills";
import { nowRequest } from "./merge";
import { canonical, Rejected, type Sql, type Tx } from "./sql";

// What waits for a person. An action that a policy asks about is kept whole
// and runs when someone who may decide it says yes: that action, once. The yes
// may stand for others like it, up to a limit and until a time. Beside these
// waits what a model read of a thing it could not tell.

/** How long an action waits before nobody may say yes to it any more. */
export const WAITS = 7 * 24 * 60 * 60 * 1000;

export interface Waiting {
  /** The id of the action. */
  id: string;
  at: number;
  /** What was asked, whole: this is what runs. */
  request: ActInput;
  /** The policy that asks. */
  policy: string | null;
}

/** What else a yes is for: the same action by the same actor, but for what is named here. */
export interface Standing {
  /** Until when. */
  until: number;
  /** How often. Default: without end, until then. */
  uses?: number;
  /** What may be another: names of params, or "$target". */
  any?: string[];
  /** The params, numbers, that may be another from 0 up to this. */
  atMost?: Record<string, number>;
}

export interface DecideInput {
  /** Who decides. */
  actor: string;
  /** The ids of the actions, done in this order. If one cannot be done, those after it wait on. */
  actions: string[];
  approve: boolean;
  /** For the record, and for the agent that asked. */
  reason?: string;
  /** Of a yes to one action. */
  standing?: Standing;
}

export interface Approval extends Required<Omit<Standing, "uses">> {
  id: string;
  /** Whose actions it lets pass. */
  actor: string;
  action: string;
  /** What was said yes to. */
  request: ActInput;
  uses: number | null;
  used: number;
  givenBy: string;
  createdAt: number;
  revokedAt: number | null;
}

/** An event read in a message, of which it could not be told what it is about. */
export interface UnclearEvent {
  id: string;
  at: number;
  message: string;
  event: string;
  claim: EventClaim;
  fields: Record<string, Unclear>;
}

export interface SettleInput {
  actor: string;
  /** The id of what is unclear. */
  id: string;
  /** By field, the id of the entity that is meant. */
  fields?: Record<string, string>;
  /** It is not to be kept, instead. */
  dismiss?: true;
}

export interface Inbox {
  /** The actions that wait for a yes, the oldest first. */
  actions: Waiting[];
  /** The claims that wait for a person. */
  claims: Claim[];
  unclear: UnclearEvent[];
  /** The skills that were proposed and wait for a review. */
  skills: Skill[];
}

interface WaitingRow {
  action_id: string;
  at: number;
  request: string;
  deciders: string;
  plan: string | null;
  policy: string | null;
}

export function wait(sql: Sql, tx: Tx, actionId: string, request: ActInput, deciders: Condition[]): void {
  sql.run(
    "INSERT INTO waiting (action_id, at, request, deciders, plan) VALUES (?, ?, ?, ?, ?)",
    actionId,
    tx.at,
    JSON.stringify(request),
    JSON.stringify(deciders),
    request.plan ?? null,
  );
}

const toWaiting = (r: WaitingRow): Waiting & { deciders: Condition[] } => ({
  id: r.action_id,
  at: r.at,
  request: JSON.parse(r.request) as ActInput,
  policy: r.policy,
  deciders: JSON.parse(r.deciders) as Condition[],
});

const WAITING = "SELECT w.*, a.policy FROM waiting w JOIN actions a ON a.id = w.action_id WHERE w.decided_at IS NULL AND w.at > ?";

export const waiting = (sql: Sql, now: number, plan?: string) =>
  sql.all<WaitingRow>(`${WAITING}${plan === undefined ? "" : " AND w.plan = ?"} ORDER BY w.rowid`, now - WAITS, ...(plan === undefined ? [] : [plan])).map(toWaiting);

export const countWaiting = (sql: Sql, now: number): number =>
  sql.all<{ n: number }>("SELECT count(*) AS n FROM waiting WHERE decided_at IS NULL AND at > ?", now - WAITS)[0].n;

export function waitingAction(sql: Sql, id: string, now: number) {
  const row = sql.all<WaitingRow>(`${WAITING} AND w.action_id = ?`, now - WAITS, id)[0];
  if (row === undefined) throw new Rejected("request", `no action "${id}" waits to be decided`);
  return toWaiting(row);
}

export function decided(sql: Sql, tx: Tx, id: string, d: DecideInput): void {
  sql.run(
    "UPDATE waiting SET decided_at = ?, decided_by = ?, approved = ?, reason = ? WHERE action_id = ?",
    tx.at,
    d.actor,
    d.approve ? 1 : 0,
    d.reason ?? null,
    id,
  );
}

/** What was decided of an action that waited. */
export interface Decided {
  by: string;
  at: number;
  approve: boolean;
  reason: string | null;
}

export function decisionOf(sql: Sql, id: string): Decided | null {
  const row = sql.all<{ decided_by: string; decided_at: number; approved: number; reason: string | null }>(
    "SELECT decided_by, decided_at, approved, reason FROM waiting WHERE action_id = ? AND decided_at IS NOT NULL",
    id,
  )[0];
  return row === undefined ? null : { by: row.decided_by, at: row.decided_at, approve: row.approved === 1, reason: row.reason };
}

interface ApprovalRow {
  id: string;
  actor: string;
  action: string;
  request: string;
  any_of: string;
  at_most: string;
  until: number;
  uses: number | null;
  used: number;
  given_by: string;
  created_at: number;
  revoked_at: number | null;
}

const toApproval = (r: ApprovalRow): Approval => ({
  id: r.id,
  actor: r.actor,
  action: r.action,
  request: JSON.parse(r.request) as ActInput,
  any: JSON.parse(r.any_of) as string[],
  atMost: JSON.parse(r.at_most) as Record<string, number>,
  until: r.until,
  uses: r.uses,
  used: r.used,
  givenBy: r.given_by,
  createdAt: r.created_at,
  revokedAt: r.revoked_at,
});

/** What a request has for a name that may be another. */
const valueOf = (r: ActInput, name: string): unknown => (name === "$target" ? r.target : r.params?.[name]);

const within = (v: unknown, most: number) => typeof v === "number" && v >= 0 && v <= most;

/** Lets a yes stand for others like it. */
export function giveApproval(sql: Sql, tx: Tx, said: ActInput, s: Standing, givenBy: string): void {
  const request = nowRequest(sql, said, true);
  const { any = [], atMost = {} } = s;
  // The person saw two ids where there is one, so what may be another is not clear.
  if (any.length + Object.keys(atMost).length > 0 && canonical(request) !== canonical(said)) {
    throw new Rejected("request", "the action names an entity by an old id: ask for it again by the id of now, or say yes to this alone");
  }
  if (s.until <= tx.at) throw new Rejected("request", "until is a time to come");
  const values = [...any, ...Object.keys(atMost)].map((name) => {
    const v = valueOf(request, name);
    if ((typeof v !== "string" || v === "") && typeof v !== "number") throw new Rejected("request", `the action has no "${name}", a string or a number, that may be another`);
    return v;
  });
  for (const [name, most] of Object.entries(atMost)) {
    if (!within(valueOf(request, name), most)) throw new Rejected("request", `"${name}" of the action itself is not from 0 to ${most}`);
  }
  // Two that are the same could not be told apart in what the action writes.
  if (new Set(values).size < values.length) throw new Rejected("request", "two of what may be another have the same value in this action");
  sql.run(
    "INSERT INTO approvals (id, actor, action, request, any_of, at_most, until, uses, given_by, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    `s${tx.id}`,
    request.actor,
    request.action,
    JSON.stringify(request),
    JSON.stringify(any),
    JSON.stringify(atMost),
    s.until,
    s.uses ?? null,
    givenBy,
    tx.at,
  );
}

const shape = (r: ActInput) => canonical({ target: r.target ?? null, params: r.params ?? {}, effects: r.effects ?? [], job: r.job ?? null });

/** What says the kind of thing that is written stays as it was: a param may be called as a predicate is. */
const FIXED = new Set(["op", "predicate", "type"]);

/**
 * Whether a request is the one that was approved but for what may be another.
 * The approved one is written again with the new values, wherever it had the
 * old: if a refund of 20 was approved, whose fact says 20, then for one of 30
 * the fact must say 30. So what a person saw is what holds, and an action
 * cannot say 30 and write 3000.
 */
function covers(a: Approval, r: ActInput): boolean {
  const swap = new Map<unknown, unknown>();
  for (const name of [...a.any, ...Object.keys(a.atMost)]) {
    const old = valueOf(a.request, name);
    const now = valueOf(r, name);
    if (typeof now !== typeof old || now === "") return false;
    if (Object.hasOwn(a.atMost, name) && !within(now, a.atMost[name])) return false;
    swap.set(old, now);
  }
  const again = (v: unknown): unknown => {
    if (swap.has(v)) return swap.get(v);
    if (Array.isArray(v)) return v.map(again);
    if (v !== null && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, again(x)]));
    return v;
  };
  const operation = (o: Operation) => Object.fromEntries(Object.entries(o).map(([k, x]) => [k, FIXED.has(k) ? x : again(x)])) as unknown as Operation;
  const { target, params, effects, job } = a.request;
  const payload = job?.kind === "transact" ? { ...(job.payload as object), ops: (job.payload as { ops: Operation[] }).ops.map(operation) } : again(job?.payload);
  return shape(r) === shape({
    ...r,
    target: a.any.includes("$target") ? r.target : target,
    params: again(params ?? {}) as Record<string, unknown>,
    effects: effects?.map(operation),
    job: job === undefined ? undefined : { ...job, payload },
  });
}

/** An approval that lets a request pass, and is so used once more. `may` says whether who gave it could give it now. */
export function useApproval(sql: Sql, r: ActInput, now: number, may: (givenBy: string) => boolean): string | null {
  const request = nowRequest(sql, r, true);
  const found = sql
    .all<ApprovalRow>(
      "SELECT * FROM approvals WHERE actor = ? AND action = ? AND revoked_at IS NULL AND until > ? AND (uses IS NULL OR used < uses) ORDER BY rowid",
      r.actor,
      r.action,
      now,
    )
    .map(toApproval)
    .find((a) => covers(a, request) && may(a.givenBy));
  if (found === undefined) return null;
  sql.run("UPDATE approvals SET used = used + 1 WHERE id = ?", found.id);
  return found.id;
}

/** The approvals that name an entity which has just been merged stand no more: what a person saw when they gave them is no more so. */
export function revokeMerged(sql: Sql, now: number): void {
  for (const a of approvals(sql)) {
    if (a.revokedAt === null && canonical(nowRequest(sql, a.request, true)) !== canonical(a.request)) revokeApproval(sql, a.id, now);
  }
}

export const approvals = (sql: Sql): Approval[] => sql.all<ApprovalRow>("SELECT * FROM approvals ORDER BY rowid").map(toApproval);

export function revokeApproval(sql: Sql, id: string, now: number): void {
  sql.run("UPDATE approvals SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL", now, id);
}

interface UnclearRow {
  id: string;
  at: number;
  message: string;
  claim: string;
  fields: string;
}

const toUnclear = (r: UnclearRow): UnclearEvent => {
  const claim = JSON.parse(r.claim) as EventClaim;
  return { id: r.id, at: r.at, message: r.message, event: claim.predicate, claim, fields: JSON.parse(r.fields) as Record<string, Unclear> };
};

/** Keeps what is unclear. Read again in the same message, it is what it was, also if it was settled since. */
export function keepUnclear(sql: Sql, tx: Tx, actor: string, message: string, claim: EventClaim, fields: Record<string, Unclear>): string {
  const same = canonical({ message, claim, fields: Object.fromEntries(Object.entries(fields).map(([k, f]) => [k, f.words])) });
  const before = sql.all<{ id: string }>("SELECT id FROM unclear WHERE same = ?", same)[0];
  if (before !== undefined) return before.id;
  const id = `u${tx.id}.${tx.seq++}`;
  sql.run(
    "INSERT INTO unclear (id, at, actor, message, claim, fields, same) VALUES (?, ?, ?, ?, ?, ?, ?)",
    id, tx.at, actor, message, JSON.stringify(claim), JSON.stringify(fields), same,
  );
  return id;
}

export const unclear = (sql: Sql, limit: number): UnclearEvent[] =>
  sql.all<UnclearRow>("SELECT * FROM unclear WHERE settled_at IS NULL ORDER BY rowid LIMIT ?", limit).map(toUnclear);

export const countUnclear = (sql: Sql): number => sql.all<{ n: number }>("SELECT count(*) AS n FROM unclear WHERE settled_at IS NULL")[0].n;

export function unclearEvent(sql: Sql, id: string): UnclearEvent {
  const row = sql.all<UnclearRow>("SELECT * FROM unclear WHERE id = ? AND settled_at IS NULL", id)[0];
  if (row === undefined) throw new Rejected("request", `nothing unclear with the id "${id}" waits`);
  return toUnclear(row);
}

export function settled(sql: Sql, id: string, by: string, claimId: string | null, now: number): void {
  sql.run("UPDATE unclear SET settled_at = ?, settled_by = ?, claim_id = ? WHERE id = ?", now, by, claimId, id);
}
