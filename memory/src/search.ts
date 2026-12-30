// The context compiler: from a question, the facts worth giving a model,
// within a budget of tokens.
//
// Search is outside, truth is inside. The keyword index and the vector
// index each name facts; what they name is checked against the fact log at
// the times asked, so a fact corrected since, or not yet believed then, is
// never given. One hop of the graph is then walked from the best of them.

import { factsById, neighbours, recall, type Fact } from "./facts";
import { COMMON } from "./spaces";
import type { Sql } from "./sql";

export type Source = "keyword" | "vector";

export interface CompileInput {
  query: string;
  /** The valid time asked about. Default: now. */
  validAt?: number;
  /** What was believed as of this transaction. Default: the latest. */
  asOfTx?: number;
  /** The most tokens of context to give. Default: 8000. */
  budget?: number;
  /** How many facts each search may put forward. Default: enough to fill the budget with short facts. */
  k?: number;
  /** Whether to fill what room the searches leave with facts one hop from the best. Default: true. */
  hop?: boolean;
  /** The searches to use. Default: both. */
  sources?: Source[];
}

export interface ContextItem extends Fact {
  score: number;
  /** How it was found: "keyword", "vector", "hop". */
  via: string[];
  tokens: number;
  /** The space it is from, if not the one that was asked. */
  space?: string;
}

export interface Context {
  /** The facts given: those searched for, the best first, then those reached by a hop. */
  items: ContextItem[];
  /** The same as text for a model, grouped by what the facts are about. */
  text: string;
  tokens: number;
  /** Facts found and left out for the budget. */
  omitted: number;
  /** What went wrong on the way, if the context is less than was asked. */
  notes: string[];
}

/** How many of the best facts the hop starts from, and how far it reaches. */
const SEEDS = 5;
const NEIGHBOURS = 5;
const FACTS_PER_NEIGHBOUR = 10;
const DEFAULT_BUDGET = 8000;
/** The tokens of a short fact: a budget has room for so many of them. */
const SHORT = 20;
/** The constant of reciprocal rank fusion. */
const RRF = 60;

// Words that say nothing of what is asked: left out of a keyword query, where
// every word is an alternative and these would match everything.
const STOP = new Set(
  ("a an and are as at be been but by can could did do does for from had has have how i if in into is it its me my " +
    "of on or our so than that the their them then there these they this to was we were what when where which who " +
    "whom why will with would you your").split(" "),
);

const WORD = /[\p{L}\p{N}]+/gu;
/** The words of a query that say something, each once. */
const wordsIn = (query: string): string[] => [...new Set(query.toLowerCase().match(WORD) ?? [])].filter((w) => !STOP.has(w));
/** Nearly as the index does it: "bikes" and "bike" are one, "studies" and "study", "planned" and "plan". */
const stem = (word: string): string => (word.replace(/(?:ing|ed|es|s|e)$/, "") || word).replace(/([^aeiouylsz])\1$/, "$1").replace(/y$/, "i");

/** The words of a query as FTS5 takes them, each an alternative; null if it has none that say anything. */
export function matching(query: string): string | null {
  const words = wordsIn(query);
  return words.length === 0 ? null : words.map((w) => `"${w}"`).join(" OR ");
}

/** The part of a long text, of so many letters, that holds the most of the words of a query, with a mark where it was cut. */
export function excerpt(text: string, query: string, most: number): string {
  if (text.length <= most) return text;
  const wanted = new Set(wordsIn(query).map(stem));
  const hits = [...text.matchAll(WORD)].map((m) => ({ at: m.index, word: stem(m[0].toLowerCase()) })).filter((h) => wanted.has(h.word));
  let best = 0, start = 0;
  hits.forEach(({ at }, i) => {
    const near = new Set<string>();
    for (let j = i; j < hits.length && hits[j].at < at + most / 2; j++) near.add(hits[j].word);
    if (near.size > best) [best, start] = [near.size, at];
  });
  // What stands before the first word is as near to it as what comes after.
  start = Math.max(0, Math.min(start - Math.floor(most / 4), text.length - most));
  const from = start === 0 ? 0 : start + Math.max(0, text.slice(start, start + 40).search(/\s/));
  const end = from + most;
  const to = end >= text.length ? text.length : Math.max(end - 40, text.lastIndexOf(" ", end));
  return `${from === 0 ? "" : "[…] "}${text.slice(from, to).trim()}${to === text.length ? "" : " […]"}`;
}

