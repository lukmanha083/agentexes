import type { Operation } from "./memory";
import { hasLifecycle, isPredicate, predicate } from "./ontology";
import { Rejected, type Sql } from "./sql";

// Memory split as small as it goes: a tenant has a common memory, and any
// number of spaces, each a shard of its own: a user, a project, a customer,
// an agent. What is in one space is not in another, so that nothing has to
// keep it out. The rules are made in the common memory, and each space has a
// copy: it asks for what is new before it works, and works not at all if it
// cannot have it.

/** Where a space is. */
export interface Place {
  tenant: string;
  space: string;
}

/** The common memory, where a space is named. */
export const COMMON = "common";

/** Something all spaces must know, in the order it was said. */
export interface BaseEntry {
  n: number;
  kind: "ontology" | "policy" | "share";
  body: string;
}

export interface SpacesQuery {
  /** The spaces whose names begin so, as "user:". */
  like?: string;
  /** Only those where something waits for a person. */
  waiting?: boolean;
  /** Those after this one, by name. */
  after?: string;
  limit?: number;
}

export interface SpaceInfo {
  space: string;
  openedAt: number;
  /** How much waited for a person there, after the last write. */
  waiting: number;
}

/** The name of the shard of a space. The name of a tenant has no "/", so no two are the same. */
export const shardName = (p: Place) => `${p.tenant}/${p.space}`;

/** Whether one of the names a token has is this space, or begins it: "user:*". */
export const opens = (names: string[], space: string) =>
  names.some((n) => n === space || (n.endsWith("*") && space !== COMMON && space.startsWith(n.slice(0, -1))));

export const baseHead = (sql: Sql): number => sql.all<{ n: number }>("SELECT ifnull(max(n), 0) AS n FROM base")[0].n;
export const baseSince = (sql: Sql, after: number): BaseEntry[] => sql.all("SELECT n, kind, body FROM base WHERE n > ? ORDER BY n", after);

export function addToBase(sql: Sql, kind: BaseEntry["kind"], body: unknown): void {
  sql.run("INSERT INTO base (n, kind, body) VALUES (?, ?, ?)", baseHead(sql) + 1, kind, JSON.stringify(body));
}

const read = (sql: Sql, name: string) => sql.all<{ value: string }>("SELECT value FROM about WHERE name = ?", name)[0]?.value;
const write = (sql: Sql, name: string, value: string) => sql.run("INSERT OR REPLACE INTO about (name, value) VALUES (?, ?)", name, value);

/** The space this shard is, or null for a common memory. */
export function placeOf(sql: Sql): Place | null {
  const place = read(sql, "place");
  return place === undefined ? null : (JSON.parse(place) as Place);
}

export const settleIn = (sql: Sql, { tenant, space }: Place): void => write(sql, "place", JSON.stringify({ tenant, space }));

export const reported = (sql: Sql): number => Number(read(sql, "reported") ?? 0);
export const setReported = (sql: Sql, waiting: number): void => write(sql, "reported", String(waiting));

/** Whether a shard has its tables. One of a space has none until it is let in. */
export const hasTables = (sql: Sql): boolean => sql.all("SELECT 1 FROM sqlite_master WHERE name = 'about'").length > 0;

/** Kept by the common memory: which spaces there are. */
export function openSpace(sql: Sql, space: string, now: number): void {
  const row = sql.all<{ deleting: number }>("SELECT deleting FROM spaces WHERE space = ?", space)[0];
  if (row?.deleting) throw new Rejected("request", `the space "${space}" is being deleted`);
  if (row === undefined) sql.run("INSERT INTO spaces (space, opened_at) VALUES (?, ?)", space, now);
}

export const waitsIn = (sql: Sql, space: string, waiting: number): void => sql.run("UPDATE spaces SET waiting = ? WHERE space = ?", waiting, space);

export const listSpaces = (sql: Sql, q: SpacesQuery): SpaceInfo[] =>
  sql.all(
    `SELECT space, opened_at AS openedAt, waiting FROM spaces WHERE substr(space, 1, length(?1)) = ?1 AND space > ?2${q.waiting ? " AND waiting > 0" : ""} ORDER BY space LIMIT ?3`,
    q.like ?? "", q.after ?? "", q.limit ?? 100,
  );

/** From now on nobody is let in, until it is forgotten. */
export function deletingSpace(sql: Sql, space: string): void {
  if (sql.all("UPDATE spaces SET deleting = 1 WHERE space = ? RETURNING 1", space).length === 0) throw new Rejected("request", `no space "${space}"`);
}

export function forgetSpace(sql: Sql, space: string): void {
  sql.run("DELETE FROM space_uses WHERE space = ?", space);
  sql.run("DELETE FROM spaces WHERE space = ?", space);
}

export const isShared = (sql: Sql, id: string): boolean => sql.all("SELECT 1 FROM shared WHERE id = ?", id).length > 0;
export const setShared = (sql: Sql, id: string): void => sql.run("INSERT OR IGNORE INTO shared (id) VALUES (?)", id);

/**
 * Refuses to share what does not stand on shared things alone: it would hold
 * in the common memory, and in the spaces it could not be written.
 */
export function shareable(sql: Sql, ops: Operation[]): void {
  const must = (id: unknown) => {
    if (typeof id !== "string" || !isShared(sql, id)) throw new Rejected("request", `the entity "${String(id)}" is not shared: share it first`);
  };
  for (const o of ops) {
    if (o.op === "entity") setShared(sql, o.id);
    else if (o.op === "retire") must(o.id);
    else if (o.op === "assert" || o.op === "retract") {
      must(o.subject);
      if (!isPredicate(sql, o.predicate)) throw new Rejected("request", `"${o.predicate}" is no predicate, and an event is not shared`);
      if (hasLifecycle(sql, o.predicate)) throw new Rejected("request", `"${o.predicate}" has a lifecycle, which the facts of a space may not allow, and is not shared`);
      if (o.value !== undefined && predicate(sql, o.predicate).kind === "ref") must(o.value);
    }
  }
}

/** What a run in a space says of the common skills it used. Said again, the last counts. */
export function countUse(sql: Sql, space: string, run: string, reached: boolean, skills: string[], now: number): void {
  // What was still under way from a space that is no more.
  if (sql.all("SELECT 1 FROM spaces WHERE space = ? AND NOT deleting", space).length === 0) return;
  for (const id of skills) {
    sql.run("INSERT OR REPLACE INTO space_uses (skill, space, run, reached, at) VALUES (?, ?, ?, ?, ?)", Number(id.slice(1)), space, run, reached ? 1 : 0, now);
  }
}

/** How a space names what is not its own. */
export const elsewhere = (space: string, id: string) => `${space}/${id}`;
export const commonId = (id: string): string | null => (id.startsWith(`${COMMON}/`) ? id.slice(COMMON.length + 1) : null);

export const usedCommon = (sql: Sql, run: number): string[] =>
  sql.all<{ skill: string }>("SELECT skill FROM common_used WHERE run = ? ORDER BY skill", run).map((r) => r.skill);

export function refused(method: string): Rejected {
  return new Rejected("request", `"${method}" is for the common memory: it holds for all spaces`);
}
