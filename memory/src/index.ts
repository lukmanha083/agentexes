/// <reference path="./env.d.ts" />
import { DurableObject } from "cloudflare:workers";
import type { DecideInput, SettleInput } from "./approvals";
import type { EndRun, JudgeRun, RunQuery, RunsQuery, StartRun, StepInput, TroublesQuery } from "./runs";
import { OFFER_ALL, fromCommon, isSkillId, type Skill, type ProposeSkill, type ReviewSkill, type SkillsQuery, type UseSkill } from "./skills";
import { from, LAYERS, type ContextInput, type Near, type Offer, type ToCompact, type TurnContext } from "./layers";
import { migrate, UNFIT } from "./schema";
import { COMMON, commonId, hasTables, opens, refused, shardName, type BaseEntry, type Place, type SpacesQuery } from "./spaces";
import type { AddMessages, Mentions, MentionsInput, SessionQuery, SessionsQuery, Summarize, ToSummarize } from "./sessions";
import { METHODS, type Method } from "./client";
import type { ClaimQuery } from "./claims";
import type { EraseInput, ErasureInput } from "./erase";
import { readRequest, toClaims, type Check, type ExtractInput, type Extracted, type Reader } from "./extract";
import type { FactInput, Query } from "./facts";
import type { GraphInput } from "./graph";
import type { ActionRequest, Policy } from "./gate";
import type { HabitsInput } from "./habits";
import { checks, handlers, type JobHandler } from "./handlers";
import { mcp, type Desk } from "./mcp";
import { Memory, otherRequest, type ActInput, type InboxQuery, type Job, type JobState, type Operation } from "./memory";
import type { MergeInput } from "./merge";
import type { OntologyDef } from "./ontology";
import type { ProfileInput } from "./profile";
import { claude } from "./reader";
import type { ResolveInput } from "./resolve";
import { reach, type CompileInput, type Context } from "./search";
import type { PatternsInput } from "./things";
import { hex, issue, verify, type TokenInfo, type TokenInput } from "./tokens";
import * as valid from "./validate";
import { hashEmbedder, httpEmbedder, localVectors, vectorize, workersAi, type Embedder, type VectorIndex } from "./vectors";
import { canonical, Rejected, type Sql, type SqlValue } from "./sql";

/**
 * What a method of the shard answers. A request that breaks a rule is an
 * answer, not a failure of the shard, so it is returned and not thrown.
 */
export type Result<T> = { ok: true; value: T } | { ok: false; code: Rejected["code"]; error: string };

/** What the bearer of a token is told: an answer, or that the token does not open this. */
export type Answer = Result<unknown> | { ok: false; status: 401 | 403 | 503; error: string };

const forbidden = (error: string): Answer => ({ ok: false, status: 403, error });

/** The methods for whoever runs the platform. No token of a tenant opens them, or it could make itself a wider one. */
const OPERATOR = new Set<string>(["createToken", "tokens", "revokeToken", "deleteSpace"]);
/** The methods of the common memory alone: what they say holds for all spaces. */
const COMMON_ONLY = new Set<string>([...OPERATOR, "defineOntology", "definePolicy", "share", "spaces"]);
const GRANTABLE = METHODS.filter((m) => !OPERATOR.has(m));
/** The methods that write past the gate, the ontology, the policies, and facts on nobody's behalf, and the one that names all spaces. A token has them only if it names them. */
const PAST_GATE = new Set<string>(["defineOntology", "definePolicy", "transact", "remember", "flushIndex", "share", "spaces"]);
/** The methods by which a person decides. A token has them only if it names them, so that no agent gets them unasked. */
const DECIDES = new Set<string>(["decide", "settle", "revokeApproval", "judgeRun", "reviewSkill", "merge", "erasure", "erase"]);
/** The methods by which an agent keeps the trace of its own work, and what it learns. */
const TRACES = new Set<string>(["startRun", "addStep", "endRun", "proposeSkill", "useSkill", "addMessages", "toSummarize", "summarize"]);
/** The methods that take the actor. */
const ACTS = new Set<string>(["act", "checkAction", "extract", "context", "mentions", ...DECIDES, ...TRACES]);
/** The methods that read at once, from the memory as the reader may see it. */
const READS = new Set<string>(["recall", "history", "claims", "resolve", "graph", "entity", "profile", "habits", "explain", "jobs", "duplicates", "patterns"]);

/** The methods that change nothing of what waits for a person. That may end with time, so it is told after these too, but not each time. */
const STILL = new Set<string>([...READS, "head", "checkAction", "compile", "context", "mentions", "approvals", "run", "runs", "troubles", "session", "sessions", "toCompact", "toSummarize", "skills", "flushIndex", "erasure", "erasures", "desk"]);

const TELL = 60_000;

/** A handler that takes longer than this is taken to have failed, and is tried again. */
const HANDLER_TIMEOUT = 60_000;
/** A model that takes longer than this to read has failed. */
const READ_TIMEOUT = 240_000;
/** And an embedder or a vector index. */
const INDEX_TIMEOUT = 30_000;

/** How long a written fact waits for others before the batch goes to the vector index. */
const INDEX_DELAY = 2_000;
const INDEX_BATCH = 64;
/** How long to wait before the vector index is tried again after it failed. */
const INDEX_RETRY = 30_000;

/** How long before a store that cannot be opened is tried again, if nobody asks. */
const UNFIT_RETRY = 3_600_000;

/** How long a space works by the rules it last asked for: a policy or a token that is changed holds everywhere after this. */
const FRESH = 5_000;

/** The signal tells the work to stop when nobody waits for it any more. */
async function within<T>(ms: number, work: (signal: AbortSignal) => T | Promise<T>): Promise<T> {
  const stop = new AbortController();
  let timer: ReturnType<typeof setTimeout> | null = null;
  const late = new Promise<never>((_, reject) => {
    timer = setTimeout(() => {
      reject(new Error(`no answer within ${ms} ms`));
      stop.abort();
    }, ms);
  });
  try {
    return await Promise.race([work(stop.signal), late]);
  } finally {
    if (timer !== null) clearTimeout(timer);
  }
}

