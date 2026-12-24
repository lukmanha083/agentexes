/** The registry (specification §10.3): the namespace, its shards, its
 *  slot table, its modules and its deployments, in D1
 *  (`migrations/`). It is administrative: the gateway reads the slot
 *  table of it, from a copy in memory, for a name that comes from
 *  outside, and nothing between two actors reads it. The bootstrap of a
 *  release writes it. */

/** The one namespace of a Worker: a tenant has a Worker, and so a
 *  namespace of Durable Objects, of its own (D11). */
export const NAMESPACE = "default";

/** The slots of a namespace: a name hashes to one of these, the same
 *  for the whole life of the namespace. */
export const SLOTS = 4096;

/** How long the gateway uses its copy of the slot table before it asks
 *  whether the version is still the one: a new table is used by every
 *  isolate within this time. */
export const TABLE_AGE_MS = 30_000;

/** The most shards a deployment is written with. */
const MOST_SHARDS = 1024;

/** The name of the object of a shard, as the door takes it. */
const OBJECT = /^[a-z0-9_-]{1,64}$/;
const IDENTITY = /^[0-9a-f]{64}$/;

export interface ShardRow {
  name: string;
  number: number;
  config: Record<string, number>;
}

/** The slots `first` to `last` are on the shard `shard`. */
export interface Range {
  first: number;
  last: number;
  shard: number;
}

/** What a deployment is written with. */
export interface Wanted {
  shards: ShardRow[];
  slots: Range[];
  modules: string[];
}

/** What the registry has. */
export interface Registered extends Wanted {
  namespace: string;
  slot_count: number;
  table_version: number;
  release: number;
  deployments: { worker_version: string; release: number; table_version: number; at: number }[];
}

/** A deployment that is not written, and why. */
export class Refused extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}

/** The slot table as the gateway uses it. */
interface Table {
  version: number;
  /** The name of the object for each slot. */
  objects: string[];
}

/** The table of this isolate, and when it was last held against D1. */
let held: { table: Table | null; at: number } | null = null;

/** The slot of `name`: the top twelve bits of its SHA-256, which are not
 *  taken modulo the number of shards (§10.3). */
export async function slotOf(name: string): Promise<number> {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(name)));
  return (digest[0]! << 4) | (digest[1]! >> 4);
}

/** The name of the object of the shard that holds `name`, by the slot
 *  table; null for a namespace that was never written. One query of one
 *  row when the copy in memory is older than [`TABLE_AGE_MS`], and the
 *  table again only when its version has changed. */
export async function shardOf(db: D1Database, name: string): Promise<string | null> {
  const now = Date.now();
  if (held === null || now - held.at >= TABLE_AGE_MS) {
    const row = await db.prepare("SELECT table_version FROM namespaces WHERE name = ?1").bind(NAMESPACE).first<{ table_version: number }>();
    const version = row?.table_version ?? 0;
    if (held?.table?.version !== version) held = { table: version === 0 ? null : await table(db, version), at: now };
    else held.at = now;
  }
  return held.table?.objects[await slotOf(name)] ?? null;
}

/** Forgets the table of this isolate: the next name reads it again. */
export function forget(): void {
  held = null;
}

/** The slot table `version`, read in one transaction with the shards. */
async function table(db: D1Database, version: number): Promise<Table> {
  const [ranges, shards] = await db.batch<Range & { number: number; object: string }>([
    db.prepare("SELECT first, last, shard FROM slots WHERE namespace = ?1 AND version = ?2 ORDER BY first").bind(NAMESPACE, version),
    db.prepare("SELECT number, object FROM shards WHERE namespace = ?1").bind(NAMESPACE),
  ]);
  const named = new Map(shards!.results.map(({ number, object }) => [number, object]));
  const objects: string[] = [];
  for (const { first, last, shard } of ranges!.results) {
    const object = named.get(shard);
    if (first !== objects.length || last < first || last >= SLOTS || object === undefined) break;
    for (let slot = first; slot <= last; slot += 1) objects.push(object);
  }
  // The writer holds a table to this; rows that are not one were not
  // written by it.
  if (objects.length !== SLOTS) throw new Error(`the slot table ${version} of the registry does not cover the slots`);
  return { version, objects };
}

