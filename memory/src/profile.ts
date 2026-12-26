import { COLUMNS, toFact, type Fact, type Row } from "./facts";
import type { Entity } from "./memory";
import { lifetime, typeDef } from "./ontology";
import { day, line, subjectText, tokens } from "./search";
import { canonical, END, type Sql } from "./sql";

// What is known of one entity: what is so now, what refers to it, and what
// was so until lately. Read from the facts at each call, with no model and no
// search, so it is never out of date and says nothing that is only claimed.

export interface ProfileInput {
  id: string;
  /** What ended after this time is told too. Default: 30 days ago. */
  since?: number;
  /** The most tokens of text, but for the first line, which is always there. Default: 1000. */
  budget?: number;
}

export interface Profile extends Entity {
  /** What is so now. Of a predicate of many the latest. `name`: that of the entity it refers to. */
  facts: (Fact & { name?: string })[];
  /** What refers to it, by predicate: how many there are, and the latest, the last first. */
  links: { predicate: string; count: number; latest: { id: string; name?: string; validFrom: number }[] }[];
  /** What was so and ended lately, the latest first. */
  ended: Fact[];
  /** All this as text for a model. */
  text: string;
  tokens: number;
  /** Facts, links and what ended that are in none of the above. */
  omitted: number;
}

const NOW = `tx_to = ${END} AND valid_from <= ? AND valid_to > ?`;
const MORE = "  more is known";
const LATELY = 30 * 24 * 60 * 60 * 1000;
const DEFAULT_BUDGET = 1000;
/** Of a predicate of many, of the entities that refer to it by one, and of what ended, how many are told. */
const FACTS = 5;
const LINKS = 3;
const ENDED = 10;

/** What an entity is called, if its type says by what. */
export function nameOf(sql: Sql, id: string, now: number): { name?: string } {
  const by = typeDef(sql, lifetime(sql, id)?.type ?? "")?.name;
  if (by === undefined) return {};
  const row = sql.all<{ value: string }>(`SELECT value FROM facts WHERE subject = ? AND predicate = ? AND ${NOW}`, id, by, now, now)[0];
  return row === undefined ? {} : { name: JSON.parse(row.value) as string };
}

