// The tables of a shard, and how a store that an older version of TeslaDB
// wrote becomes one of this version. A store has the number of its version in
// `about`. A new one is made as version 1 and takes every step too, so that a
// store is the same whether it is new or old.

import { hasTables } from "./spaces";
import { END, type Sql } from "./sql";

/** What a store says that cannot be opened begins so. */
export const UNFIT = "the store of this shard";

/**
 * The steps from a version to the next: the first leads from 1 to 2. To change
 * a table, or what is kept as JSON in one, add a step at the end, with a test.
 * A step that was released is never changed: some stores have taken it.
 */
export const STEPS: ((sql: Sql) => void)[] = [
  // 2: what is kept of an erasure: see erase.ts.
  (sql) => {
    sql.run(`CREATE TABLE erased (
     id TEXT PRIMARY KEY, at INTEGER NOT NULL, action_id TEXT NOT NULL, by TEXT NOT NULL, reason TEXT NOT NULL,
     about TEXT NOT NULL, facts TEXT NOT NULL, claims TEXT NOT NULL, sources TEXT NOT NULL, places TEXT NOT NULL)`);
  },
  // 3: when a space said how a run did with a common skill, for what a skill did lately: see skills.ts. Unknown for what was said before.
  (sql) => {
    sql.run("ALTER TABLE space_uses ADD COLUMN at INTEGER");
  },
];

const versionOf = (sql: Sql): number | undefined => {
  if (!hasTables(sql)) return undefined;
  const row = sql.all<{ value: string }>("SELECT value FROM about WHERE name = 'version'")[0];
  if (row === undefined) return undefined;
  if (!/^[1-9]\d{0,8}$/.test(row.value)) throw new Error(`${UNFIT} is of version "${row.value}", which is none`);
  return Number(row.value);
};

/** Makes the tables, or brings them to this version: all the steps, or if one fails none. It throws if it cannot. */
export function migrate(sql: Sql, transaction: (body: () => void) => void, steps = STEPS): void {
  const latest = steps.length + 1;
  const found = versionOf(sql);
  if (found === latest) return;
  if (found !== undefined && found > latest) throw new Error(`${UNFIT} is of version ${found}, and this TeslaDB knows ${latest} at most: run a newer one`);
  transaction(() => {
    if (found === undefined) makeFirst(sql);
    for (let version = found ?? 1; version < latest; version++) {
      try {
        steps[version - 1](sql);
      } catch (e) {
        throw new Error(`${UNFIT} could not be brought to version ${version + 1}, and is as it was: ${e instanceof Error ? e.message : String(e)}`);
      }
    }
    sql.run("INSERT OR REPLACE INTO about (name, value) VALUES ('version', ?)", String(latest));
  });
}

/** Makes what is missing of version 1. A store from before there were versions is of version 1 if what it has is the same. */
function makeFirst(sql: Sql): void {
  const has = new Map(sql.all<{ name: string; sql: string }>("SELECT name, sql FROM sqlite_master WHERE sql IS NOT NULL").map((r) => [r.name, plain(r.sql)]));
  for (const statement of SCHEMA) {
    const name = /IF NOT EXISTS (\w+)/.exec(statement)![1];
    const had = has.get(name);
    if (had !== undefined && had !== plain(statement)) throw new Error(`${UNFIT} is from before there were versions, and its "${name}" is of another shape: it cannot be brought to this version`);
    sql.run(statement);
  }
}

const plain = (statement: string) => statement.replace("IF NOT EXISTS ", "").replace(/\s+/g, " ");

