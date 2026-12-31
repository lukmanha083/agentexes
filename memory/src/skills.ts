import { lifetime } from "./ontology";
import { getRun, openRun, rowOf, withoutSecrets } from "./runs";
import { matching, toIndex } from "./search";
import { COMMON, elsewhere, usedCommon } from "./spaces";
import { canonical, Rejected, type Sql } from "./sql";

// How things are done well: skills. An agent proposes one, from its runs, and
// tries it in its own work. Once it served there, a person may approve it, and
// only then is it given to others. How it does is counted from the runs that
// used it and were judged by another than their agent, so that no opinion of a
// model is in the figures.

/**
 * `trial`: only its author is given it, until a run that used it is judged to
 * have reached its goal. `waiting`: it has, and a person is to say. `dropped`:
 * tried and failed too often without ever serving, and so given to nobody.
 */
export const SKILL_STATES = ["trial", "waiting", "dropped", "active", "refused", "retired", "replaced"] as const;
export type SkillState = (typeof SKILL_STATES)[number];
/** So few skills are all offered to one who asks for a goal: a word search does not know that "moved house" is a change of address. */
export const OFFER_ALL = 10;
/** The runs a skill on trial may fail before it is dropped. */
const TRIES = 3;
/** The judged runs that are what a skill did lately, and how many of them failed when it is failing. */
const LATELY = 5;
export const FAILING = 3;

/** Whom a skill is for: the id of an actor, all of a type, or "*" for everyone who may ask. */
export type Audience = string | { type: string };

export interface ProposeSkill {
  actor: string;
  /** Proposed again under the same name, it is the next version. */
  name: string;
  /** When it is of use, in the words of a goal: by this it is found. */
  when: string;
  /** What to do. */
  how: string;
  /** What not to do. */
  avoid?: string;
  for: Audience[];
  /** The runs it was learned from. */
  runs?: string[];
}

export interface ReviewSkill {
  actor: string;
  id: string;
  /** Yes makes it active, in place of the version that was. No refuses it, or retires it if it was active. */
  approve: boolean;
  reason?: string;
}

export interface UseSkill {
  actor: string;
  run: string;
  /** The id of the skill, or its name: a model gets a name right more often. */
  id: string;
}

export interface Skill {
  id: string;
  name: string;
  version: number;
  when: string;
  how: string;
  avoid: string | null;
  for: Audience[];
  state: SkillState;
  by: string;
  at: number;
  review: { by: string; at: number; reason: string | null } | null;
  /** The runs it was learned from, and what was found of them: null if nobody judged. */
  from: { run: string; reached: boolean | null }[];
  /** The runs that used this version: how many reached their goal, how many did not, and how many nobody judged. */
  record: { reached: number; failed: number; unjudged: number; lately: { reached: number; failed: number } };
}

export interface SkillsQuery {
  /** A goal: the skills whose "when" has words of it, the likest and most successful first. For one who reads, the others follow if there are no more than `OFFER_ALL` in all. */
  like?: string;
  name?: string;
  /** Default: `active`; for one who reads, also their own on trial, in place of the active one of that name. `failing`: active, and more of its judged runs failed than reached their goal, three at least, or three of the last five did. */
  state?: SkillState | "failing" | "any";
  limit?: number;
}

interface SkillRow {
  row: number;
  name: string;
  version: number;
  actor: string;
  at: number;
  use_when: string;
  how: string;
  avoid: string | null;
  audience: string;
  runs: string;
  state: SkillState;
  reviewed_by: string | null;
  reviewed_at: number | null;
  review_reason: string | null;
  reached: number;
  failed: number;
  unjudged: number;
  late: number;
  late_reached: number;
}

const idOf = (row: number) => `k${row}`;
export const isSkillId = (id: string): boolean => /^k\d+$/.test(id);
const rowOfSkill = (id: string) => (/^k[1-9]\d{0,14}$/.test(id) ? Number(id.slice(1)) : 0);

