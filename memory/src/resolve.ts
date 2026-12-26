import { recall } from "./facts";
import { holds } from "./gate";
import { connected } from "./graph";
import { nowKnownAs, path, typeDef, type PathDef } from "./ontology";
import { END, Rejected, type Sql } from "./sql";

// Which entity is meant by the words that point to it. What is known, and
// nothing else, decides: a name leads to the entities that bear it, and a
// path the ontology defines leads on from one entity to another. If the words
// fit more than one, none is chosen.

export interface ResolveInput {
  /** The type of the entity meant. With a path, the type the path ends in. */
  type: string;
  /** The name as it was said, or an id. */
  name: string;
  /** A path of the ontology, to follow from the entity named to the one meant. */
  path?: string;
  /** The words it was said in. If the name fits more than one, the entities named there may tell them apart. */
  text?: string;
  /** The ids of others it has to do with, as who said it, for the same use. */
  near?: string[];
  /** The time it was said. Default: now. */
  validAt?: number;
}

/**
 * How well the name fits: `exact`; `partial`, a part of a name, an initial or
 * a slip of the pen that fits one entity only; `linked`, more than one fits
 * and the links of what else was said speak for this one; or `unknown`, as
 * nothing known bears it, and then the id is the one the name would give.
 */
export type Match = "exact" | "partial" | "linked" | "unknown";

export interface Resolved {
  /** The entity meant; null if it cannot be told. */
  id: string | null;
  match: Match | null;
  /**
   * If it cannot be told: those it may be. If `linked`: the others it might
   * be. With a path, these are of its start if that is what was in doubt.
   */
  candidates: string[];
  /** If it cannot be told: why. */
  reason: string | null;
  /** The entities that spoke for it, if `linked`; if it cannot be told, those that speak for the first candidate. */
  by: string[];
  /** The entities a path went through, from the one named, a list for each step. */
  through: string[][];
}

/** More than this at one step of a path is no answer to "which". Nor are the links of more than this weighed to tell some apart. */
const MOST = 50;
/** The links read at one step. Of an entity with more, not all would be weighed. */
const LINKS = 10_000;
const CANDIDATES = 10;
/**
 * How far a link may reach to choose a candidate, and to call one the
 * likeliest. Two hops found more and were as often misled: research.md §10.3.
 */
const CHOOSE = 1;
const SUGGEST = 2;

/** The words of a name, without case, accents and marks. */
export const words = (s: string): string[] =>
  s.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase().split(/[^\p{L}\p{N}]+/u).filter(Boolean);

/** The id a name gives: "#1001" with the prefix "order-" is "order-1001". */
export function idOf(name: string, prefix = ""): string {
  const slug = name.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, "-").replace(/^-|-$/g, "");
  return slug.startsWith(prefix) ? slug : prefix + slug;
}

/** Said before a name and no part of it. */
const TITLES = new Set(["mr", "mrs", "ms", "miss", "dr"]);

/** Whether two words are one slip apart: a letter changed, added or left out, or two that changed places. */
function oneApart(a: string, b: string): boolean {
  if (Math.abs(a.length - b.length) > 1) return false;
  let i = 0;
  while (i < a.length && a[i] === b[i]) i++;
  if (a.length === b.length && a[i] === b[i + 1] && a[i + 1] === b[i] && a.slice(i + 2) === b.slice(i + 2)) return true;
  return a.slice(a.length >= b.length ? i + 1 : i) === b.slice(b.length >= a.length ? i + 1 : i);
}

/** Whether a word said may stand for a word of a name. A number is itself or another, never nearly. */
export function fits(said: string, word: string): boolean {
  if (said === word) return true;
  if (/\p{N}/u.test(said + word)) return false;
  return word.startsWith(said) || (said.length >= 4 && oneApart(said, word));
}

/** The entities of a type that exist at a time, with the names they go by: one that another was merged into has the names of both. */
export function named(sql: Sql, type: string, at: number): { id: string; name: string }[] {
  const { name, prefix = "" } = typeDef(sql, type) ?? {};
  const rows = sql.all<{ id: string; name: string | null }>(
    `SELECT e.id, f.value AS name FROM entities e
     LEFT JOIN facts f ON f.subject = e.id AND f.predicate = ? AND f.tx_to = ${END} AND f.valid_from <= ? AND f.valid_to > ?
     WHERE e.type = ? AND e.tx_to = ${END} AND e.valid_from <= ? AND e.valid_to > ?`,
    name ?? "", at, at, type, at, at,
  );
  const plain = (id: string) => (id.startsWith(prefix) ? id.slice(prefix.length) : id);
  // The names it had are known to who may read the one it has.
  const here = new Set(rows.filter((r) => sql.limited !== true || r.name !== null).map((r) => r.id));
  const all = rows.map((r) => ({ id: r.id, name: r.name === null ? plain(r.id) : (JSON.parse(r.name) as string) }));
  // An id that another has taken is no name of it any more; the names are.
  const merged = sql.all<{ id: string | null; into_id: string; names: string }>("SELECT id, into_id, names FROM merged UNION ALL SELECT NULL, into_id, names FROM given_up");
  if (merged.length === 0) return all;
  return all.concat(merged.filter((m) => here.has(m.into_id)).flatMap((m) => (m.id === null ? [] : [plain(m.id)]).concat(JSON.parse(m.names) as string[]).map((n) => ({ id: m.into_id, name: n }))));
}

/** Each entity once, though more than one of its names fits. */
const once = <T extends { id: string }>(list: T[]): T[] => [...new Map(list.map((e) => [e.id, e])).values()];

