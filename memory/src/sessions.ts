import { withoutSecrets } from "./runs";
import { matching, toIndex, tokens } from "./search";
import { Rejected, type Sql } from "./sql";

// What was said: sessions and their messages, the short memory of an agent
// and, once they are over, its record of old talks. A session belongs to one
// actor and is with one other, and what was said with one is never brought up
// with another.

export interface MessageInput {
  role: "user" | "assistant";
  text: string;
  /** Who said it, if the role does not tell. */
  from?: string;
  /** When. Default: now. */
  at?: number;
}

export interface AddMessages {
  actor: string;
  /** Your own id for the session. The first message begins it. */
  session: string;
  /** With whom it is, as a customer. Set when it begins, and never another. */
  with?: string;
  messages: MessageInput[];
}

export interface Summarize {
  actor: string;
  session: string;
  /** The last message the summary covers. */
  upTo: number;
  /** All that is to be known of the messages so far, with what an earlier summary said. */
  text: string;
}

export interface ToSummarize {
  actor: string;
  session: string;
  /** The last message the summary is to cover, as `compact` says. */
  upTo: number;
  /** The most tokens of one part, but for a single message that is longer. Default: 30,000. */
  budget?: number;
}

export interface SummaryPart {
  /** The earlier summary, and what was said since: all the new summary must stand for. */
  text: string;
  /** What to call `summarize` with: the last message in `text`. */
  upTo: number;
  tokens: number;
  /** Messages for the next part, once this one is summarized. */
  left: number;
}

export interface Session {
  id: string;
  actor: string;
  with: string | null;
  startedAt: number;
  lastAt: number;
  /** How many messages it has. */
  messages: number;
  summary: { upTo: number; text: string } | null;
}

export interface Message {
  n: number;
  at: number;
  role: "user" | "assistant";
  from: string | null;
  text: string;
}

export interface SessionQuery {
  id: string;
  /** Whose session. Default: the one who reads. */
  actor?: string;
  after?: number;
  limit?: number;
}

export interface SessionsQuery {
  actor?: string;
  with?: string;
  limit?: number;
}

interface SessionRow {
  row: number;
  id: string;
  actor: string;
  other: string | null;
  started_at: number;
  last_at: number;
  messages: number;
  summary: string | null;
  summary_to: number;
}

const toSession = (r: SessionRow): Session => ({
  id: r.id,
  actor: r.actor,
  with: r.other,
  startedAt: r.started_at,
  lastAt: r.last_at,
  messages: r.messages,
  summary: r.summary === null ? null : { upTo: r.summary_to, text: r.summary },
});

const rowOf = (sql: Sql, actor: string, id: string): SessionRow | undefined =>
  sql.all<SessionRow>("SELECT * FROM sessions WHERE actor = ? AND id = ?", actor, id)[0];

export function getSession(sql: Sql, actor: string, id: string): Session | null {
  const row = rowOf(sql, actor, id);
  return row === undefined ? null : toSession(row);
}

export function addMessages(sql: Sql, a: AddMessages, now: number): Session {
  let s = rowOf(sql, a.actor, a.session);
  if (s === undefined) {
    sql.run("INSERT INTO sessions (id, actor, other, started_at, last_at) VALUES (?, ?, ?, ?, ?)", a.session, a.actor, a.with ?? null, now, now);
    s = rowOf(sql, a.actor, a.session)!;
  } else if (a.with !== undefined && a.with !== s.other) {
    throw new Rejected("request", `the session "${a.session}" is not with "${a.with}"`);
  }
  let n = s.messages;
  for (const m of a.messages) {
    const text = withoutSecrets(m.text);
    const { row } = sql.all<{ row: number }>(
      "INSERT INTO messages (session, n, at, role, sender, text) VALUES (?, ?, ?, ?, ?, ?) RETURNING row",
      s.row, ++n, m.at ?? now, m.role, m.from ?? null, text,
    )[0];
    // One that says nothing by itself, as "ok", is not worth finding.
    if (matching(text) === null) continue;
    sql.run("INSERT INTO message_text (rowid, text) VALUES (?, ?)", row, text);
    toIndex(sql, `m${row}`, text);
  }
  sql.run("UPDATE sessions SET messages = ?, last_at = ? WHERE row = ?", n, now, s.row);
  return getSession(sql, a.actor, a.session)!;
}

/** The tokens a message takes, with who said it. */
export const messageTokens = (m: { text: string }): number => tokens(m.text) + 4;

/** A summary of fewer letters than this says nothing, of more tokens than that or in place of one that said more: a model that answers "ok" would have all before it forgotten. */
const LEAST_SUMMARY = 40;
const WORTH_MORE = 1000;

const PART = 30_000;

