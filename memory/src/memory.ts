import { approvals, countUnclear, countWaiting, decided, decisionOf, giveApproval, keepUnclear, revokeApproval, settled, unclear, unclearEvent, useApproval, wait, waiting, waitingAction, type Approval, type Decided, type DecideInput, type Inbox, type SettleInput, type Waiting } from "./approvals";
import { addStep, endRun, getRun, judgeable, judged, listRuns, RESULTS, rowOf, startRun, stepsOf, troubles, type Added, type EndRun, type JudgeRun, type Run, type RunQuery, type RunsQuery, type StartRun, type Step, type StepInput, type Troubles, type TroublesQuery } from "./runs";
import { countProposed, getSkill, listSkills, proposeSkill, readerOf, reviewable, reviewed, SKILL_STATES, skillFor, skillsOf, usable, useSkill, type ProposeSkill, type ReviewSkill, type Skill, type SkillsQuery, type UseSkill } from "./skills";
import { LAYERS, offer, toCompact, turnContext, type Compactable, type ContextInput, type Near, type Offer, type ToCompact, type TurnContext } from "./layers";
import { addToBase, baseHead, baseSince, countUse, deletingSpace, forgetSpace, isShared, listSpaces, openSpace, placeOf, reported, setReported, setShared, settleIn, shareable, usedCommon, waitsIn, type BaseEntry, type Place, type SpaceInfo, type SpacesQuery } from "./spaces";
import { addMessages, getSession, listSessions, mentions, messagesOf, summarize, toSummarize, type AddMessages, type Mentions, type MentionsInput, type Message, type Session, type SessionQuery, type SessionsQuery, type Summarize, type SummaryPart, type ToSummarize } from "./sessions";
import { claim, claims, claimsOf, confirmClaim, countReview, makeClaim, rejectClaim, toReview, type Claim, type ClaimInput, type ClaimQuery } from "./claims";
import { wordsFor, type Words } from "./desk";
import { recordEvent } from "./events";
import { duplicates, giveUp, merge, mergeable, nowEvent, nowPath, nowPolicy, nowRequest, renamed, setApart, type Differed, type Duplicate, type MergeInput } from "./merge";
import { asAction, erasable, erase, erasedOf, erasures, fromAction, previewOf, type EraseInput, type Erasure, type ErasureInput, type Preview } from "./erase";
import type { EventClaim, Lexicon, Unclear } from "./extract";
import { assertFact, checkLifecycles, factsOf, history, recall, retireEntity, retractFact, touchAll, type Fact, type FactInput, type Query, type RetractInput } from "./facts";
import { decision, definePolicy, describe, judge, mayDecide, OWN, permits, policies, type ActionRequest, type Condition, type Decision, type Effect, type Policy, type Verdict } from "./gate";
import { graph, typeAsOf, type Graph, type GraphInput } from "./graph";
import { habits, type Habits, type HabitsInput } from "./habits";
import { createEntity, define, event, events, isPredicate, lifetime, nowKnownAs, paths, predicate, typeDefs, type EventDef, type OntologyDef } from "./ontology";
import { profile, type Profile, type ProfileInput } from "./profile";
import { resolve, type ResolveInput, type Resolved } from "./resolve";
import { compile, EMBED_TRIES, markIndexed, pendingIndex, stillWaits, toIndex, wasIndexed, type CompileInput, type Context } from "./search";
import { begin, canonical, END, head, Rejected, type Sql, type Tx } from "./sql";
import { patternsOf, type Patterns, type PatternsInput } from "./things";
import { liveToken, revokeToken, saveToken, tokens, type TokenInfo, type TokenInput } from "./tokens";
import * as valid from "./validate";
import { view } from "./view";

export type Operation =
  /** An entity that exists from `validFrom`. Default: it has always existed. */
  | { op: "entity"; id: string; type: string; validFrom?: number }
  /** The end of an entity at `at`, and of its facts with it. Default: now. */
  | { op: "retire"; id: string; at?: number }
  | ({ op: "assert" } & FactInput)
  | ({ op: "retract" } & RetractInput)
  /** What is said and not vouched for: see claims.ts. */
  | ({ op: "claim" } & ClaimInput)
  /** The claim, by its id, becomes a fact, or the facts of its event, or is set aside. */
  | { op: "confirm"; claim: string }
  | { op: "reject"; claim: string };

/** The ids of what a transaction wrote, in the order of its operations. */
export interface Written {
  factIds: string[];
  claimIds: string[];
}

export interface JobInput {
  kind: string;
  payload?: unknown;
  /** Default: at once. */
  runAt?: number;
}

export interface ActInput extends ActionRequest {
  /** What the action writes. The policies that allow the action must grant each. */
  effects?: Operation[];
  /** The work that follows it, of a kind the policies grant. */
  job?: JobInput;
  /** A name for actions that belong together, so that a person may see and decide them as one. */
  plan?: string;
}

function asEffect(sql: Sql, o: Operation): Effect {
  if (o.op === "entity" || o.op === "retire") return { op: o.op, subject: o.id };
  const { subject, predicate } = o.op === "confirm" || o.op === "reject" ? claim(sql, o.claim) : o;
  return { op: o.op, subject, predicate, byName: !isPredicate(sql, predicate) };
}

/**
 * How an action ended. `failed`: the gate allowed it, and an effect broke
 * the ontology, so nothing of it was written but the record of the attempt.
 * `waiting`: a policy asks a person, and nothing is written until one says
 * yes; `refused`: the person said no.
 */
export type Outcome = "allowed" | "denied" | "failed" | "waiting" | "refused";

export interface ActResult extends Decision, Written {
  outcome: Outcome;
  /** Of a failed action: the rule it broke. */
  error: string | null;
  tx: number;
  actionId: string;
  jobId: string | null;
}

export interface ActionRecord extends Decision {
  id: string;
  tx: number;
  at: number;
  actor: string;
  action: string;
  target: string | null;
  params: unknown;
  outcome: Outcome;
  error: string | null;
}

export interface Entity {
  id: string;
  type: string;
  validFrom: number;
  validTo: number | null;
}

export interface InboxQuery {
  /** The actions of one plan only. */
  plan?: string;
  /** The most of each. Default: 1000. */
  limit?: number;
}

export type JobState = "pending" | "done" | "failed";

export interface Job {
  id: string;
  tx: number;
  /** The action it follows. Empty for the check of a claim that no action made. */
  actionId: string;
  kind: string;
  payload: unknown;
  runAt: number;
  state: JobState;
  /** How often it was tried and failed for a reason that may pass. */
  attempts: number;
  error: string | null;
}

interface JobRow {
  id: string;
  tx: number;
  action_id: string;
  kind: string;
  payload: string;
  run_at: number;
  state: JobState;
  attempts: number;
  error: string | null;
}

function toJob(r: JobRow): Job {
  return {
    id: r.id,
    tx: r.tx,
    actionId: r.action_id,
    kind: r.kind,
    payload: JSON.parse(r.payload),
    runAt: r.run_at,
    state: r.state,
    attempts: r.attempts,
    error: r.error,
  };
}