function attempt<T>(body: () => T): Result<T> {
  try {
    return { ok: true, value: body() };
  } catch (e) {
    if (e instanceof Rejected) return { ok: false, code: e.code, error: e.message };
    throw e;
  }
}

/** What tells one request from another that comes with the same key. */
async function digest(method: Method, arg: unknown): Promise<string> {
  return hex(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`${method}\n${canonical(arg)}`)));
}

/**
 * One shard: the memory of one tenant or agent, in the SQLite of a Durable
 * Object. It is the only writer of its store, and `transactionSync` is the
 * turn: what a method writes is committed whole or rolled back whole.
 * From another Worker, `client` in ./client gives these methods plainly.
 */
export class Shard extends DurableObject<Env> {
  private opened: Memory;
  /** Why its store cannot be opened by this version. Then it does nothing, but may be deleted. */
  private unfit: unknown = null;
  private sql: Sql;
  private embedder: Embedder;
  private vectors: VectorIndex;
  /** The space this shard is; null for a common memory. */
  private place: Place | null;
  /** Whether it has its tables: a space that was never let in has none. */
  private ready: boolean;
  /** For how long what the common memory said is taken as so. */
  freshFor = FRESH;
  checks: Record<string, Check> = { ...checks };
  /** The handlers of jobs, by kind. */
  handlers: Record<string, JobHandler> = { ...handlers, check: (job, env) => this.check(job, env), verdict: (job) => this.verdict(job) };
  /** The model that reads messages, if one is set. */
  reader: Reader | null;

