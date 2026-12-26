import { canonical, type Sql } from "./sql";

// The facts as a graph: an entity is a node, and a fact whose value is an
// entity is a link, read from either end. It is walked breadth first, so
// what is found is found by the fewest hops, and an entity is visited once.

export interface GraphInput {
  /** The id of the entity to start from. */
  from: string;
  /** Another entity: how the two are connected is asked, not what is near. */
  to?: string;
  /** The most hops, 1 to 6. Default: 2, or 4 between two entities. */
  hops?: number;
  /** The predicates to follow. Default: every ref. */
  predicates?: string[];
  /** `out` follows a ref to what it points to, `back` to what points here. Default: both. */
  direction?: "out" | "back" | "both";
  /** The most entities to visit, 1 to 1000. Default: 200. */
  limit?: number;
  validAt?: number;
  asOfTx?: number;
}

export interface Link {
  subject: string;
  predicate: string;
  value: string;
  factId: string;
}

export interface Graph {
  /** The entities found, the nearest first, the start among them. Between two entities: those on the ways. */
  entities: { id: string; type: string; hops: number }[];
  /** Around an entity: the links that led to them. */
  links: Link[];
  /** Between two entities: the shortest ways, ten at most, each link by link. */
  ways: Link[][];
  /** The limit was reached, so there may be more than this. If two were asked about, none found does not mean none. */
  truncated: boolean;
}

const WAYS = 10;

interface Scope {
  asOf: number;
  validAt: number;
  predicates?: string[];
  direction?: GraphInput["direction"];
}

/** The links of an entity, those it makes and those made to it. */
function linksOf(sql: Sql, id: string, s: Scope, limit: number): { link: Link; other: string }[] {
  const only = s.predicates === undefined ? "" : ` AND p.name IN (${s.predicates.map(() => "?").join(", ")})`;
  const read = (column: "subject" | "value", key: string) =>
    sql.all<{ subject: string; predicate: string; value: string; fact_id: string }>(
      // The predicates come first, so that either end is found by an index.
      `SELECT f.subject, f.predicate, f.value, f.fact_id FROM predicates p CROSS JOIN facts f ON f.predicate = p.name
       WHERE p.kind = 'ref'${only} AND f.${column} = ? AND f.tx_from <= ? AND f.tx_to > ? AND f.valid_from <= ? AND f.valid_to > ? LIMIT ?`,
      ...(s.predicates ?? []), key, s.asOf, s.asOf, s.validAt, s.validAt, limit,
    ).map((r) => ({ subject: r.subject, predicate: r.predicate, value: JSON.parse(r.value) as string, factId: r.fact_id }));
  return [
    ...(s.direction === "back" ? [] : read("subject", id).map((link) => ({ link, other: link.value }))),
    ...(s.direction === "out" ? [] : read("value", canonical(id)).map((link) => ({ link, other: link.subject }))),
  ];
}

interface Walk {
  /** By entity, its hops from the start and the links by which it was reached at that many. */
  reached: Map<string, { hops: number; by: { link: Link; before: string }[] }>;
  truncated: boolean;
}

/** What an entity was as of a transaction. */
export const typeAsOf = (sql: Sql, id: string, asOf: number): string | null =>
  sql.all<{ type: string }>("SELECT type FROM entities WHERE id = ? AND tx_from <= ? AND tx_to > ?", id, asOf, asOf)[0]?.type ?? null;

/** `whole`: only the whole is of use, so it ends once it is truncated. */
function walk(sql: Sql, from: string, to: string | undefined, hops: number, limit: number, s: Scope, whole = false): Walk {
  const reached: Walk["reached"] = new Map([[from, { hops: 0, by: [] }]]);
  let truncated = false;
  let here = [from];
  for (let hop = 1; hop <= hops && here.length > 0 && !(to !== undefined && reached.has(to)); hop++) {
    const next: string[] = [];
    for (const id of here) {
      const links = linksOf(sql, id, s, limit + 1);
      if (links.length > limit) truncated = true;
      if (whole && truncated) return { reached, truncated };
      for (const { link, other } of links) {
        const seen = reached.get(other);
        if (seen?.hops === hop) seen.by.push({ link, before: id });
        // An entity the reader may not see is not walked to, though the link to it is read.
        if (seen !== undefined || typeAsOf(sql, other, s.asOf) === null) continue;
        if (reached.size >= limit) {
          truncated = true;
          continue;
        }
        reached.set(other, { hops: hop, by: [{ link, before: id }] });
        next.push(other);
      }
    }
    here = next;
  }
  return { reached, truncated };
}

export function graph(sql: Sql, q: GraphInput, headTx: number, now: number): Graph {
  const { from, to } = q;
  const s = { asOf: q.asOfTx ?? headTx, validAt: q.validAt ?? now, predicates: q.predicates, direction: q.direction };
  const { reached, truncated } = walk(sql, from, to, q.hops ?? (to === undefined ? 2 : 4), q.limit ?? 200, s);
  const entity = (id: string) => ({ id, type: typeAsOf(sql, id, s.asOf)!, hops: reached.get(id)!.hops });
  if (to === undefined) {
    return {
      entities: [...reached.keys()].map(entity),
      links: [...new Map([...reached.values()].flatMap((r) => r.by).map((b) => [b.link.factId, b.link])).values()],
      ways: [],
      truncated,
    };
  }
  const ways: Link[][] = [];
  const back = (id: string, rest: Link[]): void => {
    if (ways.length === WAYS) return;
    if (id === from) {
      ways.push(rest);
      return;
    }
    for (const { link, before } of reached.get(id)!.by) back(before, [link, ...rest]);
  };
  if (reached.has(to)) back(to, []);
  const met = ways.length === 0 ? [] : [from, ...ways.flat().flatMap((l) => [l.subject, l.value])];
  return { entities: [...new Set(met)].map(entity).sort((a, b) => a.hops - b.hops), links: [], ways, truncated };
}

/**
 * The candidates that what is near speaks for, each with who does: an entity
 * speaks for the one it is connected to by the fewest hops, if that is one only.
 */
export function connected(sql: Sql, candidates: string[], near: string[], hops: number, asOf: number, validAt: number): [id: string, by: string[]][] {
  const by = new Map<string, string[]>();
  for (const id of near) {
    if (candidates.includes(id)) continue;
    const { reached, truncated } = walk(sql, id, undefined, hops, 1000, { asOf, validAt }, true);
    // One of whom not all links were seen, as a manager of thousands, says nothing.
    if (truncated) continue;
    const at = candidates.flatMap((c) => reached.get(c)?.hops ?? []);
    const nearest = candidates.filter((c) => reached.get(c)?.hops === Math.min(...at));
    if (nearest.length === 1) by.set(nearest[0], [...(by.get(nearest[0]) ?? []), id]);
  }
  return [...by];
}