/** The facts whose text matches the words of a query, the best first. */
function keywordHits(sql: Sql, query: string, limit: number): string[] {
  const match = matching(query);
  if (match === null) return [];
  // What the reader may not see takes no place from what they may.
  const seen = sql.limited === true ? " AND EXISTS (SELECT 1 FROM facts f WHERE f.fact_id = fact_text.fact_id)" : "";
  return sql
    .all<{ fact_id: string }>(
      `SELECT fact_id FROM fact_text WHERE fact_text MATCH ?${seen} ORDER BY bm25(fact_text) LIMIT ?`,
      match,
      limit,
    )
    .map((r) => r.fact_id);
}

/** How many facts each search may put forward for a request. */
export function reach(input: CompileInput): number {
  return input.k ?? Math.min(1000, Math.max(20, Math.ceil((input.budget ?? DEFAULT_BUDGET) / SHORT)));
}

/** Joins rankings into one by reciprocal rank: what stands high in either, and best what stands in both. */
export function fuse<T>(lists: T[][], id: (item: T) => string): T[] {
  const scores = new Map<string, { item: T; score: number }>();
  for (const list of lists) {
    list.forEach((item, rank) => {
      const at = scores.get(id(item));
      const score = 1 / (RRF + rank + 1);
      if (at === undefined) scores.set(id(item), { item, score });
      else at.score += score;
    });
  }
  return [...scores.values()].sort((a, b) => b.score - a.score).map((s) => s.item);
}

/** A text without what does not change what it says: case, spaces, the point at its end. */
export const plain = (text: string): string => text.normalize("NFC").toLowerCase().replace(/\s+/g, " ").replace(/[\s.!,;]+$/, "").trim();

/** A rough count of tokens: four characters to one. */
export function tokens(text: string): number {
  return Math.ceil(text.length / 4);
}

export function day(ms: number): string {
  return new Date(ms).toISOString().slice(0, 10);
}

/** A text of more than one line as JSON, so that no part of it passes for a line of its own. */
export const oneLine = (text: string): string => (/[\n\r\u2028\u2029]/.test(text) ? JSON.stringify(text) : text);

/** What names a subject at the start of a line: an id may be any text, and must not look like a heading or an item. */
export const subjectText = (id: string): string => (/^[\w@]/.test(id) ? oneLine(id) : JSON.stringify(id));

const subjectLine = ({ subject: id, space }: ContextItem): string =>
  `${subjectText(id)}${space === undefined || space === COMMON ? "" : ` (in ${space})`}`;

export function line(f: Fact): string {
  const value = typeof f.value === "string" ? oneLine(f.value) : JSON.stringify(f.value);
  const from = f.validFrom > 0 ? ` (from ${day(f.validFrom)}${f.validTo === null ? "" : ` to ${day(f.validTo)}`})` : "";
  return `  ${f.predicate}: ${value}${from}`;
}

/**
 * Compiles the context for a query. `vectorHits` are the facts the vector
 * index named, the nearest first; it is asked outside the shard.
 */
export function compile(sql: Sql, input: CompileInput, vectorHits: string[], headTx: number, now: number): Context {
  const asOf = input.asOfTx ?? headTx;
  const validAt = input.validAt ?? now;
  const k = reach(input);
  const sources = input.sources ?? ["keyword", "vector"];

  // Each search is asked for more than k: some of what it names will not stand.
  const lists: [Source, string[]][] = [];
  if (sources.includes("keyword")) lists.push(["keyword", keywordHits(sql, input.query, k * 3)]);
  if (sources.includes("vector")) lists.push(["vector", vectorHits]);

  const standing = new Map(
    factsById(sql, [...new Set(lists.flatMap(([, ids]) => ids))], asOf, validAt).map((f) => [f.factId, f]),
  );
  const found = new Map<string, ContextItem>();
  const reached = new Map<string, ContextItem>();

  // Reciprocal rank fusion: a fact scores by its rank in each search, among the facts that stand.
  for (const [source, ids] of lists) {
    let rank = 0;
    for (const id of ids) {
      const f = standing.get(id);
      if (f === undefined) continue;
      if (++rank > k) break;
      const score = 1 / (RRF + rank);
      const item = found.get(id);
      if (item === undefined) found.set(id, { ...f, score, via: [source], tokens: tokens(`${line(f)}\n`) });
      else {
        item.score += score;
        item.via.push(source);
      }
    }
  }

  const best = (items: Map<string, ContextItem>) =>
    [...items.values()].sort((a, b) => b.score - a.score || b.validFrom - a.validFrom);
  const searched = best(found);

  // What a hop reaches comes after all that was searched for, so that it takes
  // only the room left. It scores as the best fact it was reached from.
  if (input.hop ?? true) {
    for (const seed of searched.slice(0, SEEDS)) {
      const around = [seed.subject, ...neighbours(sql, seed.subject, asOf, validAt, NEIGHBOURS)];
      for (const subject of new Set(around)) {
        for (const f of recall(sql, { subject, validAt, asOfTx: asOf, limit: FACTS_PER_NEIGHBOUR }, headTx, now)) {
          if (found.has(f.factId) || reached.has(f.factId)) continue;
          reached.set(f.factId, { ...f, score: seed.score, via: ["hop"], tokens: tokens(`${line(f)}\n`) });
        }
      }
    }
  }

  const ranked = [...searched, ...best(reached)];
  return { ...pack(sql, ranked, input.budget ?? DEFAULT_BUDGET), notes: [] };
}