/** A job that fails for a reason that may pass is tried this often. */
export const MAX_ATTEMPTS = 5;

/** How long the answer to a request with a key is kept. */
export const KEPT = 24 * 60 * 60 * 1000;

/** How long Cloudflare can bring a store back to what it was. */
const BACKUP = 30 * 24 * 60 * 60 * 1000;

/** The wait before the next try: 1 s, 2 s, 4 s, 8 s. */
function backoff(attempts: number): number {
  return 1000 * 2 ** (attempts - 1);
}

export const otherRequest = () => new Rejected("request", "this key came with another request before");

/**
 * The memory of one tenant or agent. Every method that writes is one
 * transaction: all of it is written, or none.
 */
export class Memory {
  constructor(
    private sql: Sql,
    private transaction: <T>(body: () => T) => T,
    private clock: () => number,
  ) {}

  private write<T>(kind: string, body: (tx: Tx) => T): T {
    return this.transaction(() => {
      const tx = begin(this.sql, kind, this.clock());
      const result = body(tx);
      checkLifecycles(this.sql, tx);
      return result;
    });
  }

  /** `by` is what decides the claims: the action, unless a job does. `shared`: it is for all spaces, and said in the common memory or done in a space. */
  private apply(tx: Tx, ops: Operation[], source: string | null, by = source, shared?: "said" | "done"): Written {
    const factIds: string[] = [];
    const claimIds: string[] = [];
    // What is shared goes by the ids of the common memory: an old id of this space is given up for it.
    for (const o of shared === "done" ? ops : ops.map((said) => renamed(this.sql, said))) {
      if (o.op === "entity") {
        if (shared === "done") giveUp(this.sql, tx, o.id);
        createEntity(this.sql, tx, o.id, o.type, o.validFrom);
        if (shared !== undefined) setShared(this.sql, o.id);
      } else if (o.op === "retire") {
        // Gone in one place only, what is shared of it later could not be written there.
        if (shared === undefined && isShared(this.sql, o.id)) throw new Rejected("ontology", `entity "${o.id}" is shared with all spaces, and retired by "share" only`);
        retireEntity(this.sql, tx, o.id, o.at, shared === "done");
      }
      else if (o.op === "assert") {
        if (event(this.sql, o.predicate) === null) factIds.push(assertFact(this.sql, tx, o, source));
        else factIds.push(...recordEvent(this.sql, tx, o, source));
      }
      else if (o.op === "retract") retractFact(this.sql, tx, o);
      else if (o.op === "claim") {
        const { id, check } = makeClaim(this.sql, tx, o, source);
        claimIds.push(id);
        if (check) this.leave(tx, `j${tx.id}.${tx.seq++}`, source, { kind: "check", payload: { claim: id } });
      } else if (o.op === "confirm") factIds.push(...confirmClaim(this.sql, tx, o.claim, source, by));
      else rejectClaim(this.sql, tx, o.claim, by);
    }
    return { factIds, claimIds };
  }

  private leave(tx: Tx, id: string, actionId: string | null, job: JobInput): void {
    this.sql.run(
      "INSERT INTO jobs (id, tx, action_id, kind, payload, run_at, state) VALUES (?, ?, ?, ?, ?, ?, 'pending')",
      id,
      tx.id,
      actionId ?? "",
      job.kind,
      JSON.stringify(job.payload ?? null),
      job.runAt ?? tx.at,
    );
  }

  /** The memory as an actor may read it, by the policies of now: see view.ts. It writes nothing. */
  seenBy(actor: string): Memory {
    return new Memory(view(this.sql, actor, this.head(), this.clock()), this.transaction, this.clock);
  }

  /** The count of transactions so far. */
  head(): number {
    return head(this.sql);
  }

  /** What things are called here, and which actions there are: see desk.ts. */
  words(): Words {
    return wordsFor(this.sql);
  }

  defineOntology(def: OntologyDef): { tx: number } {
    valid.ontology(def);
    return this.forAll("ontology", def, () => {
      const defined = this.ontology(def);
      this.sayWhichOf(def);
      return defined;
    });
  }

  private ontology(def: OntologyDef): { tx: number } {
    return this.write("ontology", (tx) => {
      define(this.sql, tx, def);
      // A lifecycle given to a predicate that has facts must hold of them.
      for (const predicateName of Object.keys(def.lifecycles ?? {})) touchAll(this.sql, tx, predicateName);
      return { tx: tx.id };
    });
  }

  definePolicy(policy: Policy): { tx: number } {
    valid.policy(policy);
    return this.forAll("policy", policy, () => {
      const defined = this.policy(policy);
      this.sayWhich("policy", policy.id, policy, nowPolicy(this.sql, policy));
      return defined;
    });
  }

  private policy(policy: Policy): { tx: number } {
    return this.write("policy", (tx) => {
      definePolicy(this.sql, tx, policy);
      return { tx: tx.id };
    });
  }

  /** Writes what all spaces are to know, here and in each of them: who the agents and the staff are, and what the policies ask of them. */
  share(ops: Operation[]): { tx: number } & Written {
    valid.shared(ops);
    // A space hears of it later, and it is to hold there from the same time.
    const now = this.clock();
    const timed = ops.map((said) => {
      const o = renamed(this.sql, said);
      if (o.op === "assert" || o.op === "retract") return { ...o, validFrom: o.validFrom ?? now };
      return o.op === "retire" ? { ...o, at: o.at ?? now } : o;
    });
    return this.forAll("share", timed, () => this.write("share", (tx) => {
      shareable(this.sql, timed);
      return { tx: tx.id, ...this.apply(tx, timed, null, null, "said") };
    }));
  }

  /** Writes a thing and leaves it for the spaces, in one transaction. */
  private forAll<T>(kind: BaseEntry["kind"], body: unknown, write: () => T): T {
    return this.transaction(() => {
      const written = write();
      addToBase(this.sql, kind, body);
      return written;
    });
  }

  /** In a space: the last of what all spaces must know that it has. */
  baseHead(): number {
    return baseHead(this.sql);
  }

  baseSince(after: number): BaseEntry[] {
    return baseSince(this.sql, after);
  }

  /**
   * In a space: does what was said for all. A lifecycle that the facts of the
   * space do not keep to is left out, and why is kept. Nothing else is ever
   * left out, as rights may rest on it: it throws, and the space does not work.
   */
  applyBase(entries: BaseEntry[]): void {
    for (const e of entries) {
      if (e.n <= this.baseHead()) continue;
      this.transaction(() => {
        const body: unknown = JSON.parse(e.body);
        const leftOut: string[] = [];
        if (e.kind === "ontology") {
          const { lifecycles = {}, ...def } = body as OntologyDef;
          this.ontology(def);
          for (const [name, steps] of Object.entries(lifecycles)) {
            try {
              this.ontology({ lifecycles: { [name]: steps } });
            } catch (x) {
              if (!(x instanceof Rejected)) throw x;
              leftOut.push(`${name}: ${x.message}`);
              console.error(`a lifecycle of the common memory does not fit this space: ${x.message}`);
            }
          }
        } else if (e.kind === "policy") this.policy(body as Policy);
        else {
          const { factIds } = this.write("share", (tx) => this.apply(tx, body as Operation[], null, null, "done"));
          // The common memory offers them by their meaning.
          markIndexed(this.sql, factIds);
        }
        this.sql.run("INSERT INTO base (n, kind, body, error) VALUES (?, ?, '', ?)", e.n, e.kind, leftOut.length === 0 ? null : leftOut.join("\n"));
      });
    }
  }