  private get memory(): Memory {
    if (this.unfit !== null) throw this.unfit;
    return this.opened;
  }

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    const storage = ctx.storage;
    const sql: Sql = {
      all: <T>(query: string, ...args: SqlValue[]) =>
        storage.sql.exec(query, ...args).toArray() as T[],
      run: (query, ...args) => void storage.sql.exec(query, ...args),
    };
    // Whoever has any token of a tenant may name a space: its tables are made when it is let in.
    this.ready = ctx.id.name?.includes("/") !== true || hasTables(sql);
    try {
      if (this.ready) migrate(sql, (body) => storage.transactionSync(body));
    } catch (e) {
      console.error(e);
      this.unfit = e;
      this.ready = false;
    }
    this.sql = sql;
    this.opened = new Memory(sql, (body) => storage.transactionSync(body), () => Date.now());
    // Search is outside the shard where there is an outside: Workers AI and
    // Vectorize if they are bound, else an embedder at a URL, else stand-ins.
    const model = env.EMBED_MODEL ?? "@cf/baai/bge-base-en-v1.5";
    if (env.AI) this.embedder = workersAi(env.AI, model);
    else if (env.EMBED_URL) this.embedder = httpEmbedder(env.EMBED_URL, model);
    else this.embedder = hashEmbedder();
    this.place = this.ready ? this.memory.place() : null;
    // A space is small and there may be very many: it searches its own vectors, as an index outside has room for some thousands of shards.
    this.vectors = env.VECTORIZE && this.place === null ? vectorize(env.VECTORIZE, ctx.id) : localVectors(sql);
    this.reader = env.ANTHROPIC_API_KEY ? claude(env.ANTHROPIC_API_KEY, env.EXTRACT_MODEL ?? "claude-haiku-5-5") : null;
    // Should an alarm ever be lost, the next waking of the shard sets it again.
    if (this.ready) ctx.blockConcurrencyWhile(() => this.schedule());
  }

  /**
   * Keeps the alarm at the time of the next work: the next pending job, or
   * the vector index, a little after a fact is written so that facts go to
   * it in batches. It does not throw: the next waking tries again.
   */
  private async schedule(): Promise<void> {
    try {
      const job = this.memory.nextJobRun() ?? Infinity;
      const index =
        this.memory.pendingIndex(1).length > 0 ? Math.max(Date.now() + INDEX_DELAY, this.indexRetryAt) : Infinity;
      const next = Math.min(job, index);
      if (next === Infinity) return await this.ctx.storage.deleteAlarm();
      // An alarm that is set and earlier is left: writes that keep coming must not put it off for ever.
      const set = await this.ctx.storage.getAlarm();
      if (set === null || set > next) await this.ctx.storage.setAlarm(next);
    } catch (e) {
      console.error("the alarm could not be set", e);
    }
  }

  async alarm(): Promise<void> {
    // What waits is done when a version comes that can open the store.
    if (this.unfit !== null) return this.ctx.storage.setAlarm(Date.now() + UNFIT_RETRY);
    if (!this.ready) return;
    if (this.place !== null) {
      try {
        // What a job writes is held to the rules of now too.
        await this.fresh(this.place);
      } catch (e) {
        console.error("the space could not have the rules, and its jobs wait", e);
        return this.ctx.storage.setAlarm(Date.now() + INDEX_RETRY);
      }
    }
    await this.runJobs(Date.now());
    if (Date.now() >= this.indexRetryAt) await this.indexPending();
    await this.report();
    await this.schedule();
  }

  // What follows is of spaces: see spaces.ts.

  private shard(name: string): DurableObjectStub<Shard> {
    return this.env.SHARD.get(this.env.SHARD.idFromName(name)) as DurableObjectStub<Shard>;
  }

  private common(): DurableObjectStub<Shard> {
    return this.shard(this.place!.tenant);
  }

  /** What was asked of the common memory, and when, by the token it was asked about. */
  private asked = new Map<string, { at: number; answer: Promise<TokenInfo | null> }>();

  /** Sees to it that the space has the rules of now, and answers with the token if it still holds. It throws if it cannot. */
  private fresh(place: Place, tokenId = ""): Promise<TokenInfo | null> {
    const last = this.asked.get(tokenId);
    if (last !== undefined && Date.now() - last.at < this.freshFor) return last.answer;
    if (this.asked.size > 1000) this.asked.clear();
    const answer = (async () => {
      const { entries, token, open } = await this.shard(place.tenant).forSpace(place.space, this.ready ? this.memory.baseHead() : 0, tokenId);
      if (!open) return token;
      if (this.place === null) {
        migrate(this.sql, (body) => this.ctx.storage.transactionSync(body));
        this.unfit = null;
        this.memory.settleIn(place);
        this.ready = true;
        this.place = place;
        this.vectors = localVectors(this.sql);
      }
      this.memory.applyBase(entries);
      return token;
    })();
    this.asked.set(tokenId, { at: Date.now(), answer });
    answer.catch(() => this.asked.delete(tokenId));
    return answer;
  }

  /** Asked by a space: what is new for all, and what a token may do. With one that does not open the space, none is made. */
  async forSpace(space: string, after: number, tokenId: string): Promise<{ entries: BaseEntry[]; token: TokenInfo | null; open: boolean }> {
    const token = tokenId === "" ? null : this.memory.liveToken(tokenId);
    if (tokenId !== "" && (token === null || !opens(token.spaces, space))) return { entries: [], token, open: false };
    this.memory.openSpace(space);
    return { entries: this.memory.baseSince(after), token, open: true };
  }

  /** A call to a space: by the bearer of a token whose signature was found good, for an actor, or by the platform itself. */
  async enter(place: Place, who: { token?: string; actor?: string }, method: Method | "desk", arg: unknown, key?: string): Promise<Answer> {
    const named = attempt(() => valid.space(place.space));
    if (!named.ok) return named;
    let token: TokenInfo | null = null;
    try {
      token = await this.fresh(place, who.token);
    } catch (e) {
      console.error("the space could not have the rules", e);
      // The platform itself may come in and put right what hinders: it goes past the policies anyway.
      if (this.place === null || who.token !== undefined || who.actor !== undefined) return { ok: false, status: 503, error: `the space could not have the rules of the common memory: ${e instanceof Error ? e.message : String(e)}` };
    }
    if (who.token !== undefined && (token === null || (token.expiresAt !== null && token.expiresAt <= Date.now()))) return { ok: false, status: 401, error: "not authorized" };
    if (token !== null && !opens(token.spaces, place.space)) return forbidden(`the token does not open the space "${place.space}"`);
    if (COMMON_ONLY.has(method)) return attempt(() => { throw refused(method); });
    let answer: Answer;
    if (token !== null) answer = await this.byToken(token, method, arg, key, who.actor);
    else if (method === "desk") answer = forbidden("MCP takes the token of an agent");
    else if (who.actor !== undefined) answer = await this.as(who.actor, method, arg, key);
    else answer = await this.call(method, arg, key);
    // What is refused wrote nothing.
    if ((answer.ok && !STILL.has(method)) || Date.now() - this.toldAt >= TELL) await this.report();
    return answer;
  }

  private toldAt = 0;

  /** Tells the common memory how much waits for a person here, if that is new. */
  private async report(): Promise<void> {
    if (this.place === null) return;
    this.toldAt = Date.now();
    const waiting = this.memory.toReport();
    if (waiting === null) return;
    try {
      await this.common().waitsIn(this.place.space, waiting);
      this.memory.setReported(waiting);
    } catch (e) {
      console.error("the common memory could not be told what waits", e);
    }
  }

  async waitsIn(space: string, waiting: number): Promise<void> {
    this.memory.waitsIn(space, waiting);
  }

  async countUse(space: string, run: string, reached: boolean, skills: string[]): Promise<void> {
    this.memory.countUse(space, run, reached, skills);
  }

  /** What a shard offers for a turn in another space. */
  async offer(input: ContextInput, query: number[] | null, reader?: string, place?: Place): Promise<Result<{ offer: Offer; notes: string[] }>> {
    if (place !== undefined) await this.fresh(place);
    const { near, notes } = await this.near(query, true, reader);
    return attempt(() => ({ offer: this.memory.offer(input, near, reader), notes }));
  }

  async skillFor(actor: string, id: string): Promise<Skill | null> {
    return this.memory.skillFor({ actor, id });
  }

  async skillsAs(q: SkillsQuery | undefined, reader?: string): Promise<Result<Skill[]>> {
    return attempt(() => this.memory.skillsOf(q, reader));
  }

  async usable(actor: string, but: string[]): Promise<Skill[]> {
    return this.memory.usable(actor, but);
  }

  spaces(q?: SpacesQuery) { return attempt(() => this.memory.spaces(q)); }

  /** Deletes all there is of a space. There is no way back. */
  async deleteSpace(input: { space: string }): Promise<Result<null>> {
    const checked = attempt(() => {
      const name = valid.space(valid.object(input, "what to delete").space);
      this.memory.deletingSpace(name);
      return name;
    });
    if (!checked.ok) return checked;
    if (this.ctx.id.name === undefined) throw new Error("this shard does not know its name");
    const space = this.shard(shardName({ tenant: this.ctx.id.name, space: checked.value }));
    await space.wipe();
    // What was under way there has nowhere to write to, and ends with it.
    await space.halt().catch(() => {});
    this.memory.forgetSpace(checked.value);
    return { ok: true, value: null };
  }

  async wipe(): Promise<void> {
    if (this.place === null && this.ctx.id.name?.includes("/") !== true) throw new Error("a common memory is not deleted so");
    await this.ctx.storage.deleteAlarm();
    await this.ctx.storage.deleteAll();
  }

  async halt(): Promise<void> {
    this.ctx.abort("the space was deleted");
  }

  /** Sees to it that what was written goes to the vector index. */
  private async indexed<T>(answer: Promise<T>): Promise<T> {
    const written = await answer;
    await this.schedule();
    return written;
  }

  private async embed(texts: string[]): Promise<number[][]> {
    const values = await within(INDEX_TIMEOUT, (signal) => this.embedder.embed(texts, signal));
    if (values.length !== texts.length || !values.every((v) => v.length > 0 && v.every(Number.isFinite))) throw new Error("the embedder did not answer with a vector for each text");
    return values;
  }

  /**
   * The vectors of a batch. If the embedder refuses it and is there, the batch
   * is halved until the text it does not take is found, and that is put off.
   * If it is not there, this throws, and all wait.
   */
  private async embedded(batch: { factId: string; text: string }[], putOff: Map<string, string>): Promise<{ id: string; values: number[] }[]> {
    try {
      const values = await this.embed(batch.map((b) => b.text));
      return batch.map((b, i) => ({ id: b.factId, values: values[i] }));
    } catch (e) {
      await this.embed(["a word"]);
      if (batch.length === 1) {
        const { factId, text } = batch[0];
        const error = e instanceof Error ? e.message : String(e);
        console.error(`"${factId}" could not be embedded`, e);
        this.memory.notEmbedded(factId, text, error);
        putOff.set(factId, error);
        return [];
      }
      const half = batch.length >> 1;
      return [...(await this.embedded(batch.slice(0, half), putOff)), ...(await this.embedded(batch.slice(half), putOff))];
    }
  }

  private indexing = false;
  private indexRetryAt = 0;

  /**
   * Embeds the facts that wait and sends them to the vector index, in
   * batches. A fact leaves the outbox when the index has it; sent twice, it
   * is the same vector under the same id. Returns the error, if it stopped on one.
   */
  private async indexPending(): Promise<{ indexed: number; error: string | null }> {
    if (this.indexing) return { indexed: 0, error: null };
    this.indexing = true;
    let indexed = 0;
    // Those the embedder did not take now, which wait behind the others for the next time.
    const putOff = new Map<string, string>();
    try {
      for (;;) {
        const batch = this.memory.pendingIndex(INDEX_BATCH).filter((b) => b.text === "" || !putOff.has(b.factId));
        if (batch.length === 0) break;
        const gone = batch.filter((b) => b.text === "");
        if (gone.length > 0) await within(INDEX_TIMEOUT, () => this.vectors.remove(gone.map((b) => b.factId)));
        this.memory.wasIndexed(gone);
        const texts = batch.filter((b) => b.text !== "");
        const items = texts.length === 0 ? [] : await this.embedded(texts, putOff);
        if (items.length > 0) await within(INDEX_TIMEOUT, () => this.vectors.upsert(items));
        const sent = new Set(items.map((i) => i.id));
        this.memory.wasIndexed(texts.filter((b) => sent.has(b.factId)));
        indexed += items.length;
      }
      const waits = this.memory.pendingIndex(1).length > 0;
      this.indexRetryAt = waits ? Date.now() + INDEX_RETRY : 0;
      return { indexed, error: waits ? [...putOff.values()][0] : null };
    } catch (e) {
      console.error("the vector index could not be fed", e);
      this.indexRetryAt = Date.now() + INDEX_RETRY;
      return { indexed, error: e instanceof Error ? e.message : String(e) };
    } finally {
      this.indexing = false;
    }
  }

  private running = false;

  /**
   * Runs the jobs due at `now`, each by the handler of its kind. One run at
   * a time: while a handler waits, other requests come in, and a second run
   * would take the same jobs.
   */
  async runJobs(now: number): Promise<void> {
    if (this.running) return;
    this.running = true;
    try {
      for (const job of this.memory.dueJobs(now)) await this.runJob(job, now);
    } finally {
      this.running = false;
      await this.schedule();
    }
  }

  private async runJob(job: Job, now: number): Promise<void> {
    try {
      try {
        if (!Object.hasOwn(this.handlers, job.kind)) {
          throw new Rejected("request", `no handler for a job of kind "${job.kind}"`);
        }
        const ops = await within(HANDLER_TIMEOUT, (signal) => this.handlers[job.kind](job, this.env, signal));
        this.memory.finishJob(job.id, ops ?? []);
      } catch (e) {
        // An event confirmed before the one it needs is refused now and may pass later.
        if (e instanceof Rejected && job.kind !== "check") this.memory.failJob(job.id, e.message);
        else this.memory.retryJob(job.id, e instanceof Error ? e.message : String(e), now);
      }
    } catch (e) {
      // The job is no longer pending, or the store failed: leave it, and go on with the others.
      console.error(`job "${job.id}" could not be settled`, e);
    }
  }

  /** Decides a claim by the check its event names. */
  private async check(job: Job, env: Env): Promise<Operation[]> {
    const claim = this.memory.claim((job.payload as { claim: string }).claim);
    const confirm = this.memory.events()[claim.predicate]?.confirm;
    // Decided meanwhile, or the event is no longer one to be checked.
    if (claim.state !== "pending" || typeof confirm !== "object") return [];
    if (!Object.hasOwn(this.checks, confirm.check)) throw new Rejected("request", `no check "${confirm.check}"`);
    const verdict = await this.checks[confirm.check](claim, env);
    return verdict === null ? [] : [{ op: verdict ? "confirm" : "reject", claim: claim.id }];
  }

  /** Tells the common memory how a run in this space did with its skills: as it is judged now, not as it was. */
  private async verdict(job: Job): Promise<void> {
    const { run } = job.payload as { run: string };
    const found = this.memory.verdictOf(run);
    if (this.place !== null && found !== null) await this.common().countUse(this.place.space, run, found.reached, found.skills);
  }

  head() { return attempt(() => this.memory.head()); }
  share(ops: Operation[], key?: string) { return this.indexed(this.keyed("share", ops, key, () => this.memory.share(ops))); }

  /** Does what `body` writes; with a key, once, and answers a second time as the first. */
  private async keyed<T>(method: Method, arg: unknown, key: string | undefined, body: () => T): Promise<Result<T>> {
    if (key === undefined) return attempt(body);
    const request = await digest(method, arg);
    const answer = attempt(() => this.memory.once(valid.key(key), request, () => attempt(body)));
    return answer.ok ? answer.value : answer;
  }

  defineOntology(def: OntologyDef, key?: string) {
    return this.keyed("defineOntology", def, key, () => this.memory.defineOntology(def));
  }
  definePolicy(policy: Policy, key?: string) {
    return this.keyed("definePolicy", policy, key, () => this.memory.definePolicy(policy));
  }
  async transact(ops: Operation[], key?: string) {
    const answer = await this.keyed("transact", ops, key, () => this.memory.transact(ops));
    await this.schedule();
    return answer;
  }
  async remember(facts: FactInput[], key?: string) {
    const answer = await this.keyed("remember", facts, key, () => this.memory.remember(facts));
    await this.schedule();
    return answer;
  }
  recall(query: Query) { return attempt(() => this.memory.recall(query)); }
  history(q: { subject: string; predicate: string; limit?: number }) { return attempt(() => this.memory.history(q)); }
  claims(q?: ClaimQuery) { return attempt(() => this.memory.claims(q)); }
  graph(input: GraphInput) { return attempt(() => this.memory.graph(input)); }
  resolve(input: ResolveInput) { return attempt(() => this.memory.resolve(input)); }
  checkAction(req: ActionRequest & { at?: number }) { return attempt(() => this.memory.checkAction(req)); }
  profile(input: ProfileInput) { return attempt(() => this.memory.profile(input)); }
  habits(input: HabitsInput) { return attempt(() => this.memory.habits(input)); }
  entity(id: string) { return attempt(() => this.memory.entity(id)); }
  async act(input: ActInput, key?: string) {
    const answer = await this.keyed("act", input, key, () => this.memory.act(input));
    await this.schedule();
    return answer;
  }
  async decide(input: DecideInput, key?: string) {
    const answer = await this.keyed("decide", input, key, () => this.memory.decide(input));
    await this.schedule();
    return answer;
  }
  async settle(input: SettleInput, key?: string) {
    const answer = await this.keyed("settle", input, key, () => this.memory.settle(input));
    await this.schedule();
    return answer;
  }
  addMessages(input: AddMessages, key?: string) { return this.indexed(this.keyed("addMessages", input, key, () => this.memory.addMessages(input))); }
  summarize(input: Summarize, key?: string) { return this.keyed("summarize", input, key, () => this.memory.summarize(input)); }
  toCompact(q?: ToCompact) { return attempt(() => this.memory.toCompact(q)); }
  toSummarize(input: ToSummarize) { return attempt(() => this.memory.toSummarize(input)); }
  session(q: SessionQuery) { return attempt(() => this.memory.session(q)); }
  sessions(q?: SessionsQuery) { return attempt(() => this.memory.sessions(q)); }
  startRun(input: StartRun, key?: string) { return this.indexed(this.keyed("startRun", input, key, () => this.memory.startRun(input))); }
  addStep(input: StepInput, key?: string) { return this.keyed("addStep", input, key, () => this.memory.addStep(input)); }
  endRun(input: EndRun, key?: string) { return this.keyed("endRun", input, key, () => this.memory.endRun(input)); }
  judgeRun(input: JudgeRun, key?: string) { return this.indexed(this.keyed("judgeRun", input, key, () => this.memory.judgeRun(input))); }
  proposeSkill(input: ProposeSkill, key?: string) { return this.indexed(this.keyed("proposeSkill", input, key, () => this.memory.proposeSkill(input))); }
  reviewSkill(input: ReviewSkill, key?: string) { return this.keyed("reviewSkill", input, key, () => this.memory.reviewSkill(input)); }
  /** In a space, one of its own if there is one, or of the common memory. */
  async useSkill(input: UseSkill, key?: string) {
    const checked = attempt(() => valid.useSkill(input));
    if (!checked.ok) return checked;
    // An id without "common/" is one of this space, and a name may be of either.
    const asked = commonId(input.id) ?? (isSkillId(input.id) ? null : input.id);
    const common = this.place !== null && asked !== null && this.memory.skillFor(input) === null ? await this.common().skillFor(input.actor, asked) : null;
    return this.keyed("useSkill", input, key, () => this.memory.takeSkill(input, common));
  }
  skills(q?: SkillsQuery) { return this.skillsFor(q); }
  private async skillsFor(q?: SkillsQuery, reader?: string): Promise<Result<Skill[]>> {
    const own = attempt(() => this.memory.skillsOf(q, reader));
    if (!own.ok) return own;
    let value = own.value;
    if (this.place !== null) {
      const common = await this.common().skillsAs(q, reader);
      if (!common.ok) return common;
      const shown = reader === undefined ? common.value : this.memory.notHidden(common.value, reader);
      value = [...value, ...shown.map(fromCommon)];
    }
    const limit = q?.limit ?? 100;
    if (reader !== undefined && q?.like !== undefined && q.name === undefined && q.state === undefined && value.length < limit) {
      let all = this.memory.usable(reader);
      if (this.place !== null && all.length <= OFFER_ALL) {
        const common = await this.common().usable(reader, all.map((k) => k.name));
        all = [...all, ...common.map(fromCommon)];
      }
      if (all.length <= OFFER_ALL) value = [...value, ...all.filter((k) => !value.some((v) => v.id === k.id))];
    }
    return { ok: true, value: value.slice(0, limit) };
  }
  patterns(input: PatternsInput) { return attempt(() => this.memory.patterns(input)); }
  duplicates(q: { type: string; limit?: number }) { return attempt(() => this.memory.duplicates(q)); }
  merge(input: MergeInput, key?: string) { return this.indexed(this.keyed("merge", input, key, () => this.memory.merge(input))); }
  erasure(input: ErasureInput) { return attempt(() => this.memory.erasure(input)); }
  erase(input: EraseInput) { return this.indexed(Promise.resolve(attempt(() => this.memory.erase(input)))); }
  erasures(q?: { subject?: string; limit?: number }) { return attempt(() => this.memory.erasures(q)); }
  run(q: RunQuery) { return attempt(() => this.memory.run(q)); }
  runs(q?: RunsQuery) { return attempt(() => this.memory.runs(q)); }
  troubles(q?: TroublesQuery) { return attempt(() => this.memory.troubles(q)); }
  inbox(q?: InboxQuery) { return attempt(() => this.memory.inbox(q)); }
  approvals() { return attempt(() => this.memory.approvals()); }
  revokeApproval(input: { actor: string; id: string }) { return attempt(() => this.memory.revokeApproval(input)); }

  /**
   * The context for a query. The vector index is asked here, outside the
   * transaction; if it fails, the context is compiled from the keyword
   * index alone, and says so.
   */
  compile(input: CompileInput): Promise<Result<Context>> {
    return this.compiled(input);
  }

  private async compiled(input: CompileInput, reader?: string): Promise<Result<Context>> {
    const checked = attempt(() => valid.compileInput(input));
    if (!checked.ok) return checked;
    const notes: string[] = [];
    let hits: string[] = [];
    if ((input.sources ?? ["vector"]).includes("vector")) {
      try {
        const [query] = await this.embed([input.query]);
        // The index does not know what the reader may see, so more is asked, for some of it to be theirs.
        hits = await within(INDEX_TIMEOUT, () => this.vectors.query(query, reader === undefined ? reach(input) * 3 : 1000, "f"));
        if (reader !== undefined) notes.push(...this.cutShort("facts", hits));
      } catch (e) {
        notes.push(`vector search failed: ${e instanceof Error ? e.message : String(e)}`);
      }
      if (this.memory.pendingIndex(1).length > 0) {
        notes.push("some facts are not yet in the vector index; they are found by keyword only");
      }
    }
    const answer = attempt(() => this.memoryOf(reader).compile(input, hits));
    if (answer.ok) answer.value.notes.push(...notes);
    return answer;
  }

  /** What is found is looked through for what one may see, and the index may not have looked far enough for that. */
  private cutShort(what: string, hits: string[]): string[] {
    const { most } = this.vectors;
    return most === undefined || hits.length < most ? [] : [`vector search looked at the nearest ${most} ${what} of all, and some that may be seen here may be further off`];
  }

  /** All the layers of the memory for one turn of an agent, each within its share of a budget. */
  context(input: ContextInput): Promise<Result<TurnContext>> {
    return this.contextFor(input);
  }

  private async contextFor(input: ContextInput, reader?: string): Promise<Result<TurnContext>> {
    const checked = attempt(() => valid.contextInput(input, LAYERS));
    if (!checked.ok) return checked;
    if (input.also !== undefined && this.place === null) return attempt(() => { throw new Rejected("request", "also is asked of a space"); });
    const notes: string[] = [];
    let query: number[] | null = null;
    try {
      [query] = await this.embed([input.query]);
    } catch (e) {
      notes.push(`vector search failed: ${e instanceof Error ? e.message : String(e)}`);
    }
    const others = this.place === null ? [] : [COMMON, ...new Set(input.also)].filter((space) => space !== this.place!.space);
    const [own, ...offers] = await Promise.all([this.near(query, false, reader), ...others.map((space) => this.offered(space, input, query, reader))]);
    notes.push(...own.notes, ...offers.flatMap((o) => o.notes));
    const answer = attempt(() => this.memory.turnContext(input, own.near, reader, offers.map((o) => o.offer)));
    if (answer.ok) answer.value.notes.push(...notes);
    return answer;
  }

  /** All that was said of something, by date. Each wording is searched for by itself; if the vector index fails, by words alone, and it says so. */
  async mentions(input: MentionsInput): Promise<Result<Mentions>> {
    const checked = attempt(() => valid.mentionsInput(input));
    if (!checked.ok) return checked;
    let near: string[][] = [];
    const notes: string[] = [];
    try {
      const wordings = await this.embed(input.about);
      near = await within(INDEX_TIMEOUT, () => Promise.all(wordings.map((w) => this.vectors.query(w, 1000, "m"))));
      notes.push(...new Set(near.flatMap((ids) => this.cutShort("messages", ids))));
    } catch (e) {
      notes.push(`vector search failed: ${e instanceof Error ? e.message : String(e)}`);
    }
    return attempt(() => ({ ...this.memory.mentions(input, near), notes }));
  }

  /** What another memory of the tenant has for the turn. That it does not answer is said, and does not stop the turn. */
  private async offered(space: string, input: ContextInput, query: number[] | null, reader?: string): Promise<{ offer: Offer; notes: string[] }> {
    const { tenant } = this.place!;
    // A run of this space is not one of that.
    const { run: _, ...asked } = input;
    let error: string;
    try {
      const answer = (await (space === COMMON
        ? this.common().offer(asked, query, reader)
        : this.shard(shardName({ tenant, space })).offer(asked, query, reader, { tenant, space }))) as Result<{ offer: Offer; notes: string[] }>;
      // The skills of another space are for that space.
      if (answer.ok) {
        const { offer, notes } = answer.value;
        return { offer: from(space, space === COMMON ? offer : { ...offer, skills: [] }), notes: notes.map((n) => `"${space}": ${n}`) };
      }
      error = answer.error;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
    return { offer: { facts: [], skills: [], runs: [] }, notes: [`"${space}" did not answer: ${error}`] };
  }

  /** What the vector index has near a query. Messages and facts are looked through for what the actor may see. Of skills and runs few are shown. */
  private async near(query: number[] | null, forOther: boolean, reader?: string): Promise<{ near: Near; notes: string[] }> {
    const none: Near = { m: [], f: [], k: [], r: [] };
    if (query === null) return { near: none, notes: [] };
    try {
      const [m, f, k, r] = await within(INDEX_TIMEOUT, () => Promise.all([
        forOther ? [] : this.vectors.query(query, 1000, "m"), this.vectors.query(query, 1000, "f"), this.vectors.query(query, 20, "k"), this.vectors.query(query, 50, "r"),
      ]));
      return { near: { m, f, k, r }, notes: [...this.cutShort("messages", m), ...(reader === undefined ? [] : this.cutShort("facts", f))] };
    } catch (e) {
      return { near: none, notes: [`vector search failed: ${e instanceof Error ? e.message : String(e)}`] };
    }
  }

  /**
   * Reads messages with the model and claims the events they tell, each as an
   * action of its own on behalf of the actor, under the gate. The model is not
   * asked if the actor may not extract. With a key: while the first request
   * reads, the same request waits for its answer. If nothing was read, nothing
   * is kept, and the same key tries again.
   */
  extract(input: ExtractInput, key?: string): Promise<Result<Extracted>> {
    return this.extractOnce(input, key);
  }

  /** The names in the messages are looked up among what the reader may see. */
  private async extractOnce(input: ExtractInput, key?: string, reader?: string): Promise<Result<Extracted>> {
    if (key === undefined) return this.read(input, key, reader);
    const request = await digest("extract", { input, reader });
    const kept = attempt(() => this.memory.kept<Result<Extracted>>(valid.key(key), request));
    if (!kept.ok) return kept;
    if (kept.value !== undefined) return kept.value;
    const first = this.reading.get(key);
    if (first !== undefined) return first.request === request ? first.answer : attempt(() => { throw otherRequest(); });
    const answer = this.read(input, key, reader).finally(() => this.reading.delete(key));
    this.reading.set(key, { request, answer });
    return answer;
  }

  /** The requests with a key that a model is reading for. */
  private reading = new Map<string, { request: string; answer: Promise<Result<Extracted>> }>();

  private async read(input: ExtractInput, key?: string, reader?: string): Promise<Result<Extracted>> {
    const allowed = attempt(() => {
      valid.extractInput(input);
      return this.memory.checkAction({ actor: input.actor, action: "extract" });
    });
    if (!allowed.ok) return allowed;
    const result: Extracted = { claimIds: [], unclear: [], refused: [], error: null, tokens: { input: 0, output: 0 } };
    if (allowed.value.decision !== "allow") return { ok: true, value: { ...result, error: allowed.value.reason } };
    const model = this.reader;
    if (model === null) return { ok: true, value: { ...result, error: "no model is set to read with" } };

    const lexicon = this.memory.lexicon();
    let read: ReturnType<typeof toClaims>;
    try {
      const { text, ...tokens } = await within(READ_TIMEOUT, (signal) => model(readRequest(lexicon, input.messages), signal));
      result.tokens = tokens;
      read = toClaims(lexicon, this.memory.sentBy(input.messages), text, (r, byId) => this.memoryOf(reader).resolve(r, byId));
    } catch (e) {
      return { ok: true, value: { ...result, error: `the messages were not read: ${e instanceof Error ? e.message : String(e)}` } };
    }
    const answer = await this.keyed("extract", { input, reader }, key, () => {
      for (const { message, event, claim, fields } of read) {
        if (Object.keys(fields).length > 0) {
          const id = attempt(() => this.memory.keepUnclear(input.actor, message, claim, fields));
          if (id.ok) result.unclear.push({ id: id.value, message, event, claim, fields });
          else result.refused.push({ message, event, reason: id.error });
          continue;
        }
        const done = attempt(() => this.memory.claimRead(input.actor, message, claim));
        if (done.ok && done.value.outcome === "allowed") result.claimIds.push(...done.value.claimIds);
        else result.refused.push({ message, event, reason: done.ok ? (done.value.error ?? done.value.reason) : done.error });
      }
      return result;
    });
    await this.schedule();
    return answer;
  }

  /** Sends what waits to the vector index now, and says what is left. */
  async flushIndex(): Promise<Result<{ indexed: number; pending: number; leftOut: number; error: string | null }>> {
    const { indexed, error } = await this.indexPending();
    await this.schedule();
    return { ok: true, value: { indexed, error, pending: this.memory.pendingCount(), leftOut: this.memory.leftOut() } };
  }

  async createToken(input: TokenInput): Promise<Result<{ id: string; token: string }>> {
    const checked = attempt(() => valid.tokenInput(input, GRANTABLE));
    if (!checked.ok) return checked;
    let made: { id: string; token: string };
    try {
      made = await issue(this.env.TOKEN_SECRET, this.ctx.id.toString());
    } catch (e) {
      if (e instanceof Rejected) return { ok: false, code: e.code, error: e.message };
      throw e;
    }
    this.memory.saveToken(made.id, input, input.methods ?? GRANTABLE.filter((m) => !PAST_GATE.has(m) && !DECIDES.has(m)));
    return { ok: true, value: made };
  }
  tokens() { return attempt(() => this.memory.tokens()); }
  revokeToken(id: string) { return attempt(() => this.memory.revokeToken(id)); }

  /** A call by the bearer of a token whose signature was found good: does it what the token allows, as its actor. */
  async asToken(id: string, method: Method | "desk", arg: unknown, key?: string, actor?: string): Promise<Answer> {
    const token = this.memory.liveToken(id);
    if (token === null) return { ok: false, status: 401, error: "not authorized" };
    if (!opens(token.spaces, COMMON)) return forbidden("the token opens spaces, and not the common memory");
    return this.byToken(token, method, arg, key, actor);
  }

  private async byToken(token: TokenInfo, method: Method | "desk", arg: unknown, key?: string, actor?: string): Promise<Answer> {
    if (method !== "desk" && !token.methods.includes(method)) return forbidden(`the token does not open "${method}"`);
    if (token.actor !== "*" && actor !== undefined && actor !== token.actor) return forbidden(`the token acts for "${token.actor}" only`);
    const also = method === "context" ? (arg as { also?: unknown } | null | undefined)?.also : undefined;
    const closed = Array.isArray(also) ? also.find((space) => !opens(token.spaces, String(space))) : undefined;
    if (closed !== undefined) return forbidden(`the token does not open the space "${closed}"`);
    const who = token.actor === "*" ? actor : token.actor;
    if (method === "desk") {
      if (who === undefined) return forbidden("a model is not to say for whom it asks: take a token of one actor, or say it in X-Actor");
      return attempt((): Desk => ({ methods: token.methods, words: arg === true ? this.memory.words() : null }));
    }
    if (who === undefined) {
      if (token.reads === "granted") return forbidden("say for whom, in X-Actor: the token reads what an actor may read");
      return this.call(method, arg, key);
    }
    return this.as(who, method, arg, key, actor === undefined && token.reads === "all");
  }

  private call(method: Method, arg: unknown, key?: string): Promise<Answer> {
    return (this as unknown as Record<Method, (arg: unknown, key?: string) => Promise<Answer>>)[method](arg, key);
  }

  private memoryOf(reader: string | undefined): Memory {
    return reader === undefined ? this.memory : this.memory.seenBy(reader);
  }

  /** A call on behalf of an actor: it acts as that actor, and reads what the policies let that actor read, or all. */
  async as(actor: string, method: Method, arg: unknown, key?: string, readsAll = false): Promise<Answer> {
    if (ACTS.has(method) && arg !== null && typeof arg === "object") {
      const said = (arg as { actor?: unknown }).actor;
      if (said !== undefined && said !== actor) return forbidden(`this is done for "${actor}" only`);
      arg = { ...arg, actor };
    }
    if (method === "merge" && !readsAll) {
      const answer = await this.call(method, arg, key);
      return answer.ok ? { ok: true, value: this.memory.shownTo(actor, (arg as MergeInput).into, answer.value as ReturnType<Memory["merge"]>) } : answer;
    }
    if (readsAll || method === "act" || method === "checkAction" || method === "head" || PAST_GATE.has(method) || DECIDES.has(method) || TRACES.has(method)) return this.call(method, arg, key);
    if (method === "compile") return this.compiled(arg as CompileInput, actor);
    if (method === "extract") return this.extractOnce(arg as ExtractInput, key, actor);
    if (method === "inbox") return attempt(() => this.memory.inboxOf(arg as InboxQuery | undefined, actor));
    if (method === "run") return attempt(() => this.memory.runOf(arg as RunQuery, actor));
    if (method === "runs") return attempt(() => this.memory.runsOf(arg as RunsQuery | undefined, actor));
    if (method === "troubles") return attempt(() => this.memory.troublesOf(arg as TroublesQuery | undefined, actor));
    if (method === "context") return this.contextFor(arg as ContextInput, actor);
    // It looks only through the sessions of the actor.
    if (method === "mentions") return this.mentions(arg as MentionsInput);
    if (method === "session") return attempt(() => this.memory.sessionOf(arg as SessionQuery, actor));
    if (method === "sessions") return attempt(() => this.memory.sessionsOf(arg as SessionsQuery | undefined, actor));
    if (method === "toCompact") return attempt(() => this.memory.toCompactOf(arg as ToCompact | undefined, actor));
    if (method === "skills") return this.skillsFor(arg as SkillsQuery | undefined, actor);
    if (method === "erasures") return attempt(() => this.memory.erasuresOf(arg as { subject?: string; limit?: number } | undefined, actor));
    if (method === "approvals") return attempt(() => this.memory.approvalsOf(actor));
    // A method that is not known to keep to what the actor may read is not opened.
    if (!READS.has(method)) return forbidden(`"${method}" is not done for an actor`);
    return attempt(() => (this.memory.seenBy(actor) as unknown as Record<Method, (arg: unknown) => unknown>)[method](arg));
  }

  explain(actionId: string) { return attempt(() => this.memory.explain(actionId)); }
  jobs(q?: { state?: JobState; limit?: number }) { return attempt(() => this.memory.jobs(q)); }
}

