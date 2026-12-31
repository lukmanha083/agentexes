import { matching, toIndex } from "./search";
import { canonical, Rejected, type Sql } from "./sql";

// The trace of an agent at work: a run has a goal, and a step for each tool
// it used. It is a log beside the facts, never searched with them. What the
// agent says came of a run and whether it was so are kept apart: that is for
// another to judge.

/** How a run ended, as its agent says. */
export const RESULTS = ["reached", "failed", "stopped"] as const;
export type RunResult = (typeof RESULTS)[number];

export interface StartRun {
  actor: string;
  /** What is to be achieved, in words. */
  goal: string;
  /** The run this one is a part of, as when an agent hands work to another. */
  parent?: string;
}

export interface StepInput {
  actor: string;
  run: string;
  /** The tool that was used. */
  tool: string;
  input?: unknown;
  output?: unknown;
  /** What went wrong. A step that has it failed. */
  error?: string;
  /** How long it took. */
  ms?: number;
  tokens?: { input: number; output: number };
  /** What it cost, in a currency of your choice. */
  cost?: number;
  /** The id of the action by which the gate allowed it. */
  action?: string;
  /** Where the whole output is, if it is kept elsewhere. */
  ref?: string;
}

export interface EndRun {
  actor: string;
  run: string;
  result: RunResult;
  reason?: string;
}

export interface JudgeRun {
  /** Who judges: a person, or a program that checked. Never the agent of the run. */
  actor: string;
  run: string;
  reached: boolean;
  reason?: string;
}

export interface Run {
  id: string;
  actor: string;
  goal: string;
  parent: string | null;
  startedAt: number;
  /** When it last did anything. A run that is long quiet and has no result was lost. */
  lastAt: number;
  endedAt: number | null;
  /** What the agent says came of it. Null: it runs. */
  result: RunResult | null;
  reason: string | null;
  /** What another found. */
  verdict: { reached: boolean; by: string; reason: string | null; at: number } | null;
  steps: number;
  errors: number;
  ms: number;
  tokens: { input: number; output: number };
  cost: number;
}

export interface Step {
  n: number;
  at: number;
  tool: string;
  /** As JSON, or the text itself; cut in the middle if it was long. */
  input: string | null;
  output: string | null;
  error: string | null;
  ms: number | null;
  tokens: { input: number; output: number } | null;
  cost: number | null;
  action: string | null;
  ref: string | null;
}

export interface Added {
  n: number;
  /** The steps of this run that did the very same before, if any: how many, and what came of the last. */
  before: { times: number; last: number; error: string | null } | null;
  /** Of a step that failed: how its tool failed in this way before. Null: not in what was looked through, the 20 latest runs of its actor and of those some 2000 steps and 500 failed steps. */
  seen?: Pick<Trouble, "times" | "runs" | "last" | "then"> | null;
}

export interface TroublesQuery {
  /** Those of the runs of this actor only. */
  actor?: string;
  /** Those of this tool only. */
  tool?: string;
  /** Default: 20. */
  limit?: number;
}

/** One way in which a tool failed, in some steps. */
export interface Trouble {
  tool: string;
  /** The error as it was last written, its start. */
  error: string;
  /** In how many steps, and in how many runs. */
  times: number;
  runs: number;
  firstAt: number;
  lastAt: number;
  /** The step it was last in. */
  last: { run: string; n: number };
  /** The next step of that run by which the tool worked, if one of the 20 after it did, and what it was given. `input` is null if it was given nothing, or more than 400 letters: read the step then. */
  then: { n: number; input: string | null } | null;
}

export interface Troubles {
  /** The most frequent first, and of those that are as frequent the latest. */
  troubles: Trouble[];
  /** How many runs with a failed step were looked through: those among the latest 1000 runs, up to 20,000 steps and 5000 failed steps in all. */
  looked: number;
  /** There were more runs, or more steps in them, than are looked through. */
  more: boolean;
}

export interface RunsQuery {
  actor?: string;
  /** The runs that are part of this one. */
  parent?: string;
  /** `running`: those that have not ended. */
  result?: RunResult | "running";
  /** Whether another found the goal reached; null for those nobody judged. */
  reached?: boolean | null;
  /** Words of a goal: runs with a goal like it, the likest first. Without it, the latest first. */
  like?: string;
  limit?: number;
}

export interface RunQuery {
  id: string;
  /** The steps after this one only. */
  after?: number;
  limit?: number;
}

/** A run that goes on for ever is not to fill the store. */
const MAX_STEPS = 10_000;
/** How much of an input or output is kept: its start, and its end, where errors stand. */
const HEAD = 2500;
const TAIL = 1500;