  place(): Place | null {
    return placeOf(this.sql);
  }

  settleIn(place: Place): void {
    settleIn(this.sql, place);
  }

  /** The spaces there are, for the common memory. */
  spaces(q: SpacesQuery = {}): SpaceInfo[] {
    valid.spacesQuery(q);
    return listSpaces(this.sql, q);
  }

  openSpace(space: string): void {
    openSpace(this.sql, space, this.clock());
  }

  deletingSpace(space: string): void {
    deletingSpace(this.sql, space);
  }

  forgetSpace(space: string): void {
    this.transaction(() => forgetSpace(this.sql, space));
  }

  waitsIn(space: string, waiting: number): void {
    waitsIn(this.sql, space, waiting);
  }

  countUse(space: string, run: string, reached: boolean, skills: string[]): void {
    this.transaction(() => countUse(this.sql, space, run, reached, skills, this.clock()));
  }

  /** How much waits for a person, if that is not what was last reported. */
  toReport(): number | null {
    const waiting = countWaiting(this.sql, this.clock()) + countReview(this.sql) + countUnclear(this.sql) + countProposed(this.sql);
    return waiting === reported(this.sql) ? null : waiting;
  }

  setReported(waiting: number): void {
    setReported(this.sql, waiting);
  }

  /** What a run is found to be, and the common skills it used, for the common memory to count. */
  verdictOf(run: string): { reached: boolean; skills: string[] } | null {
    const verdict = getRun(this.sql, run)?.verdict;
    return verdict ? { reached: verdict.reached, skills: usedCommon(this.sql, rowOf(run)) } : null;
  }

  transact(ops: Operation[]): { tx: number } & Written {
    valid.operations(ops);
    return this.write("transact", (tx) => ({ tx: tx.id, ...this.apply(tx, ops, null) }));
  }

  remember(facts: FactInput[]): { tx: number; factIds: string[] } {
    valid.list(facts, "facts").forEach(valid.fact);
    return this.write("remember", (tx) => ({
      tx: tx.id,
      factIds: this.apply(tx, facts.map((f) => ({ ...f, op: "assert" })), null).factIds,
    }));
  }

  recall(query: Query): Fact[] {
    valid.query(query);
    // As of a time before it was merged, an old id is what it was.
    const q = { ...query };
    if (q.subject !== undefined) q.subject = nowKnownAs(this.sql, q.subject, q.asOfTx);
    const isRef = q.predicate !== undefined && isPredicate(this.sql, q.predicate) && predicate(this.sql, q.predicate).kind === "ref";
    if (isRef && typeof q.value === "string") q.value = nowKnownAs(this.sql, q.value, q.asOfTx);
    return recall(this.sql, q, this.head(), this.clock());
  }

  /** What is around an entity, or how two are connected: see graph.ts. */
  graph(input: GraphInput): Graph {
    valid.graphInput(input);
    const now = (id: string) => {
      const known = nowKnownAs(this.sql, id, input.asOfTx);
      if (typeAsOf(this.sql, known, input.asOfTx ?? this.head()) === null) throw new Rejected("request", `no entity "${id}"`);
      return known;
    };
    return graph(this.sql, { ...input, from: now(input.from), ...(input.to !== undefined && { to: now(input.to) }) }, this.head(), this.clock());
  }

  /** Which entity a name means, or the end of a path from it: see resolve.ts. */
  resolve(input: ResolveInput, byId = false): Resolved {
    valid.resolveInput(input);
    return resolve(this.sql, { ...input, ...(input.near !== undefined && { near: input.near.map((id) => nowKnownAs(this.sql, id)) }) }, this.head(), this.clock(), byId);
  }

  /** The claims that wait to be decided, or those decided. */
  claims(q: ClaimQuery = {}): Claim[] {
    valid.claimQuery(q);
    return claims(this.sql, q);
  }

  history(q: { subject: string; predicate: string; limit?: number }): Fact[] {
    const { subject, predicate, limit } = valid.object(q, "a query");
    return history(
      this.sql,
      valid.text(subject, "a subject"),
      valid.text(predicate, "a predicate", 128),
      limit === undefined ? undefined : valid.limit(limit),
    );
  }

  /** What is known of an entity, and what was so until lately: see profile.ts. */
  profile(input: ProfileInput): Profile | null {
    valid.profileInput(input);
    return profile(this.sql, { ...input, id: nowKnownAs(this.sql, input.id) }, this.clock());
  }

  /** What someone usually does, and how often: see habits.ts. */
  habits(input: HabitsInput): Habits | null {
    valid.habitsInput(input);
    return habits(this.sql, { ...input, id: nowKnownAs(this.sql, input.id) }, this.clock());
  }

  /** An entity and when it exists, as believed now. */
  entity(id: string): Entity | null {
    valid.text(id, "the id of an entity");
    const e = lifetime(this.sql, nowKnownAs(this.sql, id));
    if (e === null) return null;
    return { id: e.id, type: e.type, validFrom: e.valid_from, validTo: e.valid_to === END ? null : e.valid_to };
  }

  /**
   * What the gate would say of the action alone, now or at another time.
   * Writes nothing, and says nothing of what the action may write.
   */
  checkAction(req: ActionRequest & { effects?: Operation[]; at?: number }): Decision {
    valid.actionRequest(req);
    if (req.effects !== undefined) valid.operations(req.effects, "effects");
    const at = req.at === undefined ? this.clock() : valid.time(req.at, "at");
    return decision(judge(this.sql, req, this.head(), at, OWN.has(req.action)));
  }