const EXPOSED = new Set<string>(METHODS);

async function sameToken(given: string, expected: string | undefined): Promise<boolean> {
  if (expected === undefined || expected === "") return false;
  const digest = (s: string) => crypto.subtle.digest("SHA-256", new TextEncoder().encode(s));
  return crypto.subtle.timingSafeEqual(await digest(given), await digest(expected));
}

// From outside: POST /t/<tenant>/<method> for the common memory of a tenant, and
// /t/<tenant>/s/<space>/<method> for a space, the body the argument as JSON, and
// in `Authorization: Bearer` the admin token, which opens every tenant and is
// for whoever runs the platform, or a token of the tenant: see tokens.ts. A
// Worker bound to the shard calls it without one, and may do all.
export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const match = /^\/t\/([^/]+)(?:\/s\/([^/]+))?\/([^/]+)$/.exec(new URL(request.url).pathname);
    if (match === null || (match[3] !== "mcp" && !EXPOSED.has(match[3]))) return Response.json({ error: "not found" }, { status: 404 });
    if (request.method !== "POST") return Response.json({ error: "use POST" }, { status: 405 });
    const [, tenant, named, name] = match;
    // Tokens are of the tenant, and so are signed over its common memory.
    const shardId = env.SHARD.idFromName(tenant);
    const given = /^Bearer (.+)$/.exec(request.headers.get("Authorization") ?? "")?.[1] ?? "";
    const admin = await sameToken(given, env.ADMIN_TOKEN);
    const token = admin ? null : await verify(env.TOKEN_SECRET, shardId.toString(), given);
    if (!admin && token === null) return Response.json({ error: "not authorized" }, { status: 401, headers: { "WWW-Authenticate": "Bearer" } });
    if (admin && name === "mcp") return Response.json({ error: "MCP takes the token of an agent, not the admin token" }, { status: 403 });

    let arg: unknown;
    try {
      const body = await request.text();
      arg = body === "" ? undefined : JSON.parse(body);
    } catch {
      return Response.json({ error: "the body is not JSON" }, { status: 400 });
    }

    // Asked again with the same key, a write is not done again: see Memory.once. A read just runs again.
    // A client of MCP sends the same headers with each request, so there a key would have the first write answer for all.
    const key = name === "mcp" ? undefined : (request.headers.get("Idempotency-Key") ?? undefined);
    // For whom it is asked. Percent-encoded, as an id may have letters a header does not take.
    let actor: string | undefined;
    try {
      actor = decodeURIComponent(request.headers.get("X-Actor") ?? "") || undefined;
    } catch {
      return Response.json({ error: "X-Actor is not percent-encoded" }, { status: 400 });
    }
    let space: string | undefined;
    try {
      space = named && valid.space(decodeURIComponent(named));
    } catch {
      return Response.json({ error: "this is no name of a space" }, { status: 400 });
    }
    const shard = env.SHARD.get(space === undefined ? shardId : env.SHARD.idFromName(shardName({ tenant, space })));
    const methods = shard as unknown as Record<Method, (arg: unknown, key?: string) => Promise<Answer>> & Pick<Shard, "as" | "asToken" | "enter">;
    const ask = async (method: Method | "desk", arg: unknown): Promise<Answer> => {
      try {
        if (space !== undefined) return await methods.enter({ tenant, space }, { ...(token !== null && { token }), ...(actor !== undefined && { actor }) }, method, arg, key);
        if (token !== null) return await methods.asToken(token, method, arg, key, actor);
        if (actor !== undefined) return await methods.as(actor, method as Method, arg, key);
        return await methods[method as Method](arg, key);
      } catch (e) {
        // A store that this version cannot open is left as it is, and says why.
        if (e instanceof Error && e.message.includes(UNFIT)) return { ok: false, status: 503, error: e.message };
        throw e;
      }
    };
    if (name === "mcp") return mcp(request, arg, ask);
    const answer = await ask(name as Method, arg);
    if (answer.ok) return Response.json({ result: answer.value ?? null });
    if ("status" in answer) return Response.json({ error: answer.error }, { status: answer.status });
    return Response.json({ error: answer.error, code: answer.code }, { status: 422 });
  },
} satisfies ExportedHandler<Env>;