const known = (id: string, match: Match): Resolved => ({ id, match, candidates: [], reason: null, by: [], through: [] });
const untold = (reason: string, candidates: string[] = [], through: string[][] = []): Resolved => ({
  id: null, match: null, candidates, reason, by: [], through,
});

function byName(sql: Sql, type: string, name: string, at: number): Resolved {
  const said = words(name);
  if (said.length === 0) return untold("no name was given");
  const id = idOf(name, typeDef(sql, type)?.prefix);
  const ids = [name, id, nowKnownAs(sql, name), nowKnownAs(sql, id)];
  const all = named(sql, type, at);
  const exact = once(all.filter((e) => ids.includes(e.id) || words(e.name).join(" ") === said.join(" ")));
  if (exact.length === 1) return known(exact[0].id, "exact");
  if (exact.length > 1) return untold(`more than one ${type} is named "${name}"`, exact.map((e) => e.id));
  const untitled = said.filter((w) => !TITLES.has(w));
  const near = once(all.filter((e) => {
    const its = words(e.name);
    return untitled.length > 0 && untitled.every((w) => its.some((word) => fits(w, word)));
  }));
  if (near.length === 1) return known(near[0].id, "partial");
  if (near.length > 1) return untold(`"${name}" may be more than one ${type}`, near.map((e) => e.id));
  return known(id, "unknown");
}

/** Walks a path from an entity, by the facts of a time. */
function follow(sql: Sql, name: string, p: PathDef, start: string, at: number, headTx: number): Resolved {
  let here = [start];
  const through: string[][] = [];
  for (const step of p.steps) {
    through.push(here);
    const facts = here.flatMap((id) =>
      recall(sql, { predicate: step.predicate, ...(step.back === true ? { value: id } : { subject: id }), validAt: at, limit: LINKS + 1 }, headTx, at),
    );
    if (facts.length > LINKS) return untold(`the path "${name}" from "${start}" has more than ${LINKS} links to weigh`, [], through);
    let links = facts.map((f) => ({ id: step.back === true ? f.subject : (f.value as string), since: f.validFrom })).filter((l) => (step.where ?? []).every((c) => holds(sql, { ...c, subject: l.id }, (operand) => operand, headTx, at)));
    if (step.latest === true) {
      const last = links.reduce((most, l) => Math.max(most, l.since), 0);
      links = links.filter((l) => l.since === last);
    }
    here = [...new Set(links.map((l) => l.id))];
    if (here.length === 0) return untold(`the path "${name}" from "${start}" leads to nothing known`, [], through);
    if (here.length > MOST) return untold(`the path "${name}" from "${start}" leads to more than ${MOST}`, here, through);
  }
  if (here.length > 1) return untold(`the path "${name}" from "${start}" leads to more than one`, here, through);
  return { ...known(here[0], "exact"), through };
}

/** The entities whose whole name is among the words of a text. */
function mentioned(sql: Sql, text: string, at: number): string[] {
  const said = ` ${words(text).join(" ")} `;
  return sql
    .all<{ name: string }>("SELECT name FROM types")
    .flatMap(({ name }) => named(sql, name, at))
    .filter((e) => said.includes(` ${words(e.name).join(" ")} `))
    .map((e) => e.id);
}

/** Lets the links of what is near tell apart those a name or a path leads to. */
function tellApart(sql: Sql, found: Resolved, near: string[], at: number, headTx: number): Resolved {
  const unlinked = { ...found, candidates: found.candidates.slice(0, CANDIDATES) };
  if (found.candidates.length < 2 || found.candidates.length > MOST) return unlinked;
  // To weigh only some could choose one where another speaks against it.
  if (near.filter((id) => !found.candidates.includes(id)).length > MOST) return { ...unlinked, reason: `${found.reason}, and more than ${MOST} others are named to tell by` };
  const spoken = (hops: number) => connected(sql, found.candidates, near, hops, headTx, at);
  const direct = spoken(CHOOSE);
  const likely = direct.length === 0 ? spoken(SUGGEST) : direct;
  // Spoken for by none, or different ones by different entities.
  if (likely.length !== 1) return unlinked;
  const [[id, by]] = likely;
  // Whoever decides sees the others too.
  const others = found.candidates.filter((c) => c !== id).slice(0, CANDIDATES - 1);
  if (direct.length === 0) return { ...found, by, candidates: [id, ...others] };
  return { ...found, id, match: "linked", by, reason: null, candidates: others };
}

/** `byId`: the name is an id the software gave, and so that entity, if there is one, whoever is named like it. */
export function resolve(sql: Sql, input: ResolveInput, headTx: number, now: number, byId = false): Resolved {
  const { type, name, text } = input;
  const at = input.validAt ?? now;
  const settle = (found: Resolved) => {
    if (found.candidates.length < 2) return found;
    const near = new Set([...(input.near ?? []), ...(text === undefined ? [] : mentioned(sql, text, at))]);
    return tellApart(sql, found, [...near], at, headTx);
  };
  const start = (type: string) => (byId && named(sql, type, at).some((e) => e.id === name) ? known(name, "exact") : settle(byName(sql, type, name, at)));
  if (input.path === undefined) return start(type);

  const p = path(sql, input.path);
  if (p.to !== type) throw new Rejected("request", `the path "${input.path}" leads to a ${p.to}, not a ${type}`);
  const first = start(p.from);
  if (first.id === null) return first;
  if (first.match === "unknown") return untold(`no ${p.from} is known as "${name}"`);
  const end = settle(follow(sql, input.path, p, first.id, at, headTx));
  if (end.id === null || first.match === "exact") return end;
  // The end is no surer than the start was.
  return { ...end, match: first.match, by: [...first.by, ...end.by], candidates: [...first.candidates, ...end.candidates] };
}
