import { profile, type Profile } from "./profile";
import { getRun, listRuns, type Run } from "./runs";
import { compile, type ContextItem, day, excerpt, fuse, oneLine, pack, plain, tokens, wordsOf } from "./search";
import { getSession, latest, messageTokens, quiet, saidBefore, type Message, type Said, type Session } from "./sessions";
import { FAILING, listSkills, readerOf, type Skill } from "./skills";
import { elsewhere } from "./spaces";
import { canonical, Rejected, type Sql } from "./sql";

// The layers of a memory put together for one turn of an agent: what was just
// said, what was said before, what is so, how things are done, and how work
// like it went. Each has a share of the budget, and what one does not need
// goes to the others, so that none crowds out the rest.

export const LAYERS = ["recent", "past", "profile", "facts", "skills", "runs"] as const;
export type Layer = (typeof LAYERS)[number];

const SHARES: Record<Layer, number> = { recent: 40, past: 25, profile: 10, facts: 20, skills: 5, runs: 10 };
const DEFAULT_BUDGET = 8000;
/** The most tokens of `past`, unless its share is asked for: they are others at each turn, so none of them comes from a provider's cache, and more found little more. */
const PAST = 3000;
/** The tokens a layer's heading takes. */
const HEADING = 12;
/** The most skills, and the most runs, that are shown. */
const FEW = 5;
/** Of these the most that are there for their meaning alone: something is always the nearest, also when nothing is near. */
const NEAREST = 3;
const MANY = 200;
/** In a brief context: the messages that stay whole, and the letters that are left of another. */
const WHOLE = 5;
const CUT = 600;

export interface ContextInput {
  actor: string;
  /** What the turn is about: the last message, or the goal. */
  query: string;
  /** The session it is a part of. */
  session?: string;
  /** With whom, if there is no session yet. */
  with?: string;
  /** The run it is a part of, which is not shown as past work. */
  run?: string;
  /** Asked of a space: other spaces whose facts and past work are looked through too, as that of the project. The common memory always is. */
  also?: string[];
  /** The most tokens in all. Default: 8000. */
  budget?: number;
  /** The share of each layer, against the others. 0 leaves it out. Default: recent 40, past 25, profile 10, facts 20, runs 10, skills 5. */
  shares?: Partial<Record<Layer, number>>;
  /** For a search rather than a turn: `past` may take all that the others leave, and its long messages, but for the first few, are cut to the part nearest to the query. */
  brief?: boolean;
}

/** That a summary should take the place of the first messages of a session. */
export interface Compact {
  /** The last message to cover, for `toSummarize` and `summarize`. */
  upTo: number;
  /** What the messages not yet covered take, with the summary there is. */
  tokens: number;
  /** The most tokens the new summary should take. */
  most: number;
}

export interface TurnContext {
  /** Whom it is with, and the summary of the session: the same from turn to turn, so for the beginning of the prompt. */
  standing: string;
  /** What was found for this turn: said before, facts, skills and past work. It is other at each turn, so for the end of the prompt, before the last message. */
  text: string;
  /** The last messages, in their order, to be given as the conversation. */
  recent: Message[];
  /** Set once the session takes most of its share, before a message falls out. */
  compact: Compact | null;
  /** Messages of the session that are in neither `recent` nor its summary. */
  unsummarized: number;
  past: Said[];
  /** What is known of whom the session is with, if that is an entity here. What it tells is not in `facts` again. */
  profile: Profile | null;
  facts: ContextItem[];
  /** For `useSkill`, by their names. */
  skills: Skill[];
  runs: Run[];
  /** What each layer took. */
  tokens: Record<Layer | "all", number>;
  notes: string[];
}

/** What the vector index named, by kind: messages, facts, skills and runs. */
export type Near = { m: string[]; f: string[]; k: string[]; r: string[] };

// Each as one line of JSON, so that no message can pass a part of itself off as another, or as a heading.
const saidLine = (m: Message) => JSON.stringify({ at: day(m.at), from: m.from ?? m.role, text: m.text });
const skillLine = (k: Skill) => {
  const { reached, failed, lately } = k.record;
  // Said only of one that served before: of the others the first figure says it.
  const late = lately.failed >= FAILING && reached > failed ? `, but failed in ${lately.failed} of the last ${lately.reached + lately.failed}` : "";
  return `- ${k.name}: ${oneLine(k.when)}${reached + failed === 0 ? "" : ` (served in ${reached} of ${reached + failed} runs${late})`}${k.state === "active" ? "" : " (on trial)"}`;
};
const runLine = (r: Run) => {
  const why = r.verdict!.reason ?? r.reason;
  return `- ${r.id}, ${r.verdict!.reached ? "reached" : "FAILED"}: ${oneLine(r.goal)}${why === null ? "" : `. Found: ${oneLine(why)}`}`;
};