/** What the registry has; null for a namespace that was never written. */
export async function registered(db: D1Database): Promise<Registered | null> {
  const namespace = await db
    .prepare("SELECT slots, table_version, release FROM namespaces WHERE name = ?1")
    .bind(NAMESPACE)
    .first<{ slots: number; table_version: number; release: number }>();
  if (namespace === null) return null;
  const [shards, slots, modules, deployments] = await db.batch<Record<string, unknown>>([
    db.prepare("SELECT object, number, config FROM shards WHERE namespace = ?1 ORDER BY number").bind(NAMESPACE),
    db.prepare("SELECT first, last, shard FROM slots WHERE namespace = ?1 AND version = ?2 ORDER BY first").bind(NAMESPACE, namespace.table_version),
    db.prepare("SELECT identity FROM release_modules WHERE namespace = ?1 AND release = ?2 ORDER BY position").bind(NAMESPACE, namespace.release),
    db.prepare("SELECT worker_version, release, table_version, at FROM deployments WHERE namespace = ?1 ORDER BY id DESC LIMIT 5").bind(NAMESPACE),
  ]);
  return {
    namespace: NAMESPACE,
    slot_count: namespace.slots,
    table_version: namespace.table_version,
    release: namespace.release,
    shards: shards!.results.map((row) => ({
      name: row.object as string,
      number: row.number as number,
      config: JSON.parse(row.config as string) as Record<string, number>,
    })),
    slots: slots!.results as unknown as Range[],
    modules: modules!.results.map((row) => row.identity as string),
    deployments: deployments!.results as unknown as Registered["deployments"],
  };
}

/** Records a module file that was kept in R2 under `key`. */
export async function keep(db: D1Database, identity: string, bytes: number, key: string): Promise<void> {
  await db
    .prepare("INSERT OR IGNORE INTO modules (identity, bytes, r2_key, added_at) VALUES (?1, ?2, ?3, ?4)")
    .bind(identity, bytes, key, Date.now())
    .run();
}

/** `value` as what a deployment is written with, or a refusal that says
 *  what is wrong with it. The ranges come back in their order, with
 *  neighbours of one shard as one. */
export function wanted(value: unknown): Wanted {
  const bad = (message: string): never => {
    throw new Refused(400, message);
  };
  const whole = (n: unknown, least: number, most: number): n is number => Number.isSafeInteger(n) && (n as number) >= least && (n as number) <= most;
  const { shards, slots, modules } = (typeof value === "object" && value !== null ? value : {}) as Record<string, unknown>;
  if (!Array.isArray(shards) || shards.length === 0 || shards.length > MOST_SHARDS) bad(`shards are a list of 1 to ${MOST_SHARDS}`);
  if (!Array.isArray(slots) || slots.length === 0 || slots.length > SLOTS) bad("slots are a list of ranges");
  if (!Array.isArray(modules) || modules.length > 1024) bad("modules are a list of identities");
  const rows: ShardRow[] = [];
  for (const shard of shards as Record<string, unknown>[]) {
    const { name, number } = shard ?? {};
    const config = shard?.config ?? {};
    if (typeof name !== "string" || !OBJECT.test(name)) bad("the name of a shard is 1 to 64 of a-z, 0-9, _ and -");
    if (!whole(number, 1, 2 ** 32 - 1)) bad("the number of a shard is from 1 to 4294967295");
    if (typeof config !== "object" || config === null || Array.isArray(config)) bad("the config of a shard is an object");
    for (const [id, parameter] of Object.entries(config as object)) {
      if (!/^(?:0|[1-9][0-9]{0,2})$/.test(id) || Number(id) > 255 || !whole(parameter, 0, Number.MAX_SAFE_INTEGER)) {
        bad("a parameter is an id of one byte with a whole number");
      }
    }
    if (rows.some((row) => row.name === name || row.number === number)) bad("two shards have one name or one number");
    rows.push({ name: name as string, number: number as number, config: config as Record<string, number> });
  }
  const ranges: Range[] = [];
  const sorted = [...(slots as Range[])].sort((a, b) => (a?.first ?? 0) - (b?.first ?? 0));
  let next = 0;
  for (const range of sorted) {
    const { first, last, shard } = range ?? {};
    if (!whole(first, 0, SLOTS - 1) || !whole(last, first, SLOTS - 1) || !whole(shard, 1, 2 ** 32 - 1)) bad("a range is first, last and shard");
    if (first !== next) bad(`the ranges leave the slot ${next} out or have it twice`);
    next = last + 1;
    const before = ranges[ranges.length - 1];
    if (before?.shard === shard) before.last = last;
    else ranges.push({ first, last, shard });
  }
  if (next !== SLOTS) bad(`the ranges end before the slot ${SLOTS - 1}`);
  for (const identity of modules as unknown[]) {
    if (typeof identity !== "string" || !IDENTITY.test(identity)) bad("the identity of a module is 64 hex digits");
  }
  return { shards: rows, slots: ranges, modules: modules as string[] };
}

