import type { ExtractInput, Extracted } from "./extract";
import type { Answer, Shard } from "./index";
import type { ContextInput, TurnContext } from "./layers";
import type { Memory } from "./memory";
import type { CompileInput, Context } from "./search";
import type { Mentions, MentionsInput } from "./sessions";
import { shardName, type Place } from "./spaces";
import { Rejected } from "./sql";
import type { TokenInput } from "./tokens";

export const METHODS = [
  "head", "defineOntology", "definePolicy", "transact", "remember", "recall",
  "history", "claims", "resolve", "graph", "entity", "profile", "habits", "checkAction", "act", "explain", "jobs", "compile", "extract", "flushIndex",
  "inbox", "decide", "settle", "approvals", "revokeApproval",
  "startRun", "addStep", "endRun", "judgeRun", "run", "runs", "troubles",
  "proposeSkill", "reviewSkill", "useSkill", "skills",
  "addMessages", "toCompact", "toSummarize", "summarize", "session", "sessions", "mentions", "context",
  "share", "spaces", "deleteSpace", "duplicates", "patterns", "merge", "erasure", "erase", "erasures",
  "createToken", "tokens", "revokeToken",
] as const;
export type Method = (typeof METHODS)[number];
/** The methods that write, and take a key with which they may be asked again: done once, and answered as the first time. */
type Keyed = "defineOntology" | "definePolicy" | "transact" | "remember" | "act" | "decide" | "settle" | "startRun" | "addStep" | "endRun" | "judgeRun" | "proposeSkill" | "reviewSkill" | "useSkill" | "addMessages" | "summarize" | "share" | "merge";

/** The memory, as a caller in another Worker sees it. */
export type MemoryClient = {
  [M in Keyed]: (input: Parameters<Memory[M]>[0], key?: string) => Promise<ReturnType<Memory[M]>>;
} & {
  [M in Exclude<Method, Keyed | "compile" | "context" | "mentions" | "extract" | "flushIndex" | "createToken" | "deleteSpace">]: (...args: Parameters<Memory[M]>) => Promise<ReturnType<Memory[M]>>;
} & {
  /** The context for a query: the facts worth giving a model, within a budget. */
  compile(input: CompileInput): Promise<Context>;
  /** All the layers of the memory for one turn of an agent, each within its share of a budget. */
  context(input: ContextInput): Promise<TurnContext>;
  /** All that was said of something, by date, to be counted or put in order. */
  mentions(input: MentionsInput): Promise<Mentions>;
  /** Reads messages with a model, and claims the events they tell. */
  extract(input: ExtractInput, key?: string): Promise<Extracted>;
  /** A token for this tenant. It is shown once, and not kept. */
  createToken(input: TokenInput): Promise<{ id: string; token: string }>;
  /** Deletes all there is of a space. There is no way back. */
  deleteSpace(input: { space: string }): Promise<null>;
  /** Sends what waits to the vector index now, and says what is left. */
  flushIndex(): Promise<{ indexed: number; pending: number; leftOut: number; error: string | null }>;
};

/**
 * Wraps the stub of a shard: an answer is returned as it is, and a request
 * the shard rejected is thrown here, on the caller's side, as `Rejected`.
 * With an actor, all is done for that actor: it acts as them, and reads what
 * the policies let them read.
 */
export function client(stub: DurableObjectStub<Shard>, actor?: string): MemoryClient {
  const methods = stub as unknown as Record<string, (...args: unknown[]) => Promise<Answer>>;
  return calling((method, args) => (actor === undefined ? methods[method](...args) : methods.as(actor, method, ...args)));
}

/**
 * The memory of a space, as of a user or a project. `shards` is the namespace
 * the shards are bound to. The space is made when it is first asked.
 */
export function spaceClient(shards: DurableObjectNamespace<Shard>, place: Place, actor?: string): MemoryClient {
  const stub = shards.get(shards.idFromName(shardName(place)));
  return calling((method, [arg, key]) => stub.enter(place, actor === undefined ? {} : { actor }, method, arg, key as string | undefined));
}

function calling(ask: (method: Method, args: unknown[]) => Promise<Answer>): MemoryClient {
  const call = (method: Method) => async (...args: unknown[]) => {
    const answer = await ask(method, args);
    if (answer.ok) return answer.value;
    if ("status" in answer) throw new Rejected("request", answer.error);
    throw new Rejected(answer.code, answer.error.slice(answer.code.length + 2));
  };
  return Object.fromEntries(METHODS.map((m) => [m, call(m)])) as MemoryClient;
}