const sum = (sizes: number[]) => sizes.reduce((a, b) => a + b, 0);

/** How full its share is when a session is to be compacted, in a turn and while nobody waits, and how full after. */
const FULL = 0.85;
const FULL_QUIET = 0.6;
const REST = 0.4;
/** The part of its share that a summary may take, and the most tokens, as `summarize` takes 20,000 letters. */
const SUMMARY = 0.2;
const SUMMARY_MOST = 5000;
/** The open messages of a session that are looked at. Many short ones fill it by their number. */
const OPEN = 1000;
/** The last messages that stay word for word, if they fit. */
const KEEP = 2;

const weightsOf = (shares: ContextInput["shares"]) => ({ ...SHARES, ...shares });
const shareOf = (layer: Layer, budget: number, weights: Record<Layer, number>) => Math.floor((budget * weights[layer]) / (sum(Object.values(weights)) || 1));

const summaryLine = (s: Session) => (s.summary === null ? null : JSON.stringify(s.summary.text));

/** Up to where a session is to be summarized, if it takes more than `full` of its room. `last`: its open messages, the latest first. */
function compaction(session: Session, last: Message[], room: number, full: number): Compact | null {
  const summary = summaryLine(session);
  const now = summary === null ? 0 : tokens(summary);
  const all = (summary === null ? 0 : HEADING + now) + sum(last.map(messageTokens));
  if (room === 0 || (all <= room * full && last.length <= OPEN * full)) return null;
  const most = Math.min(SUMMARY_MOST, Math.floor(room * SUMMARY));
  let took = HEADING + most;
  const end = last.findIndex((m, i) => ((took += messageTokens(m)) > room * (i < KEEP ? 1 : REST) && i > 0) || i >= OPEN * REST);
  if (end !== -1) return { upTo: last[end].n, tokens: all, most };
  // No message is to go, but a summary that is too long is to be made anew.
  return now > most ? { upTo: session.summary!.upTo, tokens: all, most } : null;
}

export interface ToCompact {
  /** Whose sessions. Default: the one who reads, or everyone's. */
  actor?: string;
  /** For how long nothing was said, in ms. Default: 10 minutes. */
  quiet?: number;
  /** Not those that were quiet before this. Default: a day before that. */
  since?: number;
  /** As `context` is asked with. */
  budget?: number;
  shares?: ContextInput["shares"];
  limit?: number;
}

export type Compactable = Compact & Pick<Session, "actor" | "with" | "lastAt"> & { session: string };

/** The sessions to be summarized while nobody waits for an answer. */
export function toCompact(sql: Sql, q: ToCompact, now: number): Compactable[] {
  const room = shareOf("recent", q.budget ?? DEFAULT_BUDGET, weightsOf(q.shares));
  const found: Compactable[] = [];
  const until = now - (q.quiet ?? 600_000);
  for (const s of quiet(sql, q.actor, q.since ?? until - 86_400_000, until)) {
    const compact = compaction(s, latest(sql, s.actor, s, OPEN), room, FULL_QUIET);
    if (compact !== null) found.push({ actor: s.actor, session: s.id, with: s.with, lastAt: s.lastAt, ...compact });
    if (found.length === (q.limit ?? 100)) break;
  }
  return found;
}

/** Shares a budget: each gets what it needs up to its share, and what is left goes to those that need more. */
export function share(budget: number, weights: Record<Layer, number>, needs: Record<Layer, number>): Record<Layer, number> {
  const given = { recent: 0, past: 0, profile: 0, facts: 0, skills: 0, runs: 0 };
  let left = budget;
  for (;;) {
    const open = LAYERS.filter((l) => weights[l] > 0 && given[l] < needs[l]);
    const total = sum(open.map((l) => weights[l]));
    const round = left;
    for (const l of open) {
      const more = Math.min(needs[l] - given[l], Math.floor((round * weights[l]) / total));
      given[l] += more;
      left -= more;
    }
    if (left === round) return given;
  }
}

/** The first of a list that fit, passing over those that do not. */
function fit<T>(list: T[], size: (item: T) => number, room: number): { taken: T[]; spent: number } {
  let spent = 0;
  const taken = list.filter((item) => {
    const cost = size(item);
    if (spent + cost > room) return false;
    spent += cost;
    return true;
  });
  return { taken, spent };
}

/** A line and the break after it. */
const lineTokens = (line: string) => tokens(`${line}\n`);

/** What a memory has for a turn, the best first, before any is left out for want of room. */
export interface Offer {
  facts: ContextItem[];
  skills: Skill[];
  runs: Run[];
}