/** In quotes if it could pass for more than one id, or for an id with its name. */
export const quoted = (text: string) => (/[,()"\n\r\u2028\u2029]|\band\b/.test(text) ? JSON.stringify(text) : text);
export const said = (id: string, name?: string) => (name === undefined ? quoted(id) : `${quoted(id)} (${quoted(name)})`);

export function profile(sql: Sql, { id, since, budget = DEFAULT_BUDGET }: ProfileInput, now: number): Profile | null {
  const e = lifetime(sql, id);
  if (e === null) return null;

  // In the order of what is told first: a name, what has one value, and of the rest the latest of each before the second of any.
  const held = sql.all<Row & { kind: string; many: number; nth: number; total: number }>(
    `SELECT * FROM (
       SELECT ${COLUMNS}, p.kind, p.cardinality = 'many' AS many,
         row_number() OVER (PARTITION BY predicate ORDER BY valid_from DESC, row DESC) AS nth, count(*) OVER (PARTITION BY predicate) AS total
       FROM facts JOIN predicates p ON p.name = predicate WHERE subject = ? AND ${NOW})
     WHERE nth <= ${FACTS} ORDER BY predicate <> ?, many, nth, predicate`,
    id, now, now, typeDef(sql, e.type)?.name ?? "",
  );
  const referring = sql.all<{ predicate: string; subject: string; valid_from: number; nth: number; total: number }>(
    `SELECT * FROM (
       SELECT predicate, subject, valid_from,
         row_number() OVER (PARTITION BY predicate ORDER BY valid_from DESC, row DESC) AS nth, count(*) OVER (PARTITION BY predicate) AS total
       FROM predicates p JOIN facts ON predicate = p.name WHERE p.kind = 'ref' AND value = ? AND ${NOW})
     WHERE nth <= ${LINKS} ORDER BY predicate, nth`,
    canonical(id), now, now,
  );
  // That a value was so before is no news if it is so again.
  const over = sql.all<Row & { kind: string; total: number }>(
    `SELECT ${COLUMNS}, (SELECT kind FROM predicates WHERE name = predicate) AS kind, count(*) OVER () AS total FROM facts
     WHERE subject = ? AND tx_to = ${END} AND valid_to > ? AND valid_to <= ?
       AND NOT EXISTS (SELECT 1 FROM facts g WHERE g.subject = facts.subject AND g.predicate = facts.predicate AND g.value = facts.value
         AND g.tx_to = ${END} AND g.valid_from <= ? AND g.valid_to > ?)
     ORDER BY valid_to DESC, row DESC LIMIT ${ENDED}`,
    id, since ?? now - LATELY, now, now, now,
  );

  const lives = e.valid_to <= now ? `, no more since ${day(e.valid_to)}` : e.valid_from > now ? `, not before ${day(e.valid_from)}` : "";
  const head = `${subjectText(id)} (${e.type}${lives})`;
  // Room is kept to say that not all is told, or a list that was cut would pass for the whole.
  let spent = tokens(`${head}\n`) + tokens(`${MORE}\n`);
  const facts: Profile["facts"] = [];
  const links: Profile["links"] = [];
  const lines: Record<"facts" | "links" | "ended", string[]> = { facts: [], links: [], ended: [] };
  /** Adds a line, if it fits. */
  const tell = (part: keyof typeof lines, text: string) => {
    const cost = tokens(`${text}\n`);
    if (spent + cost > budget) return false;
    spent += cost;
    lines[part].push(text);
    return true;
  };
  const tellFacts = (many: number) => {
    for (const row of held.filter((r) => r.many === many)) {
      const f = { ...toFact(row), ...(row.kind === "ref" && nameOf(sql, JSON.parse(row.value) as string, now)) };
      if (tell("facts", line(row.kind === "ref" ? { ...f, value: said(f.value as string, f.name) } : f))) facts.push(f);
    }
  };

  tellFacts(0);
  for (const { predicate, total: count } of referring.filter((r) => r.nth === 1)) {
    const latest = referring.filter((r) => r.predicate === predicate).map((r) => ({ id: r.subject, ...nameOf(sql, r.subject, now), validFrom: r.valid_from }));
    const more = count - latest.length;
    const list = latest.map((l) => `${said(l.id, l.name)}${l.validFrom > 0 ? ` (from ${day(l.validFrom)})` : ""}`).join(", ");
    if (tell("links", `  ${predicate} of${count > 1 ? ", the latest first" : ""}: ${list}${more === 0 ? "" : ` and ${more} more`}`)) links.push({ predicate, count, latest });
  }
  const ended = over.filter((row) => {
    const f = toFact(row);
    const value = row.kind === "ref" ? said(f.value as string) : f.value;
    return tell("ended", `  until ${day(f.validTo!)}, ${line({ ...f, value, validFrom: 0 }).trim()}`);
  }).map(toFact);
  tellFacts(1);

  const untold = [
    ...held.filter((r) => r.nth === 1).map((r) => [r.predicate, r.total - facts.filter((f) => f.predicate === r.predicate).length] as const),
    ...referring.filter((r) => r.nth === 1 && !links.some((l) => l.predicate === r.predicate)).map((r) => [`${r.predicate} of`, r.total] as const),
    ["what ended", (over[0]?.total ?? 0) - ended.length] as const,
  ].filter(([, count]) => count > 0);
  spent -= tokens(`${MORE}\n`);
  const which = `${MORE}, not told here: ${untold.map(([what, count]) => `${what} (${count})`).join(", ")}`;
  const more = untold.length === 0 ? [] : [spent + tokens(`${which}\n`) <= budget ? which : MORE];
  for (const l of more) spent += tokens(`${l}\n`);

  const all = [...held, ...referring].filter((r) => r.nth === 1).reduce((n, r) => n + r.total, over[0]?.total ?? 0);
  return {
    id: e.id, type: e.type, validFrom: e.valid_from, validTo: e.valid_to === END ? null : e.valid_to,
    facts, links, ended,
    text: [head, ...lines.facts, ...lines.links, ...lines.ended, ...more].join("\n"),
    tokens: spent,
    omitted: all - facts.length - links.reduce((n, l) => n + l.latest.length, 0) - ended.length,
  };
}