const REMOVED = "[removed]";
const NAMES = "pass(?:word|wd|phrase)?|secret|token|api[-_]?key|access[-_]?key|private[-_]?key|authorization|cookie|credentials?";
const SECRET_NAME = new RegExp(`(?:^|[-_])(?:${NAMES})$|(?:Password|Secret|Token|ApiKey|AccessKey|PrivateKey)$`, "i");
/** A field of such a name in a text, up to its value. */
const NAMED = `(?:\\b|_)(?:${NAMES})\\\\?["']?\\s*[:=]\\s*\\\\?["']?`;
const VALUE = `[^\\s"'\\\\,;&}]+`;
const SECRETS: [RegExp, string][] = [
  [/-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)/g, REMOVED],
  [/\b(?:sk|pk|rk)[-_][\w-]{16,}|\bgh[a-z]_\w{20,}|\bgithub_pat_\w{20,}|\bxox[a-z]-[\w-]{10,}|\bA(?:KIA|SIA)[A-Z0-9]{16}\b|\bAIza[\w-]{30,}|\btdb_[0-9a-f]+_[0-9a-f]+/g, REMOVED],
  [/\beyJ[\w-]{8,}\.[\w-]+\.[\w-]*/g, REMOVED],
  [new RegExp(`(${NAMED}(?:Bearer|Basic)\\s+)${VALUE}`, "gi"), `$1${REMOVED}`],
  [/\b(Bearer)\s+[\w.~+/=-]{8,}/gi, `$1 ${REMOVED}`],
  [/(\/\/[^\s:/@]+:)[^\s/@]+@/g, `$1${REMOVED}@`],
  [new RegExp(`(${NAMED})(?!\\[removed\\]|Bearer |Basic )${VALUE}`, "gi"), `$1${REMOVED}`],
];

/** Whether it is `user:password` in base64, or the start of that. "Basic" is also a common word, and what follows it mostly another. */
function isLogin(word: string): boolean {
  const code = word.replace(/-/g, "+").replace(/_/g, "/");
  // One letter over says nothing, and cannot be read.
  const login = atob(code.length % 4 === 1 ? code.slice(0, -1) : code);
  return login.includes(":") && !/[\x00-\x1f\x7f]/.test(login);
}

/** Takes out what looks like a password or a key, as nothing written here is ever deleted. It knows the common forms, not all. */
export function withoutSecrets(text: string): string {
  const rest = SECRETS.reduce((t, [pattern, put]) => t.replace(pattern, put), text);
  return rest.replace(/\b(Basic\s+)([\w+/-]{8,})=*/gi, (all, basic, word) => (isLogin(word) ? `${basic}${REMOVED}` : all));
}

function clean(v: unknown): unknown {
  if (typeof v === "string") return withoutSecrets(v);
  if (Array.isArray(v)) return v.map(clean);
  if (v === null || typeof v !== "object") return v;
  return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, x !== null && typeof x !== "boolean" && SECRET_NAME.test(k) ? REMOVED : clean(x)]));
}

function cut(text: string | null): string | null {
  if (text === null || text.length <= HEAD + TAIL) return text;
  return `${text.slice(0, HEAD)}\n[${text.length - HEAD - TAIL} characters left out]\n${text.slice(-TAIL)}`;
}

const asText = (v: unknown): string | null => {
  if (v === undefined || v === null) return null;
  const c = clean(v);
  return typeof c === "string" ? c : canonical(c)!;
};

const said = (text: string | undefined) => (text === undefined ? null : withoutSecrets(text));

interface RunRow {
  row: number;
  actor: string;
  goal: string;
  parent: number | null;
  started_at: number;
  last_at: number;
  ended_at: number | null;
  result: RunResult | null;
  reason: string | null;
  reached: number | null;
  judged_by: string | null;
  judged_reason: string | null;
  judged_at: number | null;
  steps: number;
  errors: number;
  ms: number;
  tokens_in: number;
  tokens_out: number;
  cost: number;
}

const idOf = (row: number) => `r${row}`;
export const rowOf = (id: string) => (/^r[1-9]\d{0,14}$/.test(id) ? Number(id.slice(1)) : 0);

const toRun = (r: RunRow): Run => ({
  id: idOf(r.row),
  actor: r.actor,
  goal: r.goal,
  parent: r.parent === null ? null : idOf(r.parent),
  startedAt: r.started_at,
  lastAt: r.last_at,
  endedAt: r.ended_at,
  result: r.result,
  reason: r.reason,
  verdict: r.reached === null ? null : { reached: r.reached === 1, by: r.judged_by!, reason: r.judged_reason, at: r.judged_at! },
  steps: r.steps,
  errors: r.errors,
  ms: r.ms,
  tokens: { input: r.tokens_in, output: r.tokens_out },
  cost: r.cost,
});