export function offer(sql: Sql, facts: Sql, c: ContextInput, near: Near, headTx: number, now: number, runsOf: string | undefined): Offer {
  const inOrder = <T extends { id: string }>(byWords: T[], ids: string[], get: (id: string) => T | undefined) =>
    fuse([byWords, ids.flatMap((id) => get(id) ?? []).slice(0, NEAREST)], (x) => x.id);
  const reader = readerOf(sql, c.actor, now);
  const mine = new Map(near.k.length === 0 ? [] : listSkills(sql, { limit: near.k.length }, reader, c.actor, near.k).map((k) => [k.id, k]));
  const useful = (r: Run) => r.verdict !== null && r.id !== c.run;
  return {
    facts: c.shares?.facts === 0 ? [] : compile(facts, { query: c.query, budget: c.budget ?? DEFAULT_BUDGET }, near.f, headTx, now).items,
    skills: inOrder(listSkills(sql, { like: c.query, limit: MANY }, reader, c.actor), near.k, (id) => mine.get(id)).slice(0, FEW),
    runs: lessons(inOrder(
      listRuns(sql, { like: c.query, limit: MANY }, runsOf).filter(useful),
      near.r,
      (id) => {
        const run = getRun(sql, id, runsOf);
        return run !== null && useful(run) ? run : undefined;
      },
    )).slice(0, FEW),
  };
}

/** Each lesson once, the latest run that taught it: the same goal, that ended the same way, for the same reason. */
function lessons(runs: Run[]): Run[] {
  const latest = new Map<string, Run>();
  for (const r of runs) {
    const key = JSON.stringify([plain(r.goal), r.verdict!.reached, plain(r.verdict!.reason ?? r.reason ?? "")]);
    const at = latest.get(key);
    if (at === undefined || r.startedAt > at.startedAt) latest.set(key, r);
  }
  return [...latest.values()];
}

/** What other spaces offer, under names that say whose it is. */
export const from = (space: string, o: Offer): Offer => ({
  facts: o.facts.map((f) => ({ ...f, space })),
  skills: o.skills.map((k) => ({ ...k, id: elsewhere(space, k.id) })),
  runs: o.runs.map((r) => ({ ...r, id: elsewhere(space, r.id) })),
});