/** What a fact says to a model: the same words again, but for their case and the point at the end, tell it nothing. */
export function wordsOf(sql: Sql): (f: Fact) => string {
  const texts = new Set(sql.all<{ name: string }>("SELECT name FROM predicates WHERE kind = 'string'").map((p) => p.name));
  return (f) => JSON.stringify([f.subject, f.predicate, texts.has(f.predicate) ? plain(f.value as string) : f.value, f.validTo]);
}

/** The first of the facts that fit a budget, as text, by subject. */
export function pack(sql: Sql, ranked: ContextItem[], budget: number): Omit<Context, "notes"> {
  const items: ContextItem[] = [];
  const subjects = new Map<string, ContextItem[]>();
  let spent = 0;
  const told = new Set<string>();
  const words = wordsOf(sql);
  for (const item of ranked) {
    // A subject costs a line of its own the first time it is named.
    const subject = subjectLine(item);
    const same = subject + words(item);
    if (told.has(same)) continue;
    const facts = subjects.get(subject);
    const cost = item.tokens + (facts === undefined ? tokens(`${subject}\n`) : 0);
    if (spent + cost > budget) continue;
    spent += cost;
    items.push(item);
    told.add(same);
    if (facts === undefined) subjects.set(subject, [item]);
    else facts.push(item);
  }

  const text = [...subjects].map(([subject, facts]) => [subject, ...facts.map(line)].join("\n")).join("\n");
  return { items, text, tokens: spent, omitted: ranked.length - items.length };
}

/** How often a text is given to the embedder that takes others and not it. */
export const EMBED_TRIES = 5;

/** Leaves a text for the vector index, or none to have its vector taken out. Models that embed read no more than its start. */
export function toIndex(sql: Sql, id: string, text: string): void {
  sql.run("INSERT INTO outbox (fact_id, text) VALUES (?, ?)", id, text.slice(0, 4000));
}

/** The facts waiting to be embedded and sent to the vector index. */
export function pendingIndex(sql: Sql, limit: number): { factId: string; text: string }[] {
  return sql
    .all<{ fact_id: string; text: string }>("SELECT fact_id, text FROM outbox ORDER BY rowid LIMIT ?", limit)
    .map((r) => ({ factId: r.fact_id, text: r.text }));
}

export function markIndexed(sql: Sql, factIds: string[]): void {
  for (const id of factIds) {
    sql.run("DELETE FROM outbox WHERE fact_id = ?", id);
    sql.run("DELETE FROM embed_tries WHERE id = ?", id);
  }
}

/** Whether a text is still what waits. It is compared as it is read: half a character, as where a text is cut, is not read as it was written. */
export const stillWaits = (sql: Sql, id: string, text: string): boolean => sql.all<{ text: string }>("SELECT text FROM outbox WHERE fact_id = ?", id)[0]?.text === text;

/** The index has these texts, or without a text has the vector no more. What was erased meanwhile waits on, with what it is now. */
export function wasIndexed(sql: Sql, sent: { factId: string; text: string }[]): void {
  for (const { factId, text } of sent) {
    if (stillWaits(sql, factId, text)) sql.run("DELETE FROM outbox WHERE fact_id = ?", factId);
    if (text !== "") sql.run("DELETE FROM embed_tries WHERE id = ?", factId);
  }
}