const toSkill = (sql: Sql, r: SkillRow): Skill => ({
  id: idOf(r.row),
  name: r.name,
  version: r.version,
  when: r.use_when,
  how: r.how,
  avoid: r.avoid,
  for: JSON.parse(r.audience) as Audience[],
  state: r.state,
  by: r.actor,
  at: r.at,
  review: r.reviewed_by === null ? null : { by: r.reviewed_by, at: r.reviewed_at!, reason: r.review_reason },
  from: (JSON.parse(r.runs) as string[]).map((id) => ({ run: id, reached: getRun(sql, id)?.verdict?.reached ?? null })),
  record: { reached: r.reached, failed: r.failed, unjudged: r.unjudged, lately: { reached: r.late_reached, failed: r.late - r.late_reached } },
});

const uses = (test: string) => `(SELECT count(*) FROM run_skills u JOIN runs r ON r.row = u.run WHERE u.skill = s.row AND r.${test})`;
const usesInSpaces = (test: string) => `(SELECT count(*) FROM space_uses u WHERE u.skill = s.row AND u.${test})`;
/** The runs that used a skill and were judged last, by when: in a space, by when it said so, and before that was kept, first. */
const lately = (what: string) => `(SELECT ${what} FROM (SELECT reached FROM (
  SELECT r.reached, r.judged_at AS at, r.row AS o FROM run_skills u JOIN runs r ON r.row = u.run WHERE u.skill = s.row AND r.reached IS NOT NULL
  UNION ALL SELECT u.reached, coalesce(u.at, 0), u.rowid FROM space_uses u WHERE u.skill = s.row) ORDER BY at DESC, o DESC LIMIT ${LATELY}))`;
/** A skill that is active and does not serve: of all its judged runs, or of the last. */
const IS_FAILING = `state = 'active' AND ((failed >= ${FAILING} AND failed > reached) OR late - late_reached >= ${FAILING})`;
/** The skills with their record. What is stored as waiting is on trial until it served: read from the verdicts, which may change. */
const SKILLS = `(SELECT row, name, version, actor, at, use_when, how, avoid, audience, runs, reviewed_by, reviewed_at, review_reason, reached, failed, unjudged, late, late_reached,
  CASE WHEN stored <> 'waiting' OR reached > 0 THEN stored WHEN failed >= ${TRIES} THEN 'dropped' ELSE 'trial' END AS state
  FROM (SELECT s.*, s.state AS stored, ${uses("reached = 1")} + ${usesInSpaces("reached = 1")} AS reached, ${uses("reached = 0")} + ${usesInSpaces("reached = 0")} AS failed, ${uses("reached IS NULL")} AS unjudged,
    ${lately("count(*)")} AS late, ${lately("coalesce(sum(reached), 0)")} AS late_reached FROM skills s))`;
/** Its author is trying it. */
const TRIED = "state IN ('trial', 'waiting') AND actor = ?";

/** Who reads, and of what type they are. */
export interface Reader {
  id: string;
  type: string | null;
}

export const readerOf = (sql: Sql, id: string, now: number): Reader => {
  const life = lifetime(sql, id);
  return { id, type: life !== null && life.valid_from <= now && now < life.valid_to ? life.type : null };
};

const isFor = (r: Reader) =>
  ["EXISTS (SELECT 1 FROM json_each(audience) a WHERE a.value = '*' OR a.value = ? OR (a.type = 'object' AND json_extract(a.value, '$.type') = ?))", r.id, r.type ?? ""] as const;

export function getSkill(sql: Sql, id: string): Skill | null {
  const row = sql.all<SkillRow>(`SELECT * FROM ${SKILLS} WHERE row = ?`, rowOfSkill(id))[0];
  return row === undefined ? null : toSkill(sql, row);
}