/** `facts`: the store as the reader of facts may see it. All else is what the actor may see. `runsOf`: whose runs, or everyone's. */
export function turnContext(sql: Sql, facts: Sql, c: ContextInput, near: Near, headTx: number, now: number, runsOf: string | undefined, others: Offer[]): TurnContext {
  const weights = weightsOf(c.shares);
  const budget = c.budget ?? DEFAULT_BUDGET;
  const session = c.session === undefined ? null : getSession(sql, c.actor, c.session);
  if (session !== null && c.with !== undefined && c.with !== session.with) throw new Rejected("request", `the session "${session.id}" is not with "${c.with}"`);
  const other = session === null ? (c.with ?? null) : session.with;

  const last = session === null ? [] : latest(sql, c.actor, session, OPEN);
  const covered = session?.summary?.upTo ?? 0;
  const summary = session === null ? null : summaryLine(session);
  const summaryTokens = summary === null ? 0 : HEADING + tokens(summary);
  // What the others leave does not go to `past`: old messages can always be found to fill it.
  const pastMost = c.brief === true ? budget : Math.min(c.shares?.past === undefined ? PAST : Infinity, shareOf("past", budget, weights));

  /** What is known of the other, if there is anything and it fits. */
  const knownOf = (room: number) => {
    const p = other === null || weights.profile === 0 ? null : profile(facts, { id: other, budget: room }, now);
    return p === null || p.tokens > room || p.facts.length + p.links.length + p.ended.length === 0 ? null : p;
  };
  const before = saidBefore(sql, c.actor, other, c.query, near.m, MANY);
  const said = fuse([before.words, before.named], (m) => m.id);
  const found = c.brief === true ? said.map((m, i) => (i < WHOLE ? m : { ...m, text: excerpt(m.text, c.query, CUT) })) : said;
  const open = (m: Said) => m.session === session?.id && m.n > covered;

  // Its own before that of others, where they stand alike. What all spaces know is said once, and a skill of its own hides the common one of that name.
  const all = [offer(sql, facts, c, near, headTx, now, runsOf), ...others];
  // What was searched for and is of the other counts twice: the same may be so of many, and it is with this one that is talked.
  const ofOther = all.flatMap((o) => o.facts.filter((f) => f.subject === other && !f.via.includes("hop")));
  const known = fuse([...all.map((o) => o.facts), ofOther], (f) => canonical([f.subject, f.predicate, f.value, f.validTo]));
  const skills = fuse(all.map((o) => o.skills), (k) => k.name).slice(0, FEW);
  const runs = lessons(fuse(all.map((o) => o.runs), (r) => r.id)).slice(0, FEW);
  // In a session no more than its share, as it is to be the same at each turn, whatever the others leave.
  const whole = knownOf(session === null ? budget : shareOf("profile", budget, weights) - HEADING);
  const words = wordsOf(sql);
  /** The facts that a profile does not tell already. */
  const besides = (p: Profile | null) => {
    const told = new Set(p?.facts.map(words));
    return known.filter((f) => f.space !== undefined || !told.has(words(f)));
  };
  const factNeeds = (list: ContextItem[]) => {
    const packed = pack(sql, list, budget);
    return packed.items.length === 0 ? 0 : HEADING + packed.tokens;
  };

  /** The last messages that fit, without a gap, as a talk with a hole in it misleads. */
  const lastThatFit = (room: number) => {
    let left = room - (summaryTokens > room ? 0 : summaryTokens);
    const end = last.findIndex((m) => (left -= messageTokens(m)) < 0);
    return end === -1 ? last : last.slice(0, end);
  };
  /** Of this session only what is before `from` is said again, the first of `recent`. */
  const pastBefore = (from: number) => found.filter((m) => !open(m) || m.n < from);
  const pastNeeds = (from: number) => {
    const list = pastBefore(from);
    return list.length === 0 ? 0 : Math.min(pastMost, HEADING + sum(list.map((m) => lineTokens(saidLine(m)))));
  };

  const needs: Record<Layer, number> = {
    recent: summaryTokens + sum(last.map(messageTokens)),
    past: pastNeeds(Infinity),
    profile: whole === null ? 0 : HEADING + whole.tokens,
    facts: factNeeds(known),
    skills: skills.length === 0 ? 0 : HEADING + sum(skills.map((k) => lineTokens(skillLine(k)))),
    runs: runs.length === 0 ? 0 : HEADING + sum(runs.map((r) => lineTokens(runLine(r)))),
  };
  // The profile is settled first, as what it does not tell must have room among the facts.
  const room = share(budget, weights, needs).profile;
  const who = whole === null || needs.profile <= room ? whole : knownOf(room - HEADING);
  const left = budget - (who === null ? 0 : HEADING + who.tokens);
  const rest = { ...weights, profile: 0 };
  needs.facts = factNeeds(besides(who));
  // What `recent` is sure to hold need not be in `past`, and what that leaves may let `recent` hold more.
  needs.past = pastNeeds(lastThatFit(share(left, rest, needs).recent).at(-1)?.n ?? Infinity);
  const given = share(left, rest, needs);
  const spent: Record<Layer | "all", number> = { recent: 0, past: 0, profile: 0, facts: 0, skills: 0, runs: 0, all: 0 };
  const notes: string[] = [];
  const standing: string[] = [];
  const parts: string[] = [];
  const part = (layer: Layer, heading: string, lines: string[], took: number, to = parts) => {
    if (lines.length === 0) return;
    to.push(`# ${heading}\n${lines.join("\n")}`);
    spent[layer] += HEADING + took;
  };

  if (who !== null) part("profile", "Who this is with", [who.text], who.tokens, standing);
  if (summary !== null && weights.recent > 0) {
    if (summaryTokens > given.recent) notes.push("the summary of the session does not fit its share");
    else part("recent", "Earlier in this conversation", [summary], tokens(summary), standing);
  }
  const recent = [...lastThatFit(given.recent)].reverse();
  spent.recent += sum(recent.map(messageTokens));
  if (last.length > 0 && recent.length === 0 && weights.recent > 0) notes.push("the last message does not fit the share of recent");
  const from = recent[0]?.n ?? Infinity;

  const past = fit(pastBefore(from), (m) => lineTokens(saidLine(m)), given.past - HEADING);
  part("past", "Said before", past.taken.map(saidLine), past.spent);
  const told = pack(sql, besides(who), given.facts - HEADING);
  part("facts", "Known facts", told.items.length === 0 ? [] : [told.text], told.tokens);
  const ways = fit(skills, (k) => lineTokens(skillLine(k)), given.skills - HEADING);
  part("skills", "Skills that may fit", ways.taken.map(skillLine), ways.spent);
  const work = fit(runs, (r) => lineTokens(runLine(r)), given.runs - HEADING);
  part("runs", "Past work like this", work.taken.map(runLine), work.spent);
  spent.all = sum(LAYERS.map((l) => spent[l]));

  return {
    standing: standing.join("\n\n"),
    text: parts.join("\n\n"),
    recent,
    compact: session === null ? null : compaction(session, last, shareOf("recent", budget, weights), FULL),
    unsummarized: (session?.messages ?? 0) - covered - recent.length,
    past: past.taken,
    profile: who,
    facts: told.items,
    skills: ways.taken,
    runs: work.taken,
    tokens: spent,
    notes,
  };
}
