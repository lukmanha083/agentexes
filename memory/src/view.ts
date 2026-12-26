import { exists, holds, wantedOf, type Condition, type ReadRule } from "./gate";
import { nowKnownAs, predicate, isPredicate } from "./ontology";
import { canonical, END, type Sql, type SqlValue } from "./sql";

// What an actor may read. The policies for the action "read" say it, and it is
// put under the queries, not after them: each table a query reads is replaced
// by the rows of it that the actor may see. So a limit, a walk of the graph or
// a name that is looked up meets nothing else, and no query can forget to ask.
//
// Rights are those of now, also over what was so before.

const NOW = (row: string, now: string) => `${row}.tx_to = ${END} AND ${row}.valid_from <= ${now} AND ${row}.valid_to > ${now}`;

/** The store as an actor sees it. For reading only: what is written is checked against all there is. */
export function view(sql: Sql, actor: string, headTx: number, now: number): Sql {
  const known: unknown[] = [];
  /** A value in the SQL: a place in one parameter, as the shard's SQL takes no more than a hundred. */
  const bind = (value: unknown) => `json_extract(?1, '$[${known.push(value) - 1}]')`;
  const at = bind(now);

  /** What an operand stands for. A read has no parameters. */
  const resolve = (o: unknown) => (o === "$actor" ? actor : typeof o === "string" && o.startsWith("$params.") ? null : o);

  /** A condition as SQL over the row whose subject is `id`. */
  const condition = (c: Condition, id: string): string => {
    const target = (operand: unknown) => operand === "$target";
    if (!target(c.subject) && !target(c.value)) {
      return holds(sql, c, resolve, headTx, now) ? "1" : "0";
    }
    if (c.subject.startsWith("$params.")) return "0";
    const subject = target(c.subject) ? id : bind(nowKnownAs(sql, resolve(c.subject) as string));
    const some = (test: string) =>
      `EXISTS (SELECT 1 FROM main.facts g WHERE g.subject = ${subject} AND g.predicate = ${bind(c.predicate)} AND ${NOW("g", at)}${test})`;
    const wanted = wantedOf(sql, c, resolve(c.value));
    // Values are kept as JSON, and compared so.
    const same = () => ` AND g.value = ${target(c.value) ? `json_quote(${id})` : bind(canonical(wanted) ?? "")}`;
    const compare = (op: string) =>
      typeof wanted === "number" ? some(` AND json_type(g.value) IN ('integer', 'real') AND json_extract(g.value, '$') ${op} ${bind(wanted)}`) : "0";
    switch (c.op) {
      case "exists":
        return some("");
      case "absent":
        return `NOT ${some("")}`;
      case "eq":
        return some(same());
      case "ne":
        return `NOT ${some(same())}`;
      case "in":
        return Array.isArray(wanted) ? some(` AND g.value IN (SELECT value FROM json_each(${bind(wanted.map(canonical))}))`) : "0";
      case "gt":
        return compare(">");
      case "gte":
        return compare(">=");
      case "lt":
        return compare("<");
      case "lte":
        return compare("<=");
    }
  };
  const all = (when: Condition[], id: string) => ["1", ...when.map((c) => condition(c, id))].join(" AND ");
  const any = (tests: string[]) => `(${["0", ...tests].join(" OR ")})`;

  const policies = exists(sql, actor, now)
    ? sql
        .all<{ effect: string; conditions: string; grants: string }>(
          `SELECT effect, conditions, grants FROM policies WHERE tx_to = ${END} AND action IN ('read', '*')`,
        )
        .map((p) => ({ effect: p.effect, when: JSON.parse(p.conditions) as Condition[], reads: (JSON.parse(p.grants) as { reads?: ReadRule[] }).reads ?? [] }))
    : [];

  const merged = sql.all("SELECT 1 FROM merged UNION ALL SELECT 1 FROM given_up LIMIT 1").length > 0;
  /** The rows a policy allows and none denies. `covers` says whether a rule is about the row, by its predicate. */
  const visible = (said: string, writtenAt: string, covers: (predicateName: string) => string) => {
    // What was said of an entity that was merged is as open as that which it is now.
    const id = merged
      ? `coalesce((SELECT m.into_id FROM main.merged m WHERE m.id = ${said}), (SELECT t.into_id FROM main.given_up t WHERE t.id = ${said} AND ${writtenAt} < t.tx), ${said})`
      : said;
    const grants = policies.filter((p) => p.effect === "allow" && p.reads.length > 0).map((p) => ({ when: all(p.when, id), reads: p.reads }));
    const of = (r: ReadRule) =>
      r.subject === "*" || r.subject === "$target" ? "1" : r.subject.startsWith("$params.") ? "0" : `${id} = ${bind(nowKnownAs(sql, resolve(r.subject) as string))}`;
    const allowed = any(grants.flatMap((g) => g.reads.map((r) => `(${of(r)} AND ${covers(r.predicate)} AND ${g.when})`)));
    const denied = any(policies.filter((p) => p.effect === "deny").map((p) => `(${all(p.when, id)})`));
    return `${allowed} AND NOT ${denied}`;
  };

  const named = (p: string) => `x.predicate = ${bind(p)}`;
  const own = `SELECT a.id FROM main.actions a WHERE a.actor = ${bind(actor)}`;
  const tables: Record<string, string> = {
    facts: visible("x.subject", "x.tx_from", (p) => (p === "*" ? "1" : named(p))),
    // To read something of an entity is to know that it is.
    entities: visible("x.id", "x.tx_from", (p) => (p === "*" ? "1" : isPredicate(sql, p) ? `x.type = ${bind(predicate(sql, p).domain)}` : "0")),
    // An event says things of others too, so it is read by its name only, as it is granted.
    claims: visible("x.subject", "x.tx", (p) => (p === "*" ? "x.predicate IN (SELECT name FROM predicates)" : named(p))),
    actions: `x.id IN (${own})`,
    jobs: `x.action_id IN (${own})`,
  };
  const values = JSON.stringify(known);

  return {
    limited: true,
    all: <T>(query: string, ...args: SqlValue[]) => {
      const read = Object.keys(tables).filter((t) => new RegExp(`\\b${t}\\b`).test(query));
      if (read.length === 0) return sql.all<T>(query, ...args);
      const rows = read.map((t) => `${t} AS (SELECT x.rowid AS rowid, x.* FROM main.${t} x WHERE ?1 IS NOT NULL AND ${tables[t]})`);
      return sql.all<T>(`WITH ${rows.join(", ")} ${query}`, values, ...args);
    },
    run: () => {
      throw new Error("a view is for reading");
    },
  };
}