/** `seen`: whether the one who proposes may see a run. */
export function proposeSkill(sql: Sql, p: ProposeSkill, now: number, seen: (run: string) => boolean): Skill {
  const unknown = p.runs?.find((id) => !seen(id));
  if (unknown !== undefined) throw new Rejected("request", `no run "${unknown}"`);
  const [when, how] = [withoutSecrets(p.when), withoutSecrets(p.how)];
  const avoid = p.avoid === undefined ? null : withoutSecrets(p.avoid);
  const audience = canonical(p.for)!;
  const [forThem, ...whom] = isFor(readerOf(sql, p.actor, now));
  const same = sql.all<SkillRow>(
    // What another tries, or what is for others, is not theirs to see: they try it too.
    `SELECT * FROM ${SKILLS} WHERE name = ? AND use_when = ? AND how = ? AND avoid IS ? AND audience = ? AND (actor = ? OR state NOT IN ('trial', 'waiting', 'active') OR (state = 'active' AND ${forThem}))
     ORDER BY state = 'active' DESC, state IN ('trial', 'waiting') DESC, row LIMIT 1`,
    p.name, when, how, avoid, audience, p.actor, ...whom,
  )[0];
  if (same !== undefined) {
    if (["trial", "waiting", "active"].includes(same.state)) return toSkill(sql, same);
    // What a person said no to, or what did not serve, is not asked again word for word.
    throw new Rejected("request", `this very skill is ${same.state}, as "${idOf(same.row)}"${same.review_reason === null ? "" : `: ${same.review_reason}`}`);
  }
  const row = sql.all<{ row: number }>(
    `INSERT INTO skills (name, version, actor, at, use_when, how, avoid, audience, runs, state)
     VALUES (?1, (SELECT coalesce(max(version), 0) + 1 FROM skills WHERE name = ?1), ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'waiting') RETURNING row`,
    p.name, p.actor, now, when, how, avoid, audience, JSON.stringify([...new Set(p.runs ?? [])]),
  )[0].row;
  const text = `${p.name.replace(/[_-]+/g, " ")}\n${when}`;
  sql.run("INSERT INTO skill_text (rowid, text) VALUES (?, ?)", row, text);
  toIndex(sql, idOf(row), text);
  return getSkill(sql, idOf(row))!;
}

/** The skill that is to be reviewed, if this one may at all. `untried`: whether they may approve one that never served. */
export function reviewable(sql: Sql, r: ReviewSkill, untried: boolean): Skill {
  const skill = getSkill(sql, r.id);
  if (skill === null) throw new Rejected("request", `no skill "${r.id}"`);
  if (r.approve && skill.by === r.actor) throw new Rejected("request", "nobody approves a skill of their own");
  if (r.approve ? skill.state === "active" : ["refused", "retired", "replaced"].includes(skill.state)) throw new Rejected("request", `the skill "${r.id}" is ${skill.state}`);
  if (r.approve && !untried && skill.record.reached === 0) {
    throw new Rejected("request", `no run that used the skill "${r.id}" was judged to have reached its goal`);
  }
  return skill;
}

export function reviewed(sql: Sql, skill: Skill, r: Omit<ReviewSkill, "id">, now: number): void {
  if (r.approve) sql.run("UPDATE skills SET state = 'replaced' WHERE name = ? AND state = 'active'", skill.name);
  const state: SkillState = r.approve ? "active" : skill.state === "active" ? "retired" : "refused";
  sql.run(
    "UPDATE skills SET state = ?, reviewed_by = ?, reviewed_at = ?, review_reason = ? WHERE row = ?",
    state, r.actor, now, r.reason === undefined ? null : withoutSecrets(r.reason), rowOfSkill(skill.id),
  );
}

/** The skill an actor may use, by its id or name: their own on trial before the active one. */
export function skillFor(sql: Sql, u: Pick<UseSkill, "actor" | "id">, now: number): Skill | null {
  const [test, ...args] = isFor(readerOf(sql, u.actor, now));
  const row = sql.all<SkillRow>(
    `SELECT * FROM ${SKILLS} WHERE (row = ? OR name = ?) AND ((state = 'active' AND ${test}) OR (${TRIED}))
     ORDER BY row = ? DESC, state = 'active', version DESC`,
    rowOfSkill(u.id), u.id, ...args, u.actor, rowOfSkill(u.id),
  )[0];
  return row === undefined ? null : toSkill(sql, row);
}