  private record(tx: Tx, input: ActInput, verdict: Decision, outcome: Outcome, error: string | null): string {
    const actionId = `a${tx.id}`;
    this.sql.run(
      `INSERT INTO actions (id, tx, at, actor, action, target, params, decision, policy, reason, outcome, error)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      actionId,
      tx.id,
      tx.at,
      input.actor,
      input.action,
      input.target ?? null,
      JSON.stringify(input.params ?? {}),
      verdict.decision,
      verdict.policy,
      verdict.reason,
      outcome,
      error,
    );
    return actionId;
  }

  private claimant(id: string): string | undefined {
    // Who said which entity is meant did not say that it is so.
    const reader = this.sql.all<{ actor: string }>("SELECT actor FROM unclear WHERE claim_id = ?", id)[0]?.actor;
    if (reader !== undefined) return reader;
    return this.sql.all<{ actor: string }>("SELECT a.actor FROM claims c JOIN actions a ON a.id = c.source WHERE c.id = ?", id)[0]?.actor;
  }

  /** The gate, and then whether the policies that allow the action grant all it asks to write. */
  private weigh(tx: Tx, input: ActInput, own: boolean): Verdict {
    const verdict = judge(this.sql, input, tx.id, tx.at, own);
    if (verdict.decision === "deny") return verdict;
    const refuse = (what: string): Verdict => ({
      ...verdict,
      decision: "deny",
      reason: `policy "${verdict.policy}" allows the action, but not to ${what}`,
    });

    const wanted = [...(input.effects ?? [])];
    if (input.job !== undefined) {
      if (!verdict.jobs.includes(input.job.kind)) return refuse(`leave a job of kind "${input.job.kind}"`);
      // A job that writes later writes for the action, and under its grants.
      if (input.job.kind === "transact") wanted.push(...(input.job.payload as { ops: Operation[] }).ops);
    }
    // Whoever made a claim is not the one to vouch for it.
    const claimed = wanted.find((o) => o.op === "confirm" && this.claimant(o.claim) === input.actor);
    if (claimed !== undefined) return refuse("confirm a claim of its own");
    const refused = wanted.map((o) => asEffect(this.sql, o)).find((effect) => !permits(this.sql, verdict, input, effect));
    return refused === undefined ? verdict : refuse(describe(refused));
  }

  /**
   * The gate and the action in one transaction: the decision, the record of
   * the action, its facts and the job that follows are written together.
   * The gate reads the facts at the time of the shard, never at a time the
   * caller names. A denial is recorded too, with nothing else. If an effect
   * breaks the ontology, none of that is written; a second transaction then
   * records the attempt as failed, with the rule it broke. If a policy asks a
   * person, and no approval that stands lets the action pass, it is kept whole
   * and waits: see `decide`.
   */
  act(input: ActInput): ActResult {
    valid.actionRequest(input);
    if (input.action === "erase") throw new Rejected("request", "to erase is a method of its own, and no action by this one");
    if (input.plan !== undefined) valid.text(input.plan, "a plan");
    if (input.effects !== undefined) valid.operations(input.effects, "effects");
    if (input.job !== undefined) {
      valid.job(input.job);
      if (input.job.kind === "transact") {
        valid.operations(valid.object(input.job.payload, "the payload of a transact job").ops, "the ops of a transact job");
      }
    }

    return this.perform(input, true, false);
  }

  /** `waits` says whether the action can wait for a person. If not, it is denied where a policy asks. `own`: see `judge`. */
  private perform(said: ActInput, waits: boolean, own = true): ActResult {
    const input = nowRequest(this.sql, said);
    return this.attempt(input, null, (tx) => {
      const weighed = this.weigh(tx, input, own);
      const verdict = decision(weighed);
      if (verdict.decision !== "ask") return verdict;
      if (!waits) return { ...verdict, decision: "deny", reason: `${verdict.reason}, and "${input.action}" cannot wait for one` };
      const approval = useApproval(this.sql, input, tx.at, (giver) => mayDecide(this.sql, weighed.by, input, giver, tx.id, tx.at));
      if (approval !== null) return { ...verdict, decision: "allow", reason: `allowed by the approval "${approval}"` };
      wait(this.sql, tx, `a${tx.id}`, input, weighed.by);
      return verdict;
    });
  }

  /** Writes an action by its verdict. `waited` is the id of one that has its record already. */
  private attempt(input: ActInput, waited: string | null, judged: (tx: Tx) => Decision, yes?: DecideInput): ActResult {
    const nothing = { factIds: [], claimIds: [], jobId: null };
    const keep = (tx: Tx, verdict: Decision, outcome: Outcome, error: string | null): string => {
      if (waited === null) return this.record(tx, input, verdict, outcome, error);
      this.sql.run("UPDATE actions SET outcome = ?, error = ? WHERE id = ?", outcome, error, waited);
      decided(this.sql, tx, waited, yes!);
      return waited;
    };
    let allowed: Decision | undefined;
    try {
      return this.write("act", (tx) => {
        const verdict = judged(tx);
        const outcome = verdict.decision === "allow" ? "allowed" : verdict.decision === "ask" ? "waiting" : "denied";
        // An action that waited keeps the decision it had; why it is denied now is said as its error.
        const error = waited !== null && outcome === "denied" ? verdict.reason : null;
        const actionId = keep(tx, verdict, outcome, error);
        const result = { ...verdict, outcome, error, tx: tx.id, actionId } as const;
        if (outcome !== "allowed") return { ...result, ...nothing };

        allowed = verdict;
        const written = this.apply(tx, input.effects ?? [], actionId);
        let jobId: string | null = null;
        if (input.job !== undefined) {
          jobId = `j${tx.id}`;
          this.leave(tx, jobId, actionId, input.job);
        }
        if (yes?.standing !== undefined) giveApproval(this.sql, tx, input, yes.standing, yes.actor);
        return { ...result, ...written, jobId };
      });
    } catch (e) {
      if (!(e instanceof Rejected) || e.code !== "ontology" || allowed === undefined) throw e;
      const verdict = allowed;
      const error = e.message;
      return this.write("act", (tx) => ({
        ...verdict, outcome: "failed", error, tx: tx.id, actionId: keep(tx, verdict, "failed", error), ...nothing,
      }));
    }
  }

  /**
   * A person says yes or no to actions that wait. With a yes, each is judged
   * again by the policies and the facts of now, and then does what it asked,
   * no more, under its own name. They are done in the order given; if one is
   * denied or fails, those after it wait on. Who may not decide one of them
   * decides none.
   */
  decide(d: DecideInput): ActResult[] {
    valid.decideInput(d);
    return this.transaction(() => {
      const now = this.clock();
      const all = d.actions.map((id) => {
        const w = waitingAction(this.sql, id, now);
        return { ...w, request: nowRequest(this.sql, w.request) };
      });
      for (const w of all) {
        if (!this.decides(w, d.actor, now)) throw new Rejected("request", `"${d.actor}" may not decide the action "${w.id}"`);
      }
      // It may end one of the others, which was read before.
      if (all.length > 1 && all.some((w) => w.request.action === "erase")) throw new Rejected("request", "an erasure is decided alone");
      const results: ActResult[] = [];
      for (const { id, request, policy } of all) {
        if (!d.approve) {
          results.push(this.refuse(id, policy, d));
          continue;
        }
        const result = this.attempt(request, id, (tx) => {
          const verdict = this.weigh(tx, request, request.action === "erase");
          if (verdict.decision === "deny") return decision(verdict);
          // The policies may ask for another by now.
          if (!mayDecide(this.sql, verdict.by, request, d.actor, tx.id, tx.at)) {
            throw new Rejected("request", `"${d.actor}" may not decide the action "${id}"`);
          }
          return { ...decision(verdict), decision: "allow", reason: `approved by "${d.actor}"` };
        }, d);
        results.push(result);
        if (result.outcome !== "allowed") break;
        if (request.action === "erase") this.eraseNow(fromAction(request), id, d.reason);
      }
      return results;
    });
  }

  private decides(w: { request: ActInput; deciders: Condition[] }, actor: string, now: number): boolean {
    return mayDecide(this.sql, w.deciders, w.request, actor, this.head(), now);
  }

  private refuse(id: string, policy: string | null, d: DecideInput): ActResult {
    return this.write("act", (tx) => {
      this.sql.run("UPDATE actions SET outcome = 'refused' WHERE id = ?", id);
      decided(this.sql, tx, id, d);
      const reason = `refused by "${d.actor}"${d.reason === undefined ? "" : `: ${d.reason}`}`;
      return { decision: "deny", policy, reason, outcome: "refused", error: null, tx: tx.id, actionId: id, factIds: [], claimIds: [], jobId: null };
    });
  }

  /** What waits for a person. */
  inbox(q: InboxQuery = {}): Inbox {
    return this.inboxOf(q);
  }

  /** The same, for one who reads: what they may decide or have asked, the claims they may read, and what is unclear and the skills proposed if they may settle or review them. */
  inboxOf(q: InboxQuery = {}, reader?: string): Inbox {
    valid.inboxQuery(q);
    const now = this.clock();
    const limit = q.limit ?? 1000;
    const actions = waiting(this.sql, now, q.plan)
      .filter((w) => reader === undefined || w.request.actor === reader || this.decides(w, reader, now))
      .slice(0, limit)
      .map(({ deciders: _, ...w }): Waiting => w);
    if (q.plan !== undefined) return { actions, claims: [], unclear: [], skills: [] };
    const settles = reader === undefined || this.mayDo(reader, "settle");
    const reviews = reader === undefined || this.mayDo(reader, "reviewSkill");
    return {
      actions,
      claims: (reader === undefined ? this : this.seenBy(reader)).claims({ waitsFor: "review", limit }),
      unclear: settles ? unclear(this.sql, limit) : [],
      skills: reviews ? listSkills(this.sql, { state: "waiting", limit }) : [],
    };
  }

  /** The approvals that were given to stand, those that are over too. */
  approvals(): Approval[] {
    return this.approvalsOf();
  }

  approvalsOf(reader?: string): Approval[] {
    return approvals(this.sql).filter((a) => reader === undefined || a.actor === reader || a.givenBy === reader);
  }

  /** From now on the approval lets nothing pass. Whoever gave it may say so, and whoever could give it now. */
  revokeApproval(input: { actor: string; id: string }): void {
    valid.object(input, "a request to revoke");
    const { actor, id } = input;
    valid.text(actor, "an actor");
    valid.text(id, "the id of an approval");
    const a = approvals(this.sql).find((x) => x.id === id);
    if (a === undefined) throw new Rejected("request", `no approval "${id}"`);
    const now = this.clock();
    const { decision: verdict, by } = judge(this.sql, a.request, this.head(), now);
    if (a.givenBy !== actor && !(verdict === "ask" && mayDecide(this.sql, by, a.request, actor, this.head(), now))) {
      throw new Rejected("request", `"${actor}" may not revoke the approval "${id}"`);
    }
    revokeApproval(this.sql, a.id, now);
  }

  /**
   * A person says which entity was meant where it could not be told, or that
   * the event is not to be kept. It is the action "settle", which must be
   * granted the claim. The event is then a claim like others: that it is so
   * is still to be confirmed.
   */
  settle(input: SettleInput): ActResult {
    valid.settleInput(input);
    const { actor, id, fields = {} } = input;
    return this.transaction(() => {
      const u = unclearEvent(this.sql, id);
      const effects: Operation[] = [];
      if (input.dismiss !== true) {
        for (const name of Object.keys(fields)) {
          if (!Object.hasOwn(u.fields, name)) throw new Rejected("request", `"${name}" is not unclear`);
        }
        const mentions = Object.entries(fields).map(([name, entity]) => [name, { words: u.fields[name].words, how: "chosen", name: entity, match: "exact" }]);
        const about = event(this.sql, u.event)?.about;
        const subject = u.claim.subject || fields[about ?? ""];
        if (subject === undefined) throw new Rejected("request", `say which "${about}" is meant`);
        effects.push({
          ...u.claim,
          subject,
          value: { ...(u.claim.value as object), ...fields },
          mentions: { ...u.claim.mentions, ...Object.fromEntries(mentions) },
        });
      }
      const result = this.perform({ actor, action: "settle", params: { unclear: id }, effects }, false);
      if (result.outcome === "allowed") settled(this.sql, id, actor, result.claimIds[0] ?? null, this.clock());
      return result;
    });
  }

  /** What goes together among the things of a type: see patterns.ts. It is a count, and changes nothing. */
  patterns(input: PatternsInput): Patterns {
    valid.patternsInput(input);
    return patternsOf(this.sql, input, this.clock());
  }

  /** Which entities of a type may be one that is there twice. It is a guess, and changes nothing: see `merge`. */
  duplicates(q: { type: string; limit?: number }): Duplicate[] {
    valid.duplicatesQuery(q);
    return duplicates(this.sql, q.type, q.limit ?? 100, this.clock());
  }

  /**
   * A person says that two entities are one, or that they are not. It is the
   * action "merge", and so must be granted; no agent should be. All that was
   * known of `from` is then known of `into`, and `from` is another id of it.
   */
  merge(input: MergeInput): ActResult & { differed: Differed[] } {
    valid.mergeInput(input);
    return this.transaction(() => {
      const { actor, into: said, same = true, ...params } = input;
      const [from, into] = [nowKnownAs(this.sql, input.from), nowKnownAs(this.sql, said)];
      const result = this.perform({ actor, action: "merge", target: into, params: { ...params, same } }, false);
      if (result.outcome !== "allowed") return { ...result, differed: [] };
      const m = { ...input, from, into };
      mergeable(this.sql, m);
      if (!same) {
        setApart(this.sql, m);
        return { ...result, differed: [] };
      }
      const written = this.write("merge", (tx) => {
        const factIds: string[] = [];
        const differed = merge(this.sql, tx, m, (ops) => factIds.push(...this.apply(tx, ops, result.actionId).factIds));
        return { tx: tx.id, differed, factIds };
      });
      for (const p of policies(this.sql)) this.sayWhich("policy", p.id, p, nowPolicy(this.sql, p));
      this.sayWhichOf({ events: events(this.sql), paths: paths(this.sql) });
      return { ...result, ...written };
    });
  }

  /**
   * Refuses what names an entity by an id it has no more, in the common memory:
   * a space does not know what was merged there, and may have one of its own by
   * that id. So whoever wrote the rule says which is meant.
   */
  private sayWhich(kind: string, name: string, def: unknown, now: unknown): void {
    if (this.place() === null && canonical(now) !== canonical(def)) {
      throw new Rejected("request", `the ${kind} "${name}" names an entity by an id that was merged into another: name the one it is now`);
    }
  }

  private sayWhichOf(def: OntologyDef): void {
    for (const [name, e] of Object.entries(def.events ?? {})) this.sayWhich("event", name, e, nowEvent(this.sql, e));
    for (const [name, p] of Object.entries(def.paths ?? {})) this.sayWhich("path", name, p, nowPath(this.sql, p));
  }

  /** What a merge answers one who reads only what the policies let them: that the two differed, and the values if they may read them. */
  shownTo(reader: string, into: string, result: ActResult & { differed: Differed[] }): ActResult & { differed: Pick<Differed, "predicate">[] } {
    const seen = this.seenBy(reader);
    return { ...result, differed: result.differed.map((d) => (seen.history({ subject: into, predicate: d.predicate, limit: 1 }).length > 0 ? d : { predicate: d.predicate })) };
  }

  /** Where a value is kept, and what would become of each. It writes nothing. Who may erase it, or may ask to, is shown it whole. */
  erasure(input: ErasureInput): Preview {
    valid.erasureInput(input);
    const { denied } = this.mayErase(input);
    if (denied !== null) throw new Rejected("request", `"${input.actor}" may not erase: ${denied}`);
    return previewOf(this.sql, input);
  }

  /**
   * Erases what `erasure` showed, and nothing else. It is the action "erase",
   * and so must be granted. If a policy asks a person first, it waits, and is
   * done when one says yes, if what was shown is still what is there.
   */
  erase(input: EraseInput): ActResult & { erased: Erasure | null; notes: string[] } {
    valid.eraseInput(input);
    return this.transaction(() => {
      const { target, denied } = this.mayErase(input);
      if (denied === null) erasable(this.sql, input);
      // Who may not is told no more than that, and what they gave as reason was not looked at, so it is not kept.
      const kept = denied === null ? input : { ...input, reason: "", plan: "", also: [] };
      // Words cannot wait: what waits is written down, and they are what is to go.
      const result = this.perform(asAction(kept, target), input.words === undefined);
      const erased = result.outcome === "allowed" ? this.eraseNow(input, result.actionId) : null;
      return { ...result, erased, notes: erased === null ? [] : [`a backup of the store may hold it until ${new Date(erased.at + BACKUP).toISOString().slice(0, 10)}`] };
    });
  }

  /** The gate is asked for each of whom something is named, and once more for words, which may be of anyone. */
  private mayErase(input: ErasureInput): { target: string | null; denied: string | null } {
    const all = erasedOf(this.sql, input);
    const said = (all.length === 0 ? [null] : all).map((target) => ({ target, ...judge(this.sql, { actor: input.actor, action: "erase", target }, this.head(), this.clock(), true) }));
    const first = said.find((v) => v.decision === "deny") ?? said.find((v) => v.decision === "ask") ?? said[0];
    return { target: first.target, denied: first.decision === "deny" ? first.reason : null };
  }

  private eraseNow(input: EraseInput, actionId: string, yes = ""): Erasure {
    const found = erasable(this.sql, input, [input.reason, yes]);
    return this.write("erase", (tx) => erase(this.sql, tx, input, found, actionId));
  }

  /** That something was erased: of what, by whom, when and why, and never what it was. */
  erasures(q: { subject?: string; limit?: number } = {}): Erasure[] {
    return this.erasuresOf(q);
  }

  erasuresOf(q: { subject?: string; limit?: number } = {}, reader?: string): Erasure[] {
    valid.erasuresQuery(q);
    return reader === undefined || this.mayDo(reader, "erase") ? erasures(this.sql, q) : [];
  }

  /** An agent sets out for a goal. */
  startRun(input: StartRun): { id: string } {
    valid.startRun(input);
    return this.transaction(() => startRun(this.sql, input, this.clock()));
  }

  /** What an agent did for its goal: one use of a tool. Says if it did the very same before. */
  addStep(input: StepInput): Added {
    valid.step(input);
    return this.transaction(() => addStep(this.sql, input, this.clock()));
  }

  endRun(input: EndRun): Run {
    valid.endRun(input, RESULTS);
    return this.transaction(() => endRun(this.sql, input, this.clock()));
  }

  /** Another than the agent says whether the goal was reached. It is the action "judgeRun", and so must be granted. */
  judgeRun(input: JudgeRun): ActResult {
    valid.judgeRun(input);
    const { actor, run, reached } = input;
    return this.transaction(() => {
      judgeable(this.sql, input);
      const result = this.perform({ actor, action: "judgeRun", params: { run, reached } }, false);
      if (result.outcome === "allowed") {
        judged(this.sql, input, this.clock());
        if (usedCommon(this.sql, rowOf(run)).length > 0) this.write("verdict", (tx) => this.leave(tx, `j${tx.id}`, null, { kind: "verdict", payload: { run } }));
      }
      return result;
    });
  }

  /** A run with its steps, and the runs that are part of it. */
  run(q: RunQuery): (Run & { skills: string[]; trace: Step[]; parts: Run[] }) | null {
    return this.runOf(q);
  }

  runOf(q: RunQuery, reader?: string): (Run & { skills: string[]; trace: Step[]; parts: Run[] }) | null {
    valid.runQuery(q);
    const run = getRun(this.sql, q.id, this.keptTo(reader));
    if (run === null) return null;
    const limit = q.limit ?? 1000;
    return { ...run, skills: skillsOf(this.sql, q.id), trace: stepsOf(this.sql, q.id, q.after ?? 0, limit), parts: listRuns(this.sql, { parent: q.id, limit }) };
  }

  runs(q: RunsQuery = {}): Run[] {
    return this.runsOf(q);
  }

  runsOf(q: RunsQuery = {}, reader?: string): Run[] {
    valid.runsQuery(q, RESULTS);
    return listRuns(this.sql, q, this.keptTo(reader));
  }

  /** The ways in which tools failed in the late runs, the most frequent first. */
  troubles(q: TroublesQuery = {}): Troubles {
    return this.troublesOf(q);
  }

  troublesOf(q: TroublesQuery = {}, reader?: string): Troubles {
    valid.troublesQuery(q);
    return troubles(this.sql, q, this.keptTo(reader));
  }

  /** Whose runs a reader is kept to: their own, unless a policy allows them "readRuns". */
  private keptTo(reader: string | undefined): string | undefined {
    return reader === undefined || this.mayDo(reader, "readRuns") ? undefined : reader;
  }

  private mayDo(actor: string, action: string, params?: Record<string, unknown>): boolean {
    return judge(this.sql, { actor, action, params }, this.head(), this.clock(), true).decision === "allow";
  }

  /**
   * An agent, or a person, says how a thing is done well. It is on trial
   * with them first, and then waits for a review, unless a policy allows its
   * author the action "writeSkill".
   */
  proposeSkill(input: ProposeSkill): Skill {
    valid.proposeSkill(input);
    const { actor } = input;
    return this.transaction(() => {
      const keptTo = this.keptTo(actor);
      const skill = proposeSkill(this.sql, input, this.clock(), (run) => getRun(this.sql, run, keptTo) !== null);
      if (skill.state === "active" || skill.by !== actor || !this.mayDo(actor, "writeSkill", { skill: skill.id })) return skill;
      const { outcome } = this.perform({ actor, action: "writeSkill", params: { skill: skill.id } }, false);
      if (outcome !== "allowed") return skill;
      reviewed(this.sql, skill, { actor, approve: true }, this.clock());
      return getSkill(this.sql, skill.id)!;
    });
  }

  /**
   * A person lets agents have a skill, or not, or no more. It is the action
   * "reviewSkill", and so must be granted. One that never served is approved
   * only by who may do "writeSkill" too.
   */
  reviewSkill(input: ReviewSkill): ActResult {
    valid.reviewSkill(input);
    const { actor, id, approve } = input;
    return this.transaction(() => {
      const skill = reviewable(this.sql, input, this.mayDo(actor, "writeSkill", { skill: id }));
      const result = this.perform({ actor, action: "reviewSkill", params: { skill: id, approve } }, false);
      if (result.outcome === "allowed") reviewed(this.sql, skill, input, this.clock());
      return result;
    });
  }

  /** An agent takes a skill for its run. What is found of the run counts for the skill. */
  useSkill(input: UseSkill): Skill {
    return this.takeSkill(input, null);
  }

  /** The same in a space, which may be given the skill by the common memory. */
  takeSkill(input: UseSkill, common: Skill | null): Skill {
    valid.useSkill(input);
    return this.transaction(() => useSkill(this.sql, input, this.clock(), common));
  }

  skillFor(input: Pick<UseSkill, "actor" | "id">): Skill | null {
    return skillFor(this.sql, input, this.clock());
  }

  /** Of the skills of the common memory, those an actor would get here by their name: one of the space goes before. */
  notHidden(common: Skill[], actor: string): Skill[] {
    return common.filter((k) => this.skillFor({ actor, id: k.name }) === null);
  }

  skills(q: SkillsQuery = {}): Skill[] {
    return this.skillsOf(q);
  }

  /** The same, for one who reads: the active skills for them and those they proposed, on trial too; all, if they may review. */
  skillsOf(q: SkillsQuery = {}, reader?: string): Skill[] {
    valid.skillsQuery(q, SKILL_STATES);
    return listSkills(this.sql, q, reader === undefined || this.mayDo(reader, "reviewSkill") ? undefined : readerOf(this.sql, reader, this.clock()), reader);
  }

  usable(actor: string, but: string[] = []): Skill[] {
    return usable(this.sql, actor, but, this.clock());
  }

  /** Adds what was said to a session, which begins with its first message. */
  addMessages(input: AddMessages): Session {
    valid.addMessages(input);
    return this.transaction(() => addMessages(this.sql, this.withNow(input), this.clock()));
  }

  /** Puts a summary in place of the first messages of a session, in what `context` gives. The messages stay. */
  summarize(input: Summarize): Session {
    valid.summarize(input);
    return this.transaction(() => summarize(this.sql, input));
  }

  /** What the next summary of a session has to be made of. */
  toSummarize(input: ToSummarize): SummaryPart {
    valid.toSummarize(input);
    return toSummarize(this.sql, input);
  }

  /** The sessions to be summarized now that nobody waits. */
  toCompact(q: ToCompact = {}): Compactable[] {
    return this.toCompactOf(q);
  }

  toCompactOf(q: ToCompact = {}, reader?: string): Compactable[] {
    valid.toCompact(q, LAYERS);
    const actor = q.actor ?? reader;
    return actor !== undefined && !this.mayHear(actor, reader) ? [] : toCompact(this.sql, { ...q, actor }, this.clock());
  }

  /** A session with its messages. */
  session(q: SessionQuery): (Session & { said: Message[] }) | null {
    return this.sessionOf(q);
  }

  /** The same, for one who reads: their own, or anyone's if a policy allows them "readSessions". */
  sessionOf(q: SessionQuery, reader?: string): (Session & { said: Message[] }) | null {
    valid.sessionQuery(q);
    const actor = q.actor ?? reader;
    if (actor === undefined) throw new Rejected("request", "say whose session, in actor");
    if (!this.mayHear(actor, reader)) return null;
    const session = getSession(this.sql, actor, q.id);
    return session && { ...session, said: messagesOf(this.sql, actor, q.id, q.after ?? 0, q.limit ?? 1000) };
  }

  sessions(q: SessionsQuery = {}): Session[] {
    return this.sessionsOf(q);
  }

  sessionsOf(q: SessionsQuery = {}, reader?: string): Session[] {
    valid.sessionsQuery(q);
    const actor = q.actor ?? reader;
    return actor !== undefined && !this.mayHear(actor, reader) ? [] : listSessions(this.sql, { ...this.withNow(q), actor });
  }

  /** What was said of something, in all sessions of the actor with one other. */
  mentions(q: MentionsInput, near: string[][]): Omit<Mentions, "notes"> {
    return mentions(this.sql, this.withNow(q), near);
  }

  /** Whom a session is with, by the id of now. */
  private withNow<T extends { with?: string }>(a: T): T {
    return a.with === undefined ? a : { ...a, with: nowKnownAs(this.sql, a.with) };
  }

  /** Messages whose senders have the ids of now. */
  sentBy<T extends { sender?: string }>(messages: T[]): T[] {
    return messages.map((m) => (m.sender === undefined ? m : { ...m, sender: nowKnownAs(this.sql, m.sender) }));
  }

  private mayHear(actor: string, reader: string | undefined): boolean {
    return reader === undefined || actor === reader || this.mayDo(reader, "readSessions");
  }

  /** All layers for one turn. The facts are those `reader` may read; without one, all. */
  turnContext(input: ContextInput, near: Near, reader: string | undefined, others: Offer[]): TurnContext {
    return turnContext(this.sql, this.factsFor(reader), this.withNow(input), near, this.head(), this.clock(), this.keptTo(input.actor), others.map((o) => ({ ...o, skills: this.notHidden(o.skills, input.actor) })));
  }

  /** What this memory has for a turn in another space. */
  offer(input: ContextInput, near: Near, reader?: string): Offer {
    return offer(this.sql, this.factsFor(reader), input, near, this.head(), this.clock(), this.keptTo(input.actor));
  }

  private factsFor(reader: string | undefined): Sql {
    return reader === undefined ? this.sql : this.seenBy(reader).sql;
  }

  /** An action with all it wrote, its job's writes included: the audit of one decision. */
  explain(actionId: string): { action: ActionRecord; decided: Decided | null; facts: Fact[]; claims: Claim[]; jobs: Job[]; erased: { id: string; at: number; facts: string[]; claims: string[] }[] } | null {
    valid.text(actionId, "the id of an action");
    const row = this.sql.all<Omit<ActionRecord, "params"> & { params: string }>(
      `SELECT id, tx, at, actor, action, target, params, decision, policy, reason, outcome, error
       FROM actions WHERE id = ?`,
      actionId,
    )[0];
    if (row === undefined) return null;
    return {
      action: { ...row, params: JSON.parse(row.params) },
      decided: decisionOf(this.sql, actionId),
      facts: factsOf(this.sql, actionId),
      claims: claimsOf(this.sql, actionId),
      jobs: this.sql.all<JobRow>("SELECT * FROM jobs WHERE action_id = ?", actionId).map(toJob),
      // It wrote more than is here.
      erased: erasures(this.sql, {}, actionId).map(({ id, at, facts, claims }) => ({ id, at, facts, claims })),
    };
  }

  jobs(q: { state?: JobState; limit?: number } = {}): Job[] {
    const { state = "pending", limit = 1000 } = valid.object(q, "a query");
    if (state !== "pending" && state !== "done" && state !== "failed") {
      throw new Rejected("request", "state is pending, done or failed");
    }
    return this.sql
      .all<JobRow>("SELECT * FROM jobs WHERE state = ? ORDER BY run_at, tx LIMIT ?", state, valid.limit(limit))
      .map(toJob);
  }

  /**
   * The context for a query: see search.ts. `vectorHits` are the facts the
   * vector index named; the shard asks it, outside.
   */
  compile(input: CompileInput, vectorHits: string[]): Context {
    valid.compileInput(input);
    return compile(this.sql, input, vectorHits, this.head(), this.clock());
  }

  /** The tokens of the tenant, revoked ones too, without what opens the door. */
  tokens(): TokenInfo[] {
    return tokens(this.sql);
  }

  /** From now on the token opens nothing. */
  revokeToken(id: string): void {
    valid.text(id, "the id of a token");
    revokeToken(this.sql, id, this.clock());
  }

  // What follows is for the shard that runs the jobs and feeds the vector index, not for callers.

  /**
   * Does a request once, however often it comes. What it writes and its
   * answer are kept in one transaction, so that a caller who was lost in the
   * middle asks again with the same key, and is told what came of the first.
   * An answer that it was refused is kept too: a late copy of the request must
   * not do what its caller was told was not done. `request` is a digest.
   */
  once<T>(key: string, request: string, body: () => T): T {
    return this.transaction(() => {
      const now = this.clock();
      this.sql.run("DELETE FROM answers WHERE at <= ?", now - KEPT);
      const kept = this.kept<T>(key, request);
      if (kept !== undefined) return kept;
      const answer = body();
      this.sql.run("INSERT INTO answers (key, request, answer, at) VALUES (?, ?, ?, ?)", key, request, JSON.stringify(answer), now);
      return answer;
    });
  }

  /** What a request with this key was answered, if one was. */
  kept<T>(key: string, request: string): T | undefined {
    const row = this.sql.all<{ request: string; answer: string }>(
      "SELECT request, answer FROM answers WHERE key = ? AND at > ?",
      key,
      this.clock() - KEPT,
    )[0];
    if (row === undefined) return undefined;
    if (row.request !== request) throw otherRequest();
    return JSON.parse(row.answer) as T;
  }

  /** Claims an event that was read, as the action "extract". That is done at once or not at all. */
  claimRead(actor: string, message: string, claim: EventClaim): ActResult {
    valid.operation(claim);
    return this.perform({ actor, action: "extract", params: { message }, effects: [claim] }, false);
  }

  keepUnclear(actor: string, message: string, claim: EventClaim, fields: Record<string, Unclear>): string {
    valid.time(claim.validFrom, "validFrom");
    return this.write("unclear", (tx) => keepUnclear(this.sql, tx, actor, message, claim, fields));
  }

  saveToken(id: string, input: TokenInput, methods: string[]): void {
    saveToken(this.sql, id, input, methods, this.clock());
  }

  liveToken(id: string): TokenInfo | null {
    return liveToken(this.sql, id, this.clock());
  }

  events(): Record<string, EventDef> {
    return events(this.sql);
  }

  /** What the ontology tells a model that reads. */
  lexicon(): Lexicon {
    return { events: events(this.sql), types: typeDefs(this.sql), paths: paths(this.sql) };
  }

  claim(id: string): Claim {
    return claim(this.sql, id);
  }

  pendingIndex(limit: number): { factId: string; text: string }[] {
    return pendingIndex(this.sql, limit);
  }

  /** A text the embedder did not take waits behind the others, and after some tries no more. What it is of is still found by its words. */
  notEmbedded(id: string, text: string, error: string): void {
    this.transaction(() => {
      if (!stillWaits(this.sql, id, text)) return;
      const [{ tries }] = this.sql.all<{ tries: number }>(
        "INSERT INTO embed_tries (id, tries, error) VALUES (?, 1, ?) ON CONFLICT (id) DO UPDATE SET tries = tries + 1, error = excluded.error RETURNING tries",
        id, error,
      );
      this.sql.run("DELETE FROM outbox WHERE fact_id = ?", id);
      // Left out, it must not be found by what it said before a part of it was erased.
      toIndex(this.sql, id, tries < EMBED_TRIES ? text : "");
    });
  }

  leftOut(): number {
    return this.sql.all<{ n: number }>("SELECT count(*) AS n FROM embed_tries WHERE tries >= ?", EMBED_TRIES)[0].n;
  }

  pendingCount(): number {
    return this.sql.all<{ n: number }>("SELECT count(*) AS n FROM outbox")[0].n;
  }

  wasIndexed(sent: { factId: string; text: string }[]): void {
    this.transaction(() => wasIndexed(this.sql, sent));
  }

  /** The pending jobs whose time has come. */
  dueJobs(now: number, limit = 50): Job[] {
    return this.sql
      .all<JobRow>("SELECT * FROM jobs WHERE state = 'pending' AND run_at <= ? ORDER BY run_at, tx, rowid LIMIT ?", now, limit)
      .map(toJob);
  }

  /** When the next pending job is due, if there is one. */
  nextJobRun(): number | null {
    return this.sql.all<{ at: number | null }>("SELECT min(run_at) AS at FROM jobs WHERE state = 'pending'")[0].at;
  }

  private pending(id: string): JobRow {
    const job = this.sql.all<JobRow>("SELECT * FROM jobs WHERE id = ? AND state = 'pending'", id)[0];
    if (job === undefined) throw new Rejected("request", `no pending job "${id}"`);
    return job;
  }

  /** What a check did not decide, a person is to. */
  private leaveToReview(job: JobRow): void {
    if (job.kind === "check") toReview(this.sql, (JSON.parse(job.payload) as { claim: string }).claim);
  }

  /** The job is done, and what it wrote is written with that, as of its action. */
  finishJob(id: string, ops: Operation[]): { tx: number } & Written {
    valid.operations(ops, "what a job writes");
    return this.write("job", (tx) => {
      const job = this.pending(id);
      const source = job.action_id === "" ? null : job.action_id;
      const written = this.apply(tx, ops, source, job.kind === "check" ? id : source);
      this.sql.run("UPDATE jobs SET state = 'done', done_tx = ? WHERE id = ?", tx.id, id);
      this.leaveToReview(job);
      return { tx: tx.id, ...written };
    });
  }

  /** The job failed for a reason that will not pass. It is not tried again. */
  failJob(id: string, error: string): void {
    this.write("job", (tx) => {
      const job = this.pending(id);
      this.sql.run("UPDATE jobs SET state = 'failed', error = ?, done_tx = ? WHERE id = ?", error, tx.id, id);
      this.leaveToReview(job);
    });
  }

  /** The job failed for a reason that may pass. It is tried again later, a few times. */
  retryJob(id: string, error: string, now: number): void {
    const attempts = this.pending(id).attempts + 1;
    if (attempts >= MAX_ATTEMPTS) return this.failJob(id, error);
    this.transaction(() =>
      this.sql.run(
        "UPDATE jobs SET attempts = ?, error = ?, run_at = ? WHERE id = ?",
        attempts,
        error,
        now + backoff(attempts),
        id,
      ),
    );
  }
}