/** Writes a deployment (`want`, as [`wanted`] gave it), by the Worker of
 *  the version `worker`: shards that are new, a new version of the slot
 *  table if the ranges are not those that hold, and a new release if
 *  the modules are not those of the last. A shard that is there keeps
 *  its number, its object and its parameters: another number or object
 *  for it is refused, and other parameters are left out and said. All
 *  of it is one transaction. */
export async function write(db: D1Database, want: Wanted, worker: string): Promise<Registered & { kept_config: string[] }> {
  const now = Date.now();
  const before = await registered(db);
  const known = new Map((before?.shards ?? []).map((shard) => [shard.number, shard]));
  const fresh: ShardRow[] = [];
  const kept: string[] = [];
  for (const shard of want.shards) {
    const there = known.get(shard.number) ?? before?.shards.find((other) => other.name === shard.name);
    if (there === undefined) fresh.push(shard);
    else if (there.name !== shard.name || there.number !== shard.number) {
      throw new Refused(409, `the shard ${there.number} is the object ${there.name}: a shard keeps its number and its object`);
    } else if (parameters(there.config) !== parameters(shard.config)) kept.push(shard.name);
  }
  const numbers = new Set([...known.keys(), ...fresh.map((shard) => shard.number)]);
  for (const { shard } of want.slots) {
    if (!numbers.has(shard)) throw new Refused(400, `a range is on the shard ${shard}, which the namespace does not have`);
  }
  if (want.modules.length > 0) {
    const marks = want.modules.map((_, at) => `?${at + 1}`).join(", ");
    const found = await db.prepare(`SELECT identity FROM modules WHERE identity IN (${marks})`).bind(...want.modules).all<{ identity: string }>();
    const have = new Set(found.results.map((row) => row.identity));
    const absent = want.modules.find((identity) => !have.has(identity));
    if (absent !== undefined) throw new Refused(422, `the module ${absent} was not kept: POST /modules first`);
  }
  const same = <T>(a: T, b: T): boolean => JSON.stringify(a) === JSON.stringify(b);
  const tableBefore = before?.table_version ?? 0;
  const releaseBefore = before?.release ?? 0;
  const tableVersion = tableBefore + (before !== null && same(before.slots, want.slots) ? 0 : 1);
  const release = releaseBefore + (before !== null && before.release > 0 && same(before.modules, want.modules) ? 0 : 1);
  const statements = [
    db.prepare("INSERT OR IGNORE INTO namespaces (name, slots, table_version, release, changed_at) VALUES (?1, ?2, 0, 0, ?3)").bind(NAMESPACE, SLOTS, now),
    ...fresh.map((shard) =>
      db
        .prepare("INSERT INTO shards (namespace, number, object, config, added_at) VALUES (?1, ?2, ?3, ?4, ?5)")
        .bind(NAMESPACE, shard.number, shard.name, parameters(shard.config), now),
    ),
  ];
  if (tableVersion !== tableBefore) {
    for (const { first, last, shard } of want.slots) {
      statements.push(
        db.prepare("INSERT INTO slots (namespace, version, first, last, shard) VALUES (?1, ?2, ?3, ?4, ?5)").bind(NAMESPACE, tableVersion, first, last, shard),
      );
    }
  }
  if (release !== releaseBefore) {
    for (const [position, identity] of want.modules.entries()) {
      statements.push(
        db.prepare("INSERT INTO release_modules (namespace, release, position, identity) VALUES (?1, ?2, ?3, ?4)").bind(NAMESPACE, release, position, identity),
      );
    }
  }
  statements.push(
    // Held against what was read: a writer that another came before
    // changes nothing, and its transaction fails at the rows it adds.
    db
      .prepare("UPDATE namespaces SET table_version = ?2, release = ?3, changed_at = ?4 WHERE name = ?1 AND table_version = ?5 AND release = ?6")
      .bind(NAMESPACE, tableVersion, release, now, tableBefore, releaseBefore),
    db
      .prepare("INSERT INTO deployments (namespace, worker_version, release, table_version, at) VALUES (?1, ?2, ?3, ?4, ?5)")
      .bind(NAMESPACE, worker, release, tableVersion, now),
  );
  await db.batch(statements);
  forget();
  const after = await registered(db);
  if (after === null || after.table_version !== tableVersion || after.release !== release) {
    throw new Refused(409, "the registry was written by another meanwhile: nothing is sure of this deployment");
  }
  return { ...after, kept_config: kept };
}

/** The parameters as they are stored: JSON with the ids in their order,
 *  so that two that say the same are the same text. */
function parameters(config: Record<string, number>): string {
  const pairs = Object.entries(config).sort((a, b) => Number(a[0]) - Number(b[0]));
  return JSON.stringify(Object.fromEntries(pairs));
}