/** Version 1. It is never changed: see STEPS. */
export const SCHEMA = [
  `CREATE TABLE IF NOT EXISTS txs (
     tx INTEGER PRIMARY KEY, at INTEGER NOT NULL, kind TEXT NOT NULL)`,

  // The ontology: data of the shard.
  `CREATE TABLE IF NOT EXISTS types (
     name TEXT PRIMARY KEY, tx INTEGER NOT NULL)`,
  `CREATE TABLE IF NOT EXISTS predicates (
     name TEXT PRIMARY KEY, domain TEXT NOT NULL, kind TEXT NOT NULL,
     range TEXT, cardinality TEXT NOT NULL, search INTEGER NOT NULL DEFAULT 0, tx INTEGER NOT NULL)`,
  // A lifecycle: the transitions a predicate's value may make. States are
  // JSON text; 'null' is the state of having none yet.
  `CREATE TABLE IF NOT EXISTS transitions (
     predicate TEXT NOT NULL, from_state TEXT NOT NULL, to_state TEXT NOT NULL,
     PRIMARY KEY (predicate, from_state, to_state))`,

  // The events that make facts, with transaction time as the policies have.
  `CREATE TABLE IF NOT EXISTS events (
     name TEXT NOT NULL, def TEXT NOT NULL,
     tx_from INTEGER NOT NULL, tx_to INTEGER NOT NULL,
     PRIMARY KEY (name, tx_from))`,

  // What is said of types, and the paths, with transaction time in the same way.
  `CREATE TABLE IF NOT EXISTS definitions (
     kind TEXT NOT NULL, name TEXT NOT NULL, def TEXT NOT NULL,
     tx_from INTEGER NOT NULL, tx_to INTEGER NOT NULL,
     PRIMARY KEY (kind, name, tx_from))`,

  // An entity has two times as a fact has: it exists from valid_from until
  // valid_to, and that is believed from tx_from until tx_to.
  `CREATE TABLE IF NOT EXISTS entities (
     row INTEGER PRIMARY KEY,
     id TEXT NOT NULL, type TEXT NOT NULL,
     valid_from INTEGER NOT NULL, valid_to INTEGER NOT NULL,
     tx_from INTEGER NOT NULL, tx_to INTEGER NOT NULL)`,
  `CREATE INDEX IF NOT EXISTS entities_id ON entities (id, tx_to)`,
  `CREATE INDEX IF NOT EXISTS entities_type ON entities (type, tx_to)`,

  // The fact log, with two times. A row is believed from tx_from until tx_to,
  // and says the fact held from valid_from until valid_to. Rows are never
  // deleted and only tx_to is ever changed, once.
  `CREATE TABLE IF NOT EXISTS facts (
     row INTEGER PRIMARY KEY,
     fact_id TEXT NOT NULL,
     subject TEXT NOT NULL, predicate TEXT NOT NULL, value TEXT NOT NULL,
     valid_from INTEGER NOT NULL, valid_to INTEGER NOT NULL,
     tx_from INTEGER NOT NULL, tx_to INTEGER NOT NULL,
     source TEXT)`,
  `CREATE INDEX IF NOT EXISTS facts_subject ON facts (subject, predicate, tx_to, valid_from)`,
  `CREATE INDEX IF NOT EXISTS facts_value ON facts (predicate, value, tx_to)`,
  `CREATE INDEX IF NOT EXISTS facts_source ON facts (source) WHERE source IS NOT NULL`,
  `CREATE INDEX IF NOT EXISTS facts_id ON facts (fact_id)`,
  // One value of a predicate of many, as believed now, by valid time.
  `CREATE INDEX IF NOT EXISTS facts_now_value ON facts (subject, predicate, value, valid_from) WHERE tx_to = ${END}`,

  // What was said and is not vouched for: see claims.ts. Never read as a fact.
  `CREATE TABLE IF NOT EXISTS claims (
     id TEXT PRIMARY KEY,
     subject TEXT NOT NULL, predicate TEXT NOT NULL, value TEXT NOT NULL,
     valid_from INTEGER NOT NULL, valid_to INTEGER NOT NULL,
     evidence TEXT, mentions TEXT, state TEXT NOT NULL, waits_for TEXT NOT NULL,
     tx INTEGER NOT NULL, source TEXT,
     decided_tx INTEGER, decided_by TEXT, fact_ids TEXT)`,
  `CREATE INDEX IF NOT EXISTS claims_state ON claims (state, subject, predicate)`,
  `CREATE INDEX IF NOT EXISTS claims_source ON claims (source) WHERE source IS NOT NULL`,
  `CREATE INDEX IF NOT EXISTS claims_decided ON claims (decided_by) WHERE decided_by IS NOT NULL`,

  // The keyword index: the text of every fact of a predicate that is
  // searched, written in the transaction that writes the fact. A row stays
  // when its fact is corrected; what search finds is checked against the log.
  `CREATE VIRTUAL TABLE IF NOT EXISTS fact_text USING fts5(text, fact_id UNINDEXED, tokenize = 'porter unicode61')`,
  // The facts, messages, runs and skills whose text is still to be embedded and sent to the vector index.
  `CREATE TABLE IF NOT EXISTS outbox (fact_id TEXT PRIMARY KEY, text TEXT NOT NULL)`,
  // Those the embedder did not take, how often, and why.
  `CREATE TABLE IF NOT EXISTS embed_tries (id TEXT PRIMARY KEY, tries INTEGER NOT NULL, error TEXT NOT NULL)`,
  // The vector index of a shard that has none outside: see vectors.ts.
  `CREATE TABLE IF NOT EXISTS vectors (fact_id TEXT PRIMARY KEY, data BLOB NOT NULL)`,

  // What each token may do: see tokens.ts. Not the tokens themselves.
  `CREATE TABLE IF NOT EXISTS tokens (
     id TEXT PRIMARY KEY, name TEXT NOT NULL, actor TEXT NOT NULL, methods TEXT NOT NULL, reads TEXT NOT NULL, spaces TEXT NOT NULL,
     created_at INTEGER NOT NULL, expires_at INTEGER, revoked_at INTEGER)`,

  // What waits for a person, and the approvals that stand: see approvals.ts.
  `CREATE TABLE IF NOT EXISTS waiting (
     action_id TEXT PRIMARY KEY, at INTEGER NOT NULL, request TEXT NOT NULL, deciders TEXT NOT NULL, plan TEXT,
     decided_at INTEGER, decided_by TEXT, approved INTEGER, reason TEXT)`,
  `CREATE INDEX IF NOT EXISTS waiting_open ON waiting (at) WHERE decided_at IS NULL`,
  `CREATE TABLE IF NOT EXISTS approvals (
     id TEXT PRIMARY KEY, actor TEXT NOT NULL, action TEXT NOT NULL, request TEXT NOT NULL,
     any_of TEXT NOT NULL, at_most TEXT NOT NULL, until INTEGER NOT NULL, uses INTEGER, used INTEGER NOT NULL DEFAULT 0,
     given_by TEXT NOT NULL, created_at INTEGER NOT NULL, revoked_at INTEGER)`,
  `CREATE INDEX IF NOT EXISTS approvals_of ON approvals (actor, action)`,
  `CREATE TABLE IF NOT EXISTS unclear (
     id TEXT PRIMARY KEY, at INTEGER NOT NULL, actor TEXT NOT NULL, message TEXT NOT NULL,
     claim TEXT NOT NULL, fields TEXT NOT NULL, same TEXT NOT NULL UNIQUE,
     settled_at INTEGER, settled_by TEXT, claim_id TEXT)`,
  `CREATE INDEX IF NOT EXISTS unclear_open ON unclear (at) WHERE settled_at IS NULL`,
  `CREATE INDEX IF NOT EXISTS unclear_claim ON unclear (claim_id) WHERE claim_id IS NOT NULL`,

  // What agents did to reach their goals: see runs.ts.
  `CREATE TABLE IF NOT EXISTS runs (
     row INTEGER PRIMARY KEY, actor TEXT NOT NULL, goal TEXT NOT NULL, parent INTEGER,
     started_at INTEGER NOT NULL, last_at INTEGER NOT NULL, ended_at INTEGER, result TEXT, reason TEXT,
     reached INTEGER, judged_by TEXT, judged_reason TEXT, judged_at INTEGER,
     steps INTEGER NOT NULL DEFAULT 0, errors INTEGER NOT NULL DEFAULT 0, ms INTEGER NOT NULL DEFAULT 0,
     tokens_in INTEGER NOT NULL DEFAULT 0, tokens_out INTEGER NOT NULL DEFAULT 0, cost REAL NOT NULL DEFAULT 0)`,
  `CREATE INDEX IF NOT EXISTS runs_actor ON runs (actor)`,
  `CREATE INDEX IF NOT EXISTS runs_parent ON runs (parent) WHERE parent IS NOT NULL`,
  `CREATE TABLE IF NOT EXISTS steps (
     run INTEGER NOT NULL, n INTEGER NOT NULL, at INTEGER NOT NULL, tool TEXT NOT NULL,
     input TEXT, output TEXT, error TEXT, ms INTEGER, tokens_in INTEGER, tokens_out INTEGER, cost REAL, action_id TEXT, ref TEXT,
     PRIMARY KEY (run, n))`,
  `CREATE VIRTUAL TABLE IF NOT EXISTS run_text USING fts5(text, tokenize = 'porter unicode61')`,

  // How things are done well, and the runs that used it: see skills.ts.
  `CREATE TABLE IF NOT EXISTS skills (
     row INTEGER PRIMARY KEY, name TEXT NOT NULL, version INTEGER NOT NULL, actor TEXT NOT NULL, at INTEGER NOT NULL,
     use_when TEXT NOT NULL, how TEXT NOT NULL, avoid TEXT, audience TEXT NOT NULL, runs TEXT NOT NULL,
     state TEXT NOT NULL, reviewed_by TEXT, reviewed_at INTEGER, review_reason TEXT,
     UNIQUE (name, version))`,
  `CREATE TABLE IF NOT EXISTS run_skills (
     skill INTEGER NOT NULL, run INTEGER NOT NULL, PRIMARY KEY (skill, run))`,
  `CREATE INDEX IF NOT EXISTS run_skills_run ON run_skills (run)`,
  `CREATE VIRTUAL TABLE IF NOT EXISTS skill_text USING fts5(text, tokenize = 'porter unicode61')`,

  // What was said: see sessions.ts.
  `CREATE TABLE IF NOT EXISTS sessions (
     row INTEGER PRIMARY KEY, id TEXT NOT NULL, actor TEXT NOT NULL, other TEXT,
     started_at INTEGER NOT NULL, last_at INTEGER NOT NULL, messages INTEGER NOT NULL DEFAULT 0,
     summary TEXT, summary_to INTEGER NOT NULL DEFAULT 0, UNIQUE (actor, id))`,
  `CREATE TABLE IF NOT EXISTS messages (
     row INTEGER PRIMARY KEY, session INTEGER NOT NULL, n INTEGER NOT NULL, at INTEGER NOT NULL,
     role TEXT NOT NULL, sender TEXT, text TEXT NOT NULL, UNIQUE (session, n))`,
  `CREATE VIRTUAL TABLE IF NOT EXISTS message_text USING fts5(text, tokenize = 'porter unicode61')`,

  // Which entities were made one, with the names they went by, and which are
  // two whatever it looks like: see merge.ts.
  `CREATE TABLE IF NOT EXISTS merged (id TEXT PRIMARY KEY, into_id TEXT NOT NULL, names TEXT NOT NULL, tx INTEGER NOT NULL)`,
  // `merged` leads to what an id is now, and the steps to what it was between two merges.
  `CREATE TABLE IF NOT EXISTS merge_steps (id TEXT PRIMARY KEY, into_id TEXT NOT NULL, tx INTEGER NOT NULL, until INTEGER NOT NULL DEFAULT ${END})`,
  // An old id that a shared entity took: what was written of it before the transaction is of the one it was merged into.
  `CREATE TABLE IF NOT EXISTS given_up (id TEXT PRIMARY KEY, into_id TEXT NOT NULL, names TEXT NOT NULL, tx INTEGER NOT NULL)`,
  `CREATE INDEX IF NOT EXISTS merged_into ON merged (into_id)`,
  `CREATE TABLE IF NOT EXISTS apart (a TEXT NOT NULL, b TEXT NOT NULL, PRIMARY KEY (a, b))`,

  // Spaces: see spaces.ts. Of every shard: what it is, and what all spaces must
  // know. A space keeps of that what it has done, and why it could not.
  `CREATE TABLE IF NOT EXISTS about (name TEXT PRIMARY KEY, value TEXT NOT NULL)`,
  `CREATE TABLE IF NOT EXISTS base (n INTEGER PRIMARY KEY, kind TEXT NOT NULL, body TEXT NOT NULL, error TEXT)`,
  // Of the common memory: the spaces, and how its skills did in them.
  `CREATE TABLE IF NOT EXISTS spaces (space TEXT PRIMARY KEY, opened_at INTEGER NOT NULL, waiting INTEGER NOT NULL DEFAULT 0, deleting INTEGER NOT NULL DEFAULT 0)`,
  // The entities that were shared with all spaces.
  `CREATE TABLE IF NOT EXISTS shared (id TEXT PRIMARY KEY)`,
  `CREATE TABLE IF NOT EXISTS space_uses (
     skill INTEGER NOT NULL, space TEXT NOT NULL, run TEXT NOT NULL, reached INTEGER NOT NULL, PRIMARY KEY (skill, space, run))`,
  `CREATE INDEX IF NOT EXISTS space_uses_space ON space_uses (space)`,
  // Of a space: the common skills its runs used.
  `CREATE TABLE IF NOT EXISTS common_used (run INTEGER NOT NULL, skill TEXT NOT NULL, PRIMARY KEY (run, skill))`,

  // The answers to requests that came with a key: see Memory.once.
  `CREATE TABLE IF NOT EXISTS answers (
     key TEXT PRIMARY KEY, request TEXT NOT NULL, answer TEXT NOT NULL, at INTEGER NOT NULL)`,
  `CREATE INDEX IF NOT EXISTS answers_at ON answers (at)`,

  // Policies have transaction time too, so a decision can be read against
  // the rules that stood when it was made.
  `CREATE TABLE IF NOT EXISTS policies (
     id TEXT NOT NULL, action TEXT NOT NULL, effect TEXT NOT NULL, conditions TEXT NOT NULL,
     grants TEXT NOT NULL,
     tx_from INTEGER NOT NULL, tx_to INTEGER NOT NULL,
     PRIMARY KEY (id, tx_from))`,
  `CREATE INDEX IF NOT EXISTS policies_now ON policies (action) WHERE tx_to = ${END}`,

  `CREATE TABLE IF NOT EXISTS actions (
     id TEXT PRIMARY KEY, tx INTEGER NOT NULL, at INTEGER NOT NULL,
     actor TEXT NOT NULL, action TEXT NOT NULL, target TEXT, params TEXT NOT NULL,
     decision TEXT NOT NULL, policy TEXT, reason TEXT NOT NULL,
     outcome TEXT NOT NULL, error TEXT)`,
  `CREATE TABLE IF NOT EXISTS jobs (
     id TEXT PRIMARY KEY, tx INTEGER NOT NULL, action_id TEXT NOT NULL,
     kind TEXT NOT NULL, payload TEXT NOT NULL, run_at INTEGER NOT NULL,
     state TEXT NOT NULL, attempts INTEGER NOT NULL DEFAULT 0, error TEXT, done_tx INTEGER)`,
  `CREATE INDEX IF NOT EXISTS jobs_due ON jobs (state, run_at)`,
  `CREATE INDEX IF NOT EXISTS jobs_action ON jobs (action_id)`,
];