/** The runs an actor may see: its own, and those that are part of them. */
const OWN = `row IN (WITH RECURSIVE own (row) AS (
  SELECT row FROM runs WHERE actor = ? UNION SELECT c.row FROM runs c JOIN own ON c.parent = own.row) SELECT row FROM own)`;

export function getRun(sql: Sql, id: string, reader?: string): Run | null {
  const row = sql.all<RunRow>(`SELECT * FROM runs WHERE row = ?${reader === undefined ? "" : ` AND ${OWN}`}`, rowOf(id), ...(reader === undefined ? [] : [reader]))[0];
  return row === undefined ? null : toRun(row);
}

/** A run its actor may write to. Of another's it is not said that it is there. */
export function openRun(sql: Sql, id: string, actor: string): Run {
  const run = getRun(sql, id);
  if (run === null || run.actor !== actor) throw new Rejected("request", `"${actor}" has no run "${id}"`);
  if (run.result !== null) throw new Rejected("request", `the run "${id}" has ended`);
  return run;
}

export function startRun(sql: Sql, r: StartRun, now: number): { id: string } {
  if (r.parent !== undefined && getRun(sql, r.parent) === null) throw new Rejected("request", `no run "${r.parent}"`);
  const goal = withoutSecrets(r.goal);
  const row = sql.all<{ row: number }>(
    "INSERT INTO runs (actor, goal, parent, started_at, last_at) VALUES (?, ?, ?, ?, ?) RETURNING row",
    r.actor, goal, r.parent === undefined ? null : rowOf(r.parent), now, now,
  )[0].row;
  sql.run("INSERT INTO run_text (rowid, text) VALUES (?, ?)", row, goal);
  toIndex(sql, idOf(row), goal);
  return { id: idOf(row) };
}