/** What an actor may use: their own on trial, and the active ones that none of these hides. `but`: none of these names. One more than `OFFER_ALL` at most. */
export function usable(sql: Sql, actor: string, but: string[], now: number): Skill[] {
  const [test, ...args] = isFor(readerOf(sql, actor, now));
  return sql.all<SkillRow>(
    `SELECT * FROM ${SKILLS} WHERE ((${TRIED}) OR (state = 'active' AND ${test} AND name NOT IN (SELECT name FROM ${SKILLS} WHERE ${TRIED})))
     AND name NOT IN (SELECT value FROM json_each(?)) ORDER BY name, version DESC LIMIT ?`,
    actor, ...args, actor, JSON.stringify(but), OFFER_ALL + 1,
  ).map((r) => toSkill(sql, r));
}

/** Gives a skill to a run, whose verdict then counts for it. `common`: the skill of the common memory that a space was given, if it has none of its own. */
export function useSkill(sql: Sql, u: UseSkill, now: number, common: Skill | null = null): Skill {
  const run = openRun(sql, u.run, u.actor);
  const own = skillFor(sql, u, now);
  if (own !== null) {
    sql.run("INSERT OR IGNORE INTO run_skills (skill, run) VALUES (?, ?)", rowOfSkill(own.id), rowOf(run.id));
    return getSkill(sql, own.id)!;
  }
  if (common === null) throw new Rejected("request", `no active skill "${u.id}" for "${u.actor}", nor one of their own on trial`);
  sql.run("INSERT OR IGNORE INTO common_used (run, skill) VALUES (?, ?)", rowOf(run.id), common.id);
  return fromCommon(common);
}

/** A skill of the common memory, as a space names it. */
export const fromCommon = (skill: Skill): Skill => ({ ...skill, id: elsewhere(COMMON, skill.id) });

export const skillsOf = (sql: Sql, run: string): string[] => [
  ...sql.all<{ skill: number }>("SELECT skill FROM run_skills WHERE run = ? ORDER BY skill", rowOf(run)).map((r) => idOf(r.skill)),
  ...usedCommon(sql, rowOf(run)).map((id) => elsewhere(COMMON, id)),
];

/** How many wait for a person. */
export const countProposed = (sql: Sql): number => sql.all<{ n: number }>(`SELECT count(*) AS n FROM ${SKILLS} WHERE state = 'waiting'`)[0].n;

/** `reader`: only the active skills for this actor, and those it proposed. `own`: whose skills on trial are given too. `ids`: only of these. */
export function listSkills(sql: Sql, q: SkillsQuery, reader?: Reader, own?: string, ids?: string[]): Skill[] {
  const tests: string[] = [];
  const args: (string | number)[] = [];
  const test = (t: string, ...a: (string | number)[]) => {
    tests.push(t);
    args.push(...a);
  };
  let from = SKILLS;
  let order = "name, version DESC";
  if (q.like !== undefined) {
    const match = matching(q.like);
    if (match === null) return [];
    from = `skill_text JOIN ${SKILLS} ON row = skill_text.rowid`;
    test("skill_text MATCH ?", match);
    // The better the match the lower is bm25. One that was never judged counts as one that serves half of the time.
    order = "bm25(skill_text) * (reached + 1.0) / (reached + failed + 2.0), row DESC";
  }
  const state = q.state ?? "active";
  if (q.state === undefined && own !== undefined) {
    test(`((${TRIED}) OR (state = 'active' AND name NOT IN (SELECT name FROM ${SKILLS} WHERE ${TRIED})))`, own, own);
  } else if (state === "failing") test(IS_FAILING);
  else if (state !== "any") test("state = ?", state);
  if (q.name !== undefined) test("name = ?", q.name);
  if (ids !== undefined) test("row IN (SELECT value FROM json_each(?))", JSON.stringify(ids.map(rowOfSkill)));
  if (reader !== undefined) {
    const [t, ...a] = isFor(reader);
    test(`(actor = ? OR (state = 'active' AND ${t}))`, reader.id, ...a);
  }
  const where = tests.length === 0 ? "" : ` WHERE ${tests.join(" AND ")}`;
  return sql.all<SkillRow>(`SELECT * FROM ${from}${where} ORDER BY ${order} LIMIT ?`, ...args, q.limit ?? 100).map((r) => toSkill(sql, r));
}