/** What the next summary has to be made of, the earlier one first, so that nothing is left out unseen. */
export function toSummarize(sql: Sql, s: ToSummarize): SummaryPart {
  const before = checked(sql, s);
  const earlier = before.summary === null ? "" : `# Summary of what was said before\n${JSON.stringify(before.summary)}\n\n`;
  const budget = s.budget ?? PART;
  const lines: string[] = [];
  const heading = "# Said since\n";
  let spent = tokens(earlier + heading);
  let upTo = before.summary_to;
  // By a few at a time, as a session may be long and a part is not.
  fill: while (upTo < s.upTo) {
    for (const m of messagesOf(sql, s.actor, s.session, upTo, Math.min(100, s.upTo - upTo))) {
      const line = JSON.stringify({ n: m.n, at: new Date(m.at).toISOString(), from: m.from ?? m.role, text: m.text });
      const took = tokens(`${line}\n`);
      if (lines.length > 0 && spent + took > budget) break fill;
      lines.push(line);
      spent += took;
      upTo = m.n;
    }
  }
  return { text: `${earlier}${heading}${lines.join("\n")}`, upTo, tokens: spent, left: s.upTo - upTo };
}

/** The session a summary is of, if it may cover so much. */
function checked(sql: Sql, s: { actor: string; session: string; upTo: number }): SessionRow {
  const before = rowOf(sql, s.actor, s.session);
  if (before === undefined) throw new Rejected("request", `"${s.actor}" has no session "${s.session}"`);
  if (s.upTo > before.messages) throw new Rejected("request", `the session "${s.session}" has ${before.messages} messages`);
  if (s.upTo < before.summary_to) throw new Rejected("request", `the summary covers ${before.summary_to} messages already`);
  return before;
}

export function summarize(sql: Sql, s: Summarize): Session {
  const before = checked(sql, s);
  if (s.text.trim().length < LEAST_SUMMARY) {
    const { size } = sql.all<{ size: number }>("SELECT coalesce(sum(length(text)), 0) AS size FROM messages WHERE session = ? AND n > ? AND n <= ?", before.row, before.summary_to, s.upTo)[0];
    if ((before.summary?.trim().length ?? 0) >= LEAST_SUMMARY || size / 4 > WORTH_MORE) throw new Rejected("request", `a summary of ${LEAST_SUMMARY} letters at least is asked for so much: what is not in it is not seen again unless it is searched for`);
  }
  sql.run("UPDATE sessions SET summary = ?, summary_to = ? WHERE row = ?", withoutSecrets(s.text), s.upTo, before.row);
  return getSession(sql, s.actor, s.session)!;
}

export function listSessions(sql: Sql, q: SessionsQuery): Session[] {
  const tests = [...(q.actor === undefined ? [] : ["actor = ?"]), ...(q.with === undefined ? [] : ["other = ?"])];
  const args = [q.actor, q.with].filter((x) => x !== undefined);
  return sql
    .all<SessionRow>(`SELECT * FROM sessions${tests.length === 0 ? "" : ` WHERE ${tests.join(" AND ")}`} ORDER BY last_at DESC, row DESC LIMIT ?`, ...args, q.limit ?? 100)
    .map(toSession);
}

const MESSAGE = 'n, at, role, sender AS "from", text';

export function messagesOf(sql: Sql, actor: string, id: string, after: number, limit: number): Message[] {
  return sql.all<Message>(
    `SELECT ${MESSAGE} FROM messages WHERE session = (SELECT row FROM sessions WHERE actor = ? AND id = ?) AND n > ? ORDER BY n LIMIT ?`,
    actor, id, after, limit,
  );
}

/** The last messages of a session that no summary covers, the latest first. */
export const latest = (sql: Sql, actor: string, s: Session, limit: number): Message[] =>
  sql.all<Message>(
    `SELECT ${MESSAGE} FROM messages WHERE session = (SELECT row FROM sessions WHERE actor = ? AND id = ?) AND n > ? ORDER BY n DESC LIMIT ?`,
    actor, s.id, s.summary?.upTo ?? 0, limit,
  );

/** The sessions that were quiet since `until`, but not since before `since`, and have messages no summary covers, the latest first. */
export const quiet = (sql: Sql, actor: string | undefined, since: number, until: number): Session[] =>
  sql.all<SessionRow>(
    `SELECT * FROM sessions WHERE last_at BETWEEN ? AND ? AND messages > summary_to${actor === undefined ? "" : " AND actor = ?"} ORDER BY last_at DESC, row DESC`,
    since, until, ...(actor === undefined ? [] : [actor]),
  ).map(toSession);

export type Said = Message & { id: string; session: string };

/** What an actor's messages with one other say of a query: by words, and those of `ids`. With nobody named, those of sessions with nobody named. */
export function saidBefore(sql: Sql, actor: string, other: string | null, query: string, ids: string[], limit: number): { words: Said[]; named: Said[] } {
  const FROM = `SELECT 'm' || m.row AS id, s.id AS session, m.n, m.at, m.role, m.sender AS "from", m.text FROM messages m JOIN sessions s ON s.row = m.session`;
  const match = matching(query);
  const words = match === null ? [] : sql.all<Said>(
    `${FROM} JOIN message_text t ON t.rowid = m.row WHERE t.message_text MATCH ? AND s.actor = ? AND s.other IS ? ORDER BY bm25(message_text), m.row DESC LIMIT ?`,
    match, actor, other, limit,
  );
  const found = new Map(
    sql.all<Said>(`${FROM} WHERE m.row IN (SELECT value FROM json_each(?)) AND s.actor = ? AND s.other IS ?`, JSON.stringify(ids.map((id) => Number(id.slice(1)))), actor, other)
      .map((m) => [m.id, m]),
  );
  return { words, named: ids.flatMap((id) => found.get(id) ?? []) };
}