export function addStep(sql: Sql, s: StepInput, now: number): Added {
  const run = openRun(sql, s.run, s.actor);
  if (run.steps >= MAX_STEPS) throw new Rejected("request", `a run has ${MAX_STEPS} steps at most`);
  if (s.action !== undefined && sql.all("SELECT 1 FROM actions WHERE id = ? AND actor = ?", s.action, s.actor).length === 0) {
    throw new Rejected("request", `"${s.actor}" has no action "${s.action}"`);
  }
  const row = rowOf(run.id);
  const n = run.steps + 1;
  const input = asText(s.input);
  // Two long inputs may differ in what is left out, so only one kept whole is compared.
  const before = input === cut(input)
    ? sql.all<{ n: number; error: string | null }>("SELECT n, error FROM steps WHERE run = ? AND tool = ? AND input IS ? ORDER BY n DESC", row, s.tool, input)
    : [];
  const error = cut(said(s.error));
  const seen = error === null ? undefined : seenBefore(sql, s.actor, s.tool, error);
  sql.run(
    `INSERT INTO steps (run, n, at, tool, input, output, error, ms, tokens_in, tokens_out, cost, action_id, ref)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
    row, n, now, s.tool, cut(input), cut(asText(s.output)), error,
    s.ms ?? null, s.tokens?.input ?? null, s.tokens?.output ?? null, s.cost ?? null, s.action ?? null, said(s.ref),
  );
  sql.run(
    `UPDATE runs SET last_at = ?, steps = ?, errors = errors + ?, ms = ms + ?, tokens_in = tokens_in + ?, tokens_out = tokens_out + ?, cost = cost + ?
     WHERE row = ?`,
    now, n, s.error === undefined ? 0 : 1, s.ms ?? 0, s.tokens?.input ?? 0, s.tokens?.output ?? 0, s.cost ?? 0, row,
  );
  return { n, before: before.length === 0 ? null : { times: before.length, last: before[0].n, error: before[0].error }, ...(seen !== undefined && { seen }) };
}

/** How much is looked through for troubles: the latest runs, of those with a failed step so many steps in all, and so many failed steps. */
const LOOK = { runs: 1000, steps: 20_000, failed: 5000 };
/** For a step as it is written, which must not wait. */
const GLANCE = { runs: 20, steps: 2000, failed: 500 };
/** How much of an error is shown and tells one trouble from another, how long an input may be to be shown, and how far after a failed step one that worked is looked for. */
const SHOWN = 400;
const NEXT = 20;

/** The start of a text as `substr` of SQLite gives it: so many characters, and none after one that is 0. */
const start = (text: string) => Array.from(text.split("\0", 1)[0]).slice(0, SHOWN).join("");

/** What differs each time an error is the same: a date and a time, an id (a UUID, or letters and digits together, eight or more, as a hash or an address is), and a number of four digits or more. */
const DIFFERS = /\d{4}-\d\d-\d\d(?:[t ]\d\d:\d\d(?::\d\d(?:\.\d+)?)?(?:z|[+-]\d\d:?\d\d)?)?|\d\d:\d\d:\d\d(?:\.\d+)?|(?<![0-9a-z])[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}(?![0-9a-z])|(?<![0-9a-z])(?=[a-z]*\d)[0-9a-z]{8,}(?:-(?=[a-z]*\d)[0-9a-z]{4,})*(?![0-9a-z])|\d{4,}/g;

/** What is the same of an error each time: without capitals, without what differs in spaces and without what `DIFFERS` names. Of the start of the error only. */
export const signature = (error: string): string => start(error).toLowerCase().replace(DIFFERS, "#").replace(/\s+/g, " ").trim();

type Kind = Omit<Trouble, "runs" | "then"> & { sign: string; in: Set<number> };

/** The failed steps of the latest runs, by tool and by what the error is each time. `reader`: only of the runs this actor may see. */
function kinds(sql: Sql, q: TroublesQuery, reader: string | undefined, look: typeof LOOK): { kinds: Kind[]; looked: number; more: boolean } {
  const tests: string[] = [];
  const args: string[] = [];
  if (q.actor !== undefined) {
    tests.push("actor = ?");
    args.push(q.actor);
  }
  if (reader !== undefined) {
    tests.push(OWN);
    args.push(reader);
  }
  // Only so many runs are read, whether they failed or not: one that asks is not to read all there ever were.
  const late = sql.all<{ row: number; steps: number; errors: number }>(
    `SELECT row, steps, errors FROM runs${tests.length === 0 ? "" : ` WHERE ${tests.join(" AND ")}`} ORDER BY row DESC LIMIT ?`,
    ...args, look.runs + 1,
  );
  const failing = late.slice(0, look.runs).filter((r) => r.errors > 0);
  const rows: number[] = [];
  let steps = 0;
  for (const run of failing) {
    // The latest is looked through whatever its length: a run has a bounded number of steps.
    if (rows.length > 0 && steps + run.steps > look.steps) break;
    rows.push(run.row);
    steps += run.steps;
  }
  const failed = sql.all<{ run: number; n: number; at: number; tool: string; error: string }>(
    `SELECT run, n, at, tool, substr(error, 1, ${SHOWN}) AS error FROM steps
     WHERE run IN (SELECT value FROM json_each(?)) AND error IS NOT NULL${q.tool === undefined ? "" : " AND tool = ?"} ORDER BY run DESC, n DESC LIMIT ?`,
    JSON.stringify(rows), ...(q.tool === undefined ? [] : [q.tool]), look.failed + 1,
  );
  const by = new Map<string, Kind>();
  // The latest run comes first, but an older run may have failed later: where a kind was last is by the time.
  for (const f of failed.slice(0, look.failed)) {
    const sign = signature(f.error);
    const key = JSON.stringify([f.tool, sign]);
    const k = by.get(key);
    if (k === undefined) by.set(key, { tool: f.tool, error: f.error, sign, times: 1, firstAt: f.at, lastAt: f.at, last: { run: idOf(f.run), n: f.n }, in: new Set([f.run]) });
    else {
      k.times++;
      k.firstAt = Math.min(k.firstAt, f.at);
      if (f.at > k.lastAt) Object.assign(k, { lastAt: f.at, error: f.error, last: { run: idOf(f.run), n: f.n } });
      k.in.add(f.run);
    }
  }
  return { kinds: [...by.values()], looked: rows.length, more: late.length > look.runs || rows.length < failing.length || failed.length > look.failed };
}

/** The next step of its run by which the tool worked, if one of the few after it did. A long input is not given in part: what is erased is looked for as a whole. Nor one with a character that is 0, of which `length` counts the start only. */
function worked(sql: Sql, tool: string, last: Trouble["last"]): Trouble["then"] {
  return sql.all<{ n: number; input: string | null }>(
    `SELECT n, CASE WHEN length(input) <= ${SHOWN} AND instr(CAST(input AS BLOB), x'00') = 0 THEN input END AS input FROM steps WHERE run = ? AND n > ? AND n <= ? AND tool = ? AND error IS NULL ORDER BY n LIMIT 1`,
    rowOf(last.run), last.n, last.n + NEXT, tool,
  )[0] ?? null;
}

/**
 * The ways in which tools failed, counted from the steps: no model, and nothing kept beside them.
 * `reader`: only of the runs this actor may see. The latest runs are looked through.
 */
export function troubles(sql: Sql, q: TroublesQuery, reader?: string, look = LOOK): Troubles {
  const { kinds: all, looked, more } = kinds(sql, q, reader, look);
  const most = all
    .sort((a, b) => b.times - a.times || b.lastAt - a.lastAt || rowOf(b.last.run) - rowOf(a.last.run) || b.last.n - a.last.n)
    .slice(0, q.limit ?? 20);
  return {
    troubles: most.map(({ in: runs, sign: _, ...t }) => ({ ...t, runs: runs.size, then: worked(sql, t.tool, t.last) })),
    looked,
    more,
  };
}

/** How a tool failed in this way before, in the few latest runs of an actor. */
function seenBefore(sql: Sql, actor: string, tool: string, error: string): Added["seen"] {
  const sign = signature(error);
  const k = kinds(sql, { actor, tool }, undefined, GLANCE).kinds.find((x) => x.sign === sign);
  return k === undefined ? null : { times: k.times, runs: k.in.size, last: k.last, then: worked(sql, tool, k.last) };
}

export function endRun(sql: Sql, e: EndRun, now: number): Run {
  const run = openRun(sql, e.run, e.actor);
  sql.run("UPDATE runs SET result = ?, reason = ?, ended_at = ?, last_at = ? WHERE row = ?", e.result, said(e.reason), now, now, rowOf(run.id));
  return getRun(sql, run.id)!;
}

/** Refuses if this one may not judge the run, or not yet. */
export function judgeable(sql: Sql, j: JudgeRun): void {
  const run = getRun(sql, j.run);
  if (run === null) throw new Rejected("request", `no run "${j.run}"`);
  if (run.actor === j.actor) throw new Rejected("request", "nobody judges their own run");
  if (run.result === null) throw new Rejected("request", `the run "${j.run}" has not ended`);
}

export function judged(sql: Sql, j: JudgeRun, now: number): void {
  sql.run("UPDATE runs SET reached = ?, judged_by = ?, judged_reason = ?, judged_at = ? WHERE row = ?", j.reached ? 1 : 0, j.actor, said(j.reason), now, rowOf(j.run));
}

/** `reader`: only what this actor may see. */
export function listRuns(sql: Sql, q: RunsQuery, reader?: string): Run[] {
  const tests: string[] = [];
  const args: (string | number)[] = [];
  const test = (t: string, ...a: (string | number)[]) => {
    tests.push(t);
    args.push(...a);
  };
  let order = "row DESC";
  let from = "runs";
  if (q.like !== undefined) {
    const match = matching(q.like);
    if (match === null) return [];
    from = "run_text JOIN runs ON runs.row = run_text.rowid";
    test("run_text MATCH ?", match);
    order = "bm25(run_text), row DESC";
  }
  if (q.actor !== undefined) test("actor = ?", q.actor);
  if (q.parent !== undefined) test("parent = ?", rowOf(q.parent));
  if (q.result === "running") test("result IS NULL");
  else if (q.result !== undefined) test("result = ?", q.result);
  if (q.reached === null) test("result IS NOT NULL AND reached IS NULL");
  else if (q.reached !== undefined) test("reached = ?", q.reached ? 1 : 0);
  if (reader !== undefined) test(OWN, reader);
  const where = tests.length === 0 ? "" : ` WHERE ${tests.join(" AND ")}`;
  return sql.all<RunRow>(`SELECT runs.* FROM ${from}${where} ORDER BY ${order} LIMIT ?`, ...args, q.limit ?? 100).map(toRun);
}

export function stepsOf(sql: Sql, id: string, after: number, limit: number): Step[] {
  return sql
    .all<Omit<Step, "tokens" | "action"> & { tokens_in: number | null; tokens_out: number | null; action_id: string | null }>(
      "SELECT n, at, tool, input, output, error, ms, tokens_in, tokens_out, cost, action_id, ref FROM steps WHERE run = ? AND n > ? ORDER BY n LIMIT ?",
      rowOf(id), after, limit,
    )
    .map(({ tokens_in, tokens_out, action_id, ...s }) => ({
      ...s,
      tokens: tokens_in === null ? null : { input: tokens_in, output: tokens_out! },
      action: action_id,
    }));
}
