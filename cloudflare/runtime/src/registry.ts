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

/** How long the gateway places by its copy of the shards and of what
 *  they said of their fill (specification §10.6). */
export const FILL_AGE_MS = 10_000;

/** The most shards a deployment is written with. */
const MOST_SHARDS = 1024;

/** The parameters of a shard that count reductions or time, and so are
 *  not bounded as a size is (contract 07 §3.2). */
const TIMES = [1, 2, 5, 14];

/** The most values one statement is bound with, which is D1's. */
const MOST_BOUND = 100;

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

/** What a deployment is written with. Without `slots` the table that
 *  holds is kept, and a namespace that has none has none after: so the
 *  shards of a table can be opened before a name is sent to them. With
 *  `if_table_version` nothing is written unless that is the version of
 *  the table that holds. */
export interface Wanted {
  shards: ShardRow[];
  slots: Range[] | null;
  modules: string[];
  /** The resources and the entries (contract 09 §2.1, §2.6): each list
   *  takes the place of the one before, and null keeps that. */
  resources: Declared[] | null;
  entries: Entry[] | null;
  if_table_version?: number;
}

/** The kinds of a resource, by their numbers at the boundary (contract
 *  09 §9.1). */
export const KINDS: Record<string, number> = { clock: 1, random: 2, log: 3, http: 4, r2: 5, d1: 6, sandbox: 7, container: 8, inspect: 9 };

/** A resource as a deployment declares it (contract 09 §2.1), with
 *  what stands behind its name: the binding of the Worker, and the
 *  headers the host adds, each the name of a secret and a prefix. */
export interface Declared {
  name: string;
  kind: string;
  rights: ("read" | "write")[];
  scope: string;
  keyed: boolean;
  binding: string | null;
  /** Of a Container: the binding of the bucket of the sandboxes' files. */
  files: string | null;
  headers: Record<string, { secret: string; prefix?: string }>;
}

/** An entry (contract 09 §2.6). */
export interface Entry {
  name: string;
  module: string;
  function: string;
  durable: boolean;
  grants: string[];
}

/** What a key allows (contract 09 §8): everything, or starts through
 *  the entries of `start`, messages to the names that begin with a
 *  prefix of `reach.names` and requests of them through the entries of
 *  `reach.entries`, and the same of every address through the entries
 *  of `address.entries`; and to be told what the actors under the
 *  names that begin with a prefix of `inspect.names` are, the shards
 *  with `inspect.shards`, and an actor by its address with
 *  `inspect.addresses` (contract 10 §4.5). */
export interface Rights {
  admin?: true;
  start?: string[];
  reach?: { names: string[]; entries: string[] };
  address?: { entries: string[] };
  inspect?: { names: string[]; shards?: true; addresses?: true };
}

/** A key as the registry has it: never its secret. */
export interface Key {
  name: string;
  rights: Rights;
}

/** What the registry has. */
export interface Registered {
  shards: ShardRow[];
  slots: Range[];
  modules: string[];
  resources: Declared[];
  entries: Entry[];
  namespace: string;
  slot_count: number;
  table_version: number;
  release: number;
  /** The number of the release that was registered last: that of the
   *  deployment, or one a caller registered after it. */
  last_release: number;
  /** What the shards last said of their fill; a shard that said nothing
   *  is not among them. */
  fill: { shard: number; fill: number; actors: number; bytes: number; stored: number; at: number }[];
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

/** The release of the deployment as this isolate last read it with the
 *  version of the table, whether there is a table or none: it goes
 *  forward only. */
let latest = 0;

/** The level of the deployment as this isolate last read it, with the
 *  release: it goes up only (contract 10 §6.3). */
let level = 1;

/** What a release is counted up by for each level after the first, in
 *  the one number a shard is told both by (contract 10 §6.3). */
const LEVEL_STEP = 2 ** 32;

/** The release and the level of a deployment as one number: what the
 *  gateway tells a shard with a request, and a shard with a batch. At
 *  level 1 it is the release, which is what a build before the levels
 *  says and reads. */
export function told(release: number, level: number): number {
  return release + (Math.max(level, 1) - 1) * LEVEL_STEP;
}

/** The release and the level of [`told`]. */
export function heard(word: number): { release: number; level: number } {
  return { release: word % LEVEL_STEP, level: Math.floor(word / LEVEL_STEP) + 1 };
}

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
    try {
      const row = await db
        .prepare("SELECT table_version, release, (SELECT level FROM levels WHERE namespace = ?1) AS level FROM namespaces WHERE name = ?1")
        .bind(NAMESPACE)
        .first<{ table_version: number; release: number; level: number | null }>();
      const version = row?.table_version ?? 0;
      latest = Math.max(latest, row?.release ?? 0);
      level = Math.max(level, row?.level ?? 1);
      const read = (held?.table?.version ?? 0) === version ? (held?.table ?? null) : version === 0 ? null : await table(db, version);
      // A namespace without a table is asked again by the next request:
      // its first table is to be used as soon as it is written.
      if (read === null) {
        held = null;
        return null;
      }
      // Not over a newer table that another request read meanwhile.
      if (held === null || (held.table?.version ?? 0) <= version) held = { table: read, at: now };
    } catch (error) {
      // A database that fails does not take the gateway with it while
      // there is a table to go by: it is used for its time again.
      if (held?.table == null) throw error;
      held.at = now;
    }
  }
  return held.table?.objects[await slotOf(name)] ?? null;
}

/** The release of the deployment (specification §11), as this isolate
 *  read it with its slot table: what the gateway tells a shard with a
 *  request, so that the shard comes to it first. Within
 *  [`TABLE_AGE_MS`] of the registry, and with every request while the
 *  namespace has no slot table; what was read last when the registry
 *  cannot be read, which holds no request up. */
export async function releaseNow(db: D1Database): Promise<number> {
  try {
    await shardOf(db, "");
  } catch {
    // The copy there is, if there is one.
  }
  return told(latest, level);
}

/** Forgets the table of this isolate: the next name reads it again. */
export function forget(): void {
  held = null;
  filled = null;
  access = null;
}

/** A shard as the gateway places by it: its number, its object, and the
 *  fill it last said, in thousandths; 0 if it said nothing. */
export interface Placed {
  number: number;
  object: string;
  fill: number;
}

/** The shards of this isolate with their fill, and when they were read. */
let filled: { shards: Placed[]; at: number } | null = null;

/** The shards of the namespace and what each last said of its fill, in
 *  the order of their numbers: a copy in memory that is read again when
 *  it is older than `age`. A database that fails leaves the copy there
 *  is in use. */
export async function shardsOf(db: D1Database, age = FILL_AGE_MS): Promise<Placed[]> {
  const now = Date.now();
  if (filled === null || now - filled.at >= age) {
    try {
      const { results } = await db
        .prepare(
          "SELECT s.number AS number, s.object AS object, COALESCE(f.fill, 0) AS fill FROM shards s " +
            "LEFT JOIN fill f ON f.namespace = s.namespace AND f.shard = s.number WHERE s.namespace = ?1 ORDER BY s.number",
        )
        .bind(NAMESPACE)
        .all<Placed>();
      filled = { shards: results, at: now };
    } catch (error) {
      if (filled === null) throw error;
      filled.at = now;
    }
  }
  return filled.shards;
}

/** Notes in this isolate's copy that the shard `number` has no room: it
 *  said so itself, before its report was read here. */
export function full(number: number): void {
  for (const shard of filled?.shards ?? []) if (shard.number === number) shard.fill = 1000;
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

/** What the registry has; null for a namespace that was never written.
 *  One transaction: the table and the modules are those of the versions
 *  the namespace has in it. */
export async function registered(db: D1Database): Promise<Registered | null> {
  const [namespaces, shards, slots, modules, deployments, fill, resources, entries, last] = await db.batch<Record<string, unknown>>([
    db.prepare("SELECT slots, table_version, release FROM namespaces WHERE name = ?1").bind(NAMESPACE),
    db.prepare("SELECT object, number, config FROM shards WHERE namespace = ?1 ORDER BY number").bind(NAMESPACE),
    db
      .prepare("SELECT first, last, shard FROM slots WHERE namespace = ?1 AND version = (SELECT table_version FROM namespaces WHERE name = ?1) ORDER BY first")
      .bind(NAMESPACE),
    db
      .prepare("SELECT identity FROM release_modules WHERE namespace = ?1 AND release = (SELECT release FROM namespaces WHERE name = ?1) ORDER BY position")
      .bind(NAMESPACE),
    db.prepare("SELECT worker_version, release, table_version, at FROM deployments WHERE namespace = ?1 ORDER BY id DESC LIMIT 5").bind(NAMESPACE),
    db.prepare("SELECT shard, fill, actors, bytes, stored, at FROM fill WHERE namespace = ?1 ORDER BY shard").bind(NAMESPACE),
    db.prepare("SELECT name, kind, rights, scope, keyed, binding, files, headers FROM resources WHERE namespace = ?1 ORDER BY name").bind(NAMESPACE),
    db.prepare(`${ENTRIES} ORDER BY name`).bind(NAMESPACE),
    db.prepare("SELECT COALESCE(MAX(release), 0) AS last FROM release_modules WHERE namespace = ?1").bind(NAMESPACE),
  ]);
  const namespace = namespaces!.results[0] as { slots: number; table_version: number; release: number } | undefined;
  if (namespace === undefined) return null;
  return {
    namespace: NAMESPACE,
    slot_count: namespace.slots,
    table_version: namespace.table_version,
    release: namespace.release,
    last_release: Math.max(namespace.release, last!.results[0]!.last as number),
    shards: shards!.results.map((row) => ({
      name: row.object as string,
      number: row.number as number,
      config: JSON.parse(row.config as string) as Record<string, number>,
    })),
    slots: slots!.results as unknown as Range[],
    modules: modules!.results.map((row) => row.identity as string),
    resources: resources!.results.map((row) => ({
      name: row.name as string,
      kind: row.kind as string,
      rights: (["read", "write"] as const).filter((_, bit) => ((row.rights as number) & (1 << bit)) !== 0),
      scope: row.scope as string,
      keyed: row.keyed === 1,
      binding: row.binding as string | null,
      files: row.files as string | null,
      headers: JSON.parse(row.headers as string) as Declared["headers"],
    })),
    entries: entries!.results.map(entryOf),
    fill: fill!.results as unknown as Registered["fill"],
    deployments: deployments!.results as unknown as Registered["deployments"],
  };
}

const ENTRIES = "SELECT name, module, function, durable, grants FROM entries WHERE namespace = ?1";

/** An entry of a row of the registry. */
function entryOf(row: Record<string, unknown>): Entry {
  return {
    name: row.name as string,
    module: row.module as string,
    function: row.function as string,
    durable: row.durable === 1,
    grants: JSON.parse(row.grants as string) as string[],
  };
}

/** How long the gateway uses its copy of the keys and the entries: a
 *  key that is taken away, or given other rights, is so everywhere
 *  within this time. */
export const KEYS_AGE_MS = 10_000;

/** For how long a copy that cannot be read again is still gone by: a
 *  registry that fails for a moment does not take the gateway with it,
 *  and one that fails for longer does not leave a key that was taken
 *  away good. */
const KEYS_STALE_MS = 60_000;

/** After how long a key or an entry that the copy does not have is
 *  looked for in the registry again: a new one is found within this
 *  time, and secrets that are no key's cost one query in it. */
const MISSED_AGE_MS = 1_000;

/** The keys, by the digests of their secrets, and the entries of this
 *  isolate, and when they were read. */
let access: { keys: Map<string, Key>; entries: Map<string, Entry>; at: number; read: number } | null = null;

/** The read of the copy that is under way, if one is. */
let reading: Promise<void> | null = null;

/** The copy of the keys and the entries, read again when it is older
 *  than `age`. A database that fails leaves the copy there is in use
 *  until it was read [`KEYS_STALE_MS`] ago, and fails the request then. */
async function accessOf(db: D1Database, age: number): Promise<NonNullable<typeof access>> {
  // A copy that could not be read again for too long is not gone by,
  // whatever was tried since.
  if (access === null || Date.now() - access.at >= age || Date.now() - access.read >= KEYS_STALE_MS) {
    // One read for all who find the copy old at once.
    reading ??= (async () => {
      const now = Date.now();
      try {
        const [keys, entries] = await db.batch<Record<string, unknown>>([
          db.prepare("SELECT name, digest, rights FROM keys WHERE namespace = ?1").bind(NAMESPACE),
          db.prepare(ENTRIES).bind(NAMESPACE),
        ]);
        access = {
          keys: new Map(keys!.results.map((row) => [row.digest as string, { name: row.name as string, rights: JSON.parse(row.rights as string) as Rights }])),
          entries: new Map(entries!.results.map((row) => [row.name as string, entryOf(row)])),
          at: now,
          read: now,
        };
      } catch (error) {
        if (access === null || now - access.read >= KEYS_STALE_MS) throw error;
        access.at = now;
      } finally {
        reading = null;
      }
    })();
    await reading;
  }
  return access!;
}

/** The key whose secret has the SHA-256 `digest`, in hex; null if
 *  there is none. */
export async function keyOf(db: D1Database, digest: string): Promise<Key | null> {
  return (await accessOf(db, KEYS_AGE_MS)).keys.get(digest) ?? (await accessOf(db, MISSED_AGE_MS)).keys.get(digest) ?? null;
}

/** The entry `name` of the deployment; null if it has none. */
export async function entryNamed(db: D1Database, name: string): Promise<Entry | null> {
  return (await accessOf(db, KEYS_AGE_MS)).entries.get(name) ?? (await accessOf(db, MISSED_AGE_MS)).entries.get(name) ?? null;
}

/** The keys of the deployment, by their names, without their digests. */
export async function keys(db: D1Database): Promise<(Key & { changed_at: number })[]> {
  const { results } = await db.prepare("SELECT name, rights, changed_at FROM keys WHERE namespace = ?1 ORDER BY name").bind(NAMESPACE).all<{ name: string; rights: string; changed_at: number }>();
  return results.map(({ name, rights, changed_at }) => ({ name, rights: JSON.parse(rights) as Rights, changed_at }));
}

const LABEL = /^[a-z0-9_-]{1,64}$/;
const PREFIX = /^[a-z0-9_-]{0,64}$/;

/** `value` as the rights of a key, or a refusal that says what is wrong
 *  with it. */
export function rightsOf(value: unknown): Rights {
  const bad = (message: string): never => {
    throw new Refused(400, message);
  };
  const list = (given: unknown, of: RegExp, what: string): string[] => {
    if (given === undefined) return [];
    if (!Array.isArray(given) || given.length > 64 || !given.every((item) => typeof item === "string" && of.test(item))) bad(`${what} are a list of at most 64`);
    return [...new Set(given as string[])].sort();
  };
  const object = (given: unknown, fields: string[], what: string): Record<string, unknown> => {
    if (typeof given !== "object" || given === null || Array.isArray(given) || Object.keys(given).some((field) => !fields.includes(field))) bad(`${what} is an object of ${fields.join(", ")}`);
    return given as Record<string, unknown>;
  };
  const { admin, start, reach, address, inspect } = object(value, ["admin", "start", "reach", "address", "inspect"], "the rights of a key");
  if (admin !== undefined) {
    if (admin !== true || start !== undefined || reach !== undefined || address !== undefined || inspect !== undefined) bad("admin is true, and alone");
    return { admin: true };
  }
  const rights: Rights = {};
  if (start !== undefined) rights.start = list(start, LABEL, "the entries of start");
  if (reach !== undefined) {
    const { names, entries } = object(reach, ["names", "entries"], "reach");
    rights.reach = { names: list(names, PREFIX, "the prefixes of names"), entries: list(entries, LABEL, "the entries of reach") };
  }
  if (address !== undefined) rights.address = { entries: list(object(address, ["entries"], "address").entries, LABEL, "the entries of address") };
  if (inspect !== undefined) {
    const { names, shards, addresses } = object(inspect, ["names", "shards", "addresses"], "inspect");
    if ((shards !== undefined && shards !== true) || (addresses !== undefined && addresses !== true)) bad("shards and addresses of inspect are true, or left out");
    rights.inspect = { names: list(names, PREFIX, "the prefixes of names"), ...(shards === true ? { shards } : {}), ...(addresses === true ? { addresses } : {}) };
  }
  return rights;
}

/** Writes the key `name` with the digest of its secret and its rights,
 *  in the place of one of that name. */
export async function keyed(db: D1Database, name: unknown, digest: unknown, rights: Rights): Promise<void> {
  if (typeof name !== "string" || !LABEL.test(name)) throw new Refused(400, "the name of a key is 1 to 64 of a-z, 0-9, _ and -");
  if (typeof digest !== "string" || !IDENTITY.test(digest)) throw new Refused(400, "the digest of a key is the SHA-256 of its secret, 64 hex digits");
  if ((await db.prepare("SELECT 1 FROM namespaces WHERE name = ?1").bind(NAMESPACE).first()) === null) throw new Refused(409, "the deployment has no namespace yet");
  try {
    await db
      .prepare(
        "INSERT INTO keys (namespace, name, digest, rights, changed_at) VALUES (?1, ?2, ?3, ?4, ?5) " +
          "ON CONFLICT (namespace, name) DO UPDATE SET digest = excluded.digest, rights = excluded.rights, changed_at = excluded.changed_at",
      )
      .bind(NAMESPACE, name, digest, JSON.stringify(rights), Date.now())
      .run();
  } catch (error) {
    // One secret is one key's.
    if (String(error).includes("UNIQUE")) throw new Refused(409, "another key has this secret");
    throw error;
  }
  access = null;
}

/** Takes the key `name` away: whether there was one. */
export async function unkeyed(db: D1Database, name: string): Promise<boolean> {
  const { meta } = await db.prepare("DELETE FROM keys WHERE namespace = ?1 AND name = ?2").bind(NAMESPACE, name).run();
  access = null;
  return meta.changes > 0;
}

/** The quotas a deployment may declare (contract 10 §2.1): whether one
 *  may be of a key, and whether it is a rate of a minute or of a day,
 *  or an amount. */
export const QUOTAS: Record<string, { keyed: boolean; kind: "minute" | "day" | "amount" }> = {
  requests: { keyed: true, kind: "minute" },
  starts: { keyed: true, kind: "minute" },
  actors: { keyed: false, kind: "amount" },
  stored: { keyed: false, kind: "amount" },
  "calls.http": { keyed: false, kind: "day" },
  "calls.r2": { keyed: false, kind: "day" },
  "calls.d1": { keyed: false, kind: "day" },
  "calls.sandbox": { keyed: false, kind: "day" },
  "calls.container": { keyed: false, kind: "day" },
  "names.sandbox": { keyed: false, kind: "day" },
  "names.container": { keyed: false, kind: "day" },
};

/** The quotas of this isolate, each under its name, `|` and its key
 *  (nothing for the namespace), and when they were read. */
let quotas: { amounts: Map<string, number>; at: number } | null = null;

/** The quotas of the deployment: a copy in memory that is read again
 *  when it is older than `age`. A database that fails, fails this: a
 *  quota is not held against a copy that may be old for long. */
export async function quotasOf(db: D1Database, age = KEYS_AGE_MS): Promise<Map<string, number>> {
  const now = Date.now();
  if (quotas === null || now - quotas.at >= age) {
    const { results } = await db.prepare("SELECT name, key, amount FROM quotas WHERE namespace = ?1").bind(NAMESPACE).all<{ name: string; key: string; amount: number }>();
    quotas = { amounts: new Map(results.map(({ name, key, amount }) => [`${name}|${key}`, amount])), at: now };
  }
  return quotas.amounts;
}

/** The quotas as they are declared, by their names and keys. */
export async function declaredQuotas(db: D1Database): Promise<{ name: string; key: string; amount: number; changed_at: number }[]> {
  const { results } = await db.prepare("SELECT name, key, amount, changed_at FROM quotas WHERE namespace = ?1 ORDER BY name, key").bind(NAMESPACE).all<{ name: string; key: string; amount: number; changed_at: number }>();
  return results;
}

/** How long after a deploy an object of the build before may still
 *  run: three times what was measured (contract 10 §6.3, step 2). */
const BUILD_WAIT_MS = 900_000;

/** A deploy as the registry has it. */
export interface Built {
  n: number;
  build: string;
  oldest: number;
  newest: number;
  deployed_at: number;
  wait_ms: number;
  kept_at: number | null;
}

/** What a shard last said of its build, as the registry has it. */
export interface Said {
  shard: number;
  build: string;
  level: number;
  oldest: number;
  newest: number;
  at: number;
}

/** The level of the deployment, its deploys, the newest first, and what
 *  its shards last said of their builds (contract 10 §6.3). */
export async function leveling(db: D1Database): Promise<{
  level: number;
  builds: Built[];
  shards: Said[];
}> {
  const [levels, builds, shards] = await db.batch<Record<string, unknown>>([
    db.prepare("SELECT level FROM levels WHERE namespace = ?1").bind(NAMESPACE),
    db.prepare("SELECT n, build, oldest, newest, deployed_at, wait_ms, kept_at FROM builds WHERE namespace = ?1 ORDER BY n DESC LIMIT 8").bind(NAMESPACE),
    db.prepare("SELECT shard, build, level, oldest, newest, at FROM shard_builds WHERE namespace = ?1 ORDER BY shard").bind(NAMESPACE),
  ]);
  return {
    level: (levels!.results[0]?.level as number | undefined) ?? 1,
    builds: builds!.results as unknown as Built[],
    shards: shards!.results as unknown as Said[],
  };
}

const whole = (value: unknown, least: number): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= least;

/** Notes that the deployment was given the build `build`, which runs at
 *  the levels `oldest` to `newest`: its versions change now (contract 10
 *  §6.3, step 1). A build that cannot run at the level of the
 *  deployment is refused, as its deploy is (§6.4), and so is one that
 *  does not run to the newest level of a build that was kept. The
 *  build that was noted last is not noted again. */
export async function built(db: D1Database, build: unknown, oldest: unknown, newest: unknown, wait: unknown): Promise<Built> {
  if (typeof build !== "string" || !/^[0-9a-f]{16}$/.test(build)) throw new Refused(400, "a build is sixteen digits of the hash of its module");
  if (!whole(oldest, 1) || !whole(newest, oldest)) throw new Refused(400, "the levels of a build are its oldest and its newest");
  if (wait !== undefined && !whole(wait, 0)) throw new Refused(400, "wait_ms is a number of milliseconds");
  const { level, builds } = await leveling(db);
  if (level < oldest || level > newest) throw new Refused(409, `the build runs at the levels ${oldest} to ${newest}, and the deployment is at ${level}`);
  // A build that is kept is not gone back from (step 3): the deployment
  // is to be raised to its newest level, which a build before cannot
  // run at.
  const kept = await db.prepare("SELECT MAX(newest) AS newest FROM builds WHERE namespace = ?1 AND kept_at IS NOT NULL").bind(NAMESPACE).first<{ newest: number | null }>();
  if (newest < (kept?.newest ?? 1)) throw new Refused(409, `a build that runs to level ${kept!.newest} is kept, and this one runs to ${newest}`);
  const last = builds[0];
  if (last !== undefined && last.build === build && last.oldest === oldest && last.newest === newest) {
    // Deployed again before it was kept, as after a release that was
    // rolled back: the versions changed now, and the time runs anew.
    if (last.kept_at === null) {
      last.deployed_at = Date.now();
      await db.prepare("UPDATE builds SET deployed_at = ?3 WHERE namespace = ?1 AND n = ?2 AND kept_at IS NULL").bind(NAMESPACE, last.n, last.deployed_at).run();
    }
    return last;
  }
  const row: Built = { n: (last?.n ?? 0) + 1, build, oldest, newest, deployed_at: Date.now(), wait_ms: wait ?? BUILD_WAIT_MS, kept_at: null };
  await db
    .prepare("INSERT INTO builds (namespace, n, build, oldest, newest, deployed_at, wait_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")
    .bind(NAMESPACE, row.n, build, oldest, newest, row.deployed_at, row.wait_ms)
    .run();
  return row;
}

/** What stands against keeping the build that was deployed last, or
 *  against raising the level with it: an object of the build before
 *  may still run, or a shard has said another build since the deploy
 *  (contract 10 §6.3, step 2). Null for nothing. */
function waited(last: Built, shards: { shard: number; build: string; at: number }[], now: number): string | null {
  const left = last.deployed_at + last.wait_ms - now;
  if (left > 0) return `an object of the build before may run for ${Math.ceil(left / 1000)} s more`;
  const behind = shards.filter((shard) => shard.at >= last.deployed_at && shard.build !== last.build).map((shard) => shard.shard);
  return behind.length > 0 ? `the shards ${behind.join(", ")} said another build since the deploy` : null;
}

/** Keeps the build `build`, which must be the one deployed last: from
 *  here a rollback to the build before is not made (contract 10 §6.3,
 *  step 3). Refused while a shard may run the build before, and by a
 *  Worker that is another build, `serving` being the one that answers. */
export async function keepBuild(db: D1Database, build: unknown, serving: string): Promise<Built> {
  const { builds, shards } = await leveling(db);
  const last = builds[0];
  if (last === undefined || last.build !== build) throw new Refused(409, "the build is not the one that was deployed last");
  // A release that was rolled back leaves its build noted, and not served.
  if (serving !== build) throw new Refused(409, "the Worker that serves is not the build");
  if (last.kept_at !== null) return last;
  const why = waited(last, shards, Date.now());
  if (why !== null) throw new Refused(409, why);
  last.kept_at = Date.now();
  // Only while it is still the one deployed last, at the time that was
  // held against: a deploy meanwhile is another build, or its time anew.
  const kept = await db
    .prepare("UPDATE builds SET kept_at = ?3 WHERE namespace = ?1 AND n = ?2 AND kept_at IS NULL AND deployed_at = ?4 AND n = (SELECT MAX(n) FROM builds WHERE namespace = ?1)")
    .bind(NAMESPACE, last.n, last.kept_at, last.deployed_at)
    .run();
  if (kept.meta.changes !== 1) throw new Refused(409, "the deployment was given a build meanwhile");
  return last;
}

/** Raises the level of the deployment to `to` (contract 10 §6.3, step
 *  4): the next one, which the build that is kept runs at, and which no
 *  shard that reported since its deploy cannot run at. There is no way
 *  back (§6.4). */
export async function raiseLevel(db: D1Database, to: unknown, serving: string): Promise<number> {
  const { level: from, builds, shards } = await leveling(db);
  if (!whole(to, 1)) throw new Refused(400, "a level is a whole number from 1");
  if (to === from) return from;
  if (to !== from + 1) throw new Refused(409, `the deployment is at level ${from}: the next is ${from + 1}, and a level is not lowered`);
  const last = builds[0];
  if (last === undefined || last.kept_at === null) throw new Refused(409, "the build that was deployed last is not kept");
  if (serving !== last.build) throw new Refused(409, "the Worker that serves is not the build that is kept");
  if (to > last.newest) throw new Refused(409, `the build that is kept runs at the levels ${last.oldest} to ${last.newest}`);
  const why = waited(last, shards, Date.now());
  if (why !== null) throw new Refused(409, why);
  const behind = shards.filter((shard) => shard.at >= last.deployed_at && shard.newest < to).map((shard) => shard.shard);
  if (behind.length > 0) throw new Refused(409, `the shards ${behind.join(", ")} cannot run at level ${to}`);
  // Only from the level that was read: two that raise at once raise once.
  await db
    .prepare(
      "INSERT INTO levels (namespace, level, raised_at) SELECT ?1, ?2, ?3 WHERE (?4 = 1 OR EXISTS (SELECT 1 FROM levels WHERE namespace = ?1 AND level = ?4)) " +
        // And only while the build that was held against it is the one deployed last, and kept.
        "AND EXISTS (SELECT 1 FROM builds WHERE namespace = ?1 AND n = ?5 AND kept_at IS NOT NULL AND n = (SELECT MAX(n) FROM builds WHERE namespace = ?1)) " +
        "ON CONFLICT (namespace) DO UPDATE SET level = excluded.level, raised_at = excluded.raised_at WHERE levels.level = ?4",
    )
    .bind(NAMESPACE, to, Date.now(), from, last.n)
    .run();
  const now = (await db.prepare("SELECT level FROM levels WHERE namespace = ?1").bind(NAMESPACE).first<{ level: number }>())?.level ?? 1;
  if (now !== to) throw new Refused(409, `the deployment is at level ${now}`);
  level = Math.max(level, now);
  return now;
}

/** Declares the quota `name`, of the key `key` or of the namespace when
 *  that is not given, in the place of one that was declared; with
 *  `amount` null, takes it away (contract 10 §2.5). */
export async function limit(db: D1Database, name: unknown, key: unknown, amount: unknown): Promise<void> {
  const quota = typeof name === "string" && Object.hasOwn(QUOTAS, name) ? QUOTAS[name]! : null;
  if (quota === null) throw new Refused(400, `a quota is one of ${Object.keys(QUOTAS).join(", ")}`);
  if (key !== undefined && (typeof key !== "string" || !LABEL.test(key))) throw new Refused(400, "the key of a quota is the name of a key");
  if (key !== undefined && !quota.keyed) throw new Refused(400, `the quota ${name as string} is of the namespace, and of no key`);
  if (amount !== null && (typeof amount !== "number" || !Number.isInteger(amount) || amount < 0 || amount > 2 ** 53)) throw new Refused(400, "a quota is a whole number from 0 to 2 to the 53");
  if ((await db.prepare("SELECT 1 FROM namespaces WHERE name = ?1").bind(NAMESPACE).first()) === null) throw new Refused(409, "the deployment has no namespace yet");
  if (amount === null) await db.prepare("DELETE FROM quotas WHERE namespace = ?1 AND name = ?2 AND key = ?3").bind(NAMESPACE, name, key ?? "").run();
  else {
    await db
      .prepare("INSERT INTO quotas (namespace, name, key, amount, changed_at) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (namespace, name, key) DO UPDATE SET amount = excluded.amount, changed_at = excluded.changed_at")
      .bind(NAMESPACE, name, key ?? "", amount, Date.now())
      .run();
  }
  quotas = null;
}

/** What the shards of the namespace last said they hold (specification
 *  §10.6), for the quotas that are amounts, and when it was read. */
let amounts: { actors: number; stored: number; at: number } | null = null;

/** The actors and the stored bytes of the namespace, as its shards last
 *  said: a copy in memory, as old as the fill the gateway places by. */
export async function amountsOf(db: D1Database): Promise<{ actors: number; stored: number }> {
  const now = Date.now();
  if (amounts === null || now - amounts.at >= FILL_AGE_MS) {
    const row = await db.prepare("SELECT COALESCE(SUM(actors), 0) AS actors, COALESCE(SUM(stored), 0) AS stored FROM fill WHERE namespace = ?1").bind(NAMESPACE).first<{ actors: number; stored: number }>();
    amounts = { actors: row?.actors ?? 0, stored: row?.stored ?? 0, at: now };
  }
  return amounts;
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
  const { shards, slots = null, modules, resources = null, entries = null, if_table_version: held } = (typeof value === "object" && value !== null ? value : {}) as Record<string, unknown>;
  if (!Array.isArray(shards) || shards.length === 0 || shards.length > MOST_SHARDS) bad(`shards are a list of 1 to ${MOST_SHARDS}`);
  if (slots !== null && (!Array.isArray(slots) || slots.length === 0 || slots.length > SLOTS)) bad("slots are a list of ranges");
  if (held !== undefined && !whole(held, 0, Number.MAX_SAFE_INTEGER)) bad("if_table_version is the version of a table");
  if (!Array.isArray(modules) || modules.length > 1024) bad("modules are a list of identities");
  const rows: ShardRow[] = [];
  for (const shard of shards as (Record<string, unknown> | null)[]) {
    if (typeof shard !== "object" || shard === null) bad("a shard is name, number and config");
    const { name, number } = shard!;
    const config = shard!.config ?? {};
    if (typeof name !== "string" || !OBJECT.test(name)) bad("the name of a shard is 1 to 64 of a-z, 0-9, _ and -");
    if (!whole(number, 1, 2 ** 32 - 1)) bad("the number of a shard is from 1 to 4294967295");
    if (typeof config !== "object" || config === null || Array.isArray(config)) bad("the config of a shard is an object");
    // As `ravm_open` takes them (contract 07 §3.2): a shard keeps its
    // parameters, so none is stored that it could not be opened with.
    for (const [id, parameter] of Object.entries(config as object)) {
      const known = /^[1-9][0-9]?$/.test(id) && Number(id) <= 17;
      const most = TIMES.includes(Number(id)) ? Number.MAX_SAFE_INTEGER : Number(id) === 6 ? 1 << 20 : 2 ** 32 - 1;
      if (!known || !whole(parameter, Number(id) === 5 ? 1 : 0, most)) {
        bad(`the parameter ${id} is none of contract 07 §3.2, or its value is not one it takes`);
      }
    }
    if (rows.some((row) => row.name === name || row.number === number)) bad("two shards have one name or one number");
    rows.push({ name: name as string, number: number as number, config: config as Record<string, number> });
  }
  const ranges: Range[] = [];
  const given = (slots ?? []) as (Range | null)[];
  if (given.some((range) => typeof range !== "object" || range === null || !whole(range.first, 0, SLOTS - 1))) bad("a range is first, last and shard");
  const sorted = (given as Range[]).sort((a, b) => a.first - b.first);
  let next = 0;
  for (const range of sorted) {
    const { first, last, shard } = range;
    if (!whole(first, 0, SLOTS - 1) || !whole(last, first, SLOTS - 1) || !whole(shard, 1, 2 ** 32 - 1)) bad("a range is first, last and shard");
    if (first !== next) bad(`the ranges leave the slot ${next} out or have it twice`);
    next = last + 1;
    const before = ranges[ranges.length - 1];
    if (before?.shard === shard) before.last = last;
    else ranges.push({ first, last, shard });
  }
  if (slots !== null && next !== SLOTS) bad(`the ranges end before the slot ${SLOTS - 1}`);
  for (const identity of modules as unknown[]) {
    if (typeof identity !== "string" || !IDENTITY.test(identity)) bad("the identity of a module is 64 hex digits");
  }
  return {
    shards: rows,
    slots: slots === null ? null : ranges,
    modules: modules as string[],
    resources: resources === null ? null : declared(resources, bad),
    entries: entries === null ? null : entered(entries, bad),
    ...(held === undefined ? {} : { if_table_version: held as number }),
  };
}

const bytes = (text: string): number => new TextEncoder().encode(text).length;

/** `value` as the resources of a deployment, in the order of their
 *  names as bytes. What a list must hold beyond this is the runtime's
 *  to say (`ravm_resources`), which is asked before one is written. */
function declared(value: unknown, bad: (message: string) => never): Declared[] {
  if (!Array.isArray(value) || value.length > 256) bad("resources are a list of at most 256");
  const list: Declared[] = [];
  for (const given of value as unknown[]) {
    if (typeof given !== "object" || given === null || Array.isArray(given)) bad("a resource is name, kind, rights, scope, keyed, binding, files and headers");
    const { name, kind, rights = [], scope = "", keyed = false, binding = null, files = null, headers = {}, ...rest } = given as Record<string, unknown>;
    if (Object.keys(rest).length > 0) bad(`${Object.keys(rest)[0]} is not a field of a resource`);
    // A name is a key of an object where the host looks up what stands
    // behind it.
    if (typeof name !== "string" || bytes(name) < 1 || bytes(name) > 64 || name === "__proto__") bad("the name of a resource is 1 to 64 bytes");
    if (typeof kind !== "string" || !Object.hasOwn(KINDS, kind)) bad(`the kind of a resource is one of ${Object.keys(KINDS).join(", ")}`);
    if (!Array.isArray(rights) || !rights.every((right) => right === "read" || right === "write")) bad("the rights of a resource are a list of read and write");
    if (typeof scope !== "string" || bytes(scope) > 1024) bad("the scope of a resource is at most 1,024 bytes");
    if (typeof keyed !== "boolean") bad("keyed is true or false");
    if (binding !== null && (typeof binding !== "string" || !/^[A-Za-z_][A-Za-z0-9_]{0,63}$/.test(binding))) bad("the binding of a resource is the name of one of the Worker");
    if (files !== null && (kind !== "container" || typeof files !== "string" || !/^[A-Za-z_][A-Za-z0-9_]{0,63}$/.test(files))) bad("the files of a resource are the name of a bucket of the Worker, for a container");
    if (typeof headers !== "object" || headers === null || Array.isArray(headers) || Object.keys(headers).length > 16) bad("the headers of a resource are an object of at most 16");
    for (const [header, from] of Object.entries(headers as object) as [string, unknown][]) {
      const { secret, prefix = "", ...more } = (typeof from === "object" && from !== null ? from : {}) as Record<string, unknown>;
      // A secret is named, never given: what is written here is read by
      // whoever reads the registry.
      if (!/^[A-Za-z0-9-]{1,64}$/.test(header) || typeof secret !== "string" || !/^[A-Z_][A-Z0-9_]{0,63}$/.test(secret) || typeof prefix !== "string" || prefix.length > 64 || Object.keys(more).length > 0) {
        bad("a header of a resource is its name, and the name of a secret of the Worker with a prefix");
      }
    }
    // Introspection is of the shard itself (contract 10 §4.1): it has no
    // right, no scope and nothing behind it.
    if (kind === "inspect" && ((rights as unknown[]).length > 0 || scope !== "" || keyed || binding !== null || Object.keys(headers as object).length > 0)) {
      bad("a resource of the kind inspect has a name and nothing else");
    }
    if (list.some((other) => other.name === name)) bad(`two resources have the name ${name as string}`);
    list.push({
      name: name as string,
      kind: kind as string,
      rights: (["read", "write"] as const).filter((right) => (rights as unknown[]).includes(right)),
      scope: scope as string,
      keyed: keyed as boolean,
      binding: binding as string | null,
      files: files as string | null,
      headers: headers as Declared["headers"],
    });
  }
  const encoder = new TextEncoder();
  const order = (a: Uint8Array, b: Uint8Array): number => {
    for (let at = 0; at < a.length && at < b.length; at += 1) if (a[at] !== b[at]) return a[at]! - b[at]!;
    return a.length - b.length;
  };
  return list.sort((a, b) => order(encoder.encode(a.name), encoder.encode(b.name)));
}

/** `value` as the entries of a deployment, in the order of their names. */
function entered(value: unknown, bad: (message: string) => never): Entry[] {
  if (!Array.isArray(value) || value.length > 256) bad("entries are a list of at most 256");
  const list: Entry[] = [];
  for (const given of value as unknown[]) {
    if (typeof given !== "object" || given === null || Array.isArray(given)) bad("an entry is name, module, function, durable and grants");
    const { name, module, function: fn, durable = false, grants = [], ...rest } = given as Record<string, unknown>;
    if (Object.keys(rest).length > 0) bad(`${Object.keys(rest)[0]} is not a field of an entry`);
    if (typeof name !== "string" || !LABEL.test(name)) bad("the name of an entry is 1 to 64 of a-z, 0-9, _ and -");
    for (const text of [module, fn]) if (typeof text !== "string" || bytes(text) < 1 || bytes(text) > 255) bad("the module and the function of an entry are 1 to 255 bytes");
    if (typeof durable !== "boolean") bad("durable is true or false");
    if (!Array.isArray(grants) || grants.length > 32 || !grants.every((grant) => typeof grant === "string" && bytes(grant) >= 1 && bytes(grant) <= 64)) {
      bad("the grants of an entry are the names of at most 32 resources");
    }
    if (list.some((other) => other.name === name)) bad(`two entries have the name ${name as string}`);
    list.push({ name: name as string, module: module as string, function: fn as string, durable: durable as boolean, grants: [...new Set(grants as string[])] });
  }
  return list.sort((a, b) => (a.name < b.name ? -1 : 1));
}

/** Refuses unless every one of these modules was kept (`keep`). */
async function allKept(db: D1Database, modules: string[]): Promise<void> {
  const have = new Set<string>();
  for (let at = 0; at < modules.length; at += MOST_BOUND) {
    const some = modules.slice(at, at + MOST_BOUND);
    const marks = some.map((_, nth) => `?${nth + 1}`).join(", ");
    const found = await db.prepare(`SELECT identity FROM modules WHERE identity IN (${marks})`).bind(...some).all<{ identity: string }>();
    for (const { identity } of found.results) have.add(identity);
  }
  const absent = modules.find((identity) => !have.has(identity));
  if (absent !== undefined) throw new Refused(422, `the module ${absent} was not kept: POST /modules first`);
}

/** The release of the deployment as the registry has it now; 0 for a
 *  namespace that was never written. */
export async function deployed(db: D1Database): Promise<number> {
  const row = await db.prepare("SELECT release FROM namespaces WHERE name = ?1").bind(NAMESPACE).first<{ release: number }>();
  return row?.release ?? 0;
}

/** The modules of the release `number`, by their identities in their
 *  order; null for a release that was not registered. */
export async function releaseOf(db: D1Database, number: number): Promise<string[] | null> {
  const found = await db
    .prepare("SELECT identity FROM release_modules WHERE namespace = ?1 AND release = ?2 ORDER BY position")
    .bind(NAMESPACE, number)
    .all<{ identity: string }>();
  return found.results.length === 0 ? null : found.results.map(({ identity }) => identity);
}

/** The releases that were registered last, at most `most`, the newest
 *  first: the number of each and how many modules it has. */
export async function releases(db: D1Database, most = 20): Promise<{ release: number; modules: number }[]> {
  const found = await db
    .prepare("SELECT release, COUNT(*) AS modules FROM release_modules WHERE namespace = ?1 GROUP BY release ORDER BY release DESC LIMIT ?2")
    .bind(NAMESPACE, most)
    .all<{ release: number; modules: number }>();
  return found.results;
}

/** Registers a release (specification §11): the modules of these
 *  identities, each kept before (`keep`), under the number after the
 *  last. A release is its modules, in the order of their identities:
 *  those of the release that was registered last are that release, and
 *  no new one. The shards of the namespace are given nothing by it, and
 *  the release of the deployment stays what it is. Whether the modules
 *  are a release the runtime takes is the caller's to ask first. */
export async function register(db: D1Database, modules: string[]): Promise<{ release: number; modules: string[]; registered: boolean }> {
  const sorted = [...modules].sort();
  await allKept(db, sorted);
  const before = await registered(db);
  if (before === null) throw new Refused(409, "the registry has no namespace: a deployment is written first");
  const last = before.last_release === 0 ? null : await releaseOf(db, before.last_release);
  if (last !== null && JSON.stringify([...last].sort()) === JSON.stringify(sorted)) {
    return { release: before.last_release, modules: sorted, registered: false };
  }
  const release = before.last_release + 1;
  // Held against the release of the deployment as it was read, as a
  // deployment is written (`write`): one that was written since may
  // have this number, with no module under it.
  const statements: D1PreparedStatement[] = [
    db
      .prepare("INSERT INTO namespaces (name, slots, table_version, release, changed_at) SELECT '', NULL, 0, 0, 0 WHERE NOT EXISTS (SELECT 1 FROM namespaces WHERE name = ?1 AND release = ?2)")
      .bind(NAMESPACE, before.release),
  ];
  const each = Math.floor((MOST_BOUND - 2) / 2);
  for (let at = 0; at < sorted.length; at += each) {
    const some = sorted.slice(at, at + each);
    const marks = some.map((_, nth) => `(?1, ?2, ?${3 + nth * 2}, ?${4 + nth * 2})`).join(", ");
    statements.push(
      db.prepare(`INSERT INTO release_modules (namespace, release, position, identity) VALUES ${marks}`).bind(NAMESPACE, release, ...some.flatMap((identity, nth) => [at + nth, identity])),
    );
  }
  try {
    await db.batch(statements);
  } catch (error) {
    // The number is another's if one was registered meanwhile, or a
    // deployment was written.
    if ((await releaseOf(db, release)) !== null || (await registered(db))?.release !== before.release) {
      throw new Refused(409, "a release was registered by another meanwhile: nothing of this one is written");
    }
    throw error;
  }
  return { release, modules: sorted, registered: true };
}

/** Writes a deployment (`want`, as [`wanted`] gave it), by the Worker of
 *  the version `worker`: shards that are new, a new version of the slot
 *  table if ranges are given that are not those that hold, and a new
 *  release if the modules are not those of the last. A shard that is
 *  there keeps its number, its object and its parameters: another
 *  number or object for it is refused, and other parameters are left
 *  out and said. All of it is one transaction, which fails as a whole
 *  when another wrote the namespace since it was read here. */
export async function write(db: D1Database, want: Wanted, worker: string): Promise<Registered & { kept_config: string[] }> {
  const now = Date.now();
  const before = await registered(db);
  const tableBefore = before?.table_version ?? 0;
  const releaseBefore = before?.release ?? 0;
  if (want.if_table_version !== undefined && want.if_table_version !== tableBefore) {
    throw new Refused(409, `the slot table is the version ${tableBefore}, not ${want.if_table_version}: nothing is written`);
  }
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
  for (const { shard } of want.slots ?? []) {
    if (!numbers.has(shard)) throw new Refused(400, `a range is on the shard ${shard}, which the namespace does not have`);
  }
  await allKept(db, want.modules);
  const same = <T>(a: T, b: T): boolean => JSON.stringify(a) === JSON.stringify(b);
  const tableVersion = tableBefore + (want.slots === null || (before !== null && same(before.slots, want.slots)) ? 0 : 1);
  // A new release has the number after the last that was registered,
  // which a caller may have done since the deployment (`register`).
  // Modules that are none name no release: the one before stays, so
  // that the release of the deployment is always one a shard can come
  // to.
  const release = (before !== null && before.release > 0 && same(before.modules, want.modules)) || (want.modules.length === 0 && before !== null) ? releaseBefore : (before?.last_release ?? 0) + 1;
  const statements = [
    db.prepare("INSERT OR IGNORE INTO namespaces (name, slots, table_version, release, changed_at) VALUES (?1, ?2, 0, 0, ?3)").bind(NAMESPACE, SLOTS, now),
    // Held against what was read: when another wrote the namespace
    // since, this adds a row without its slots, which the table does
    // not take, and the whole transaction fails with it.
    db
      .prepare(
        "INSERT INTO namespaces (name, slots, table_version, release, changed_at) SELECT '', NULL, 0, 0, 0 " +
          "WHERE NOT EXISTS (SELECT 1 FROM namespaces WHERE name = ?1 AND table_version = ?2 AND release = ?3)",
      )
      .bind(NAMESPACE, tableBefore, releaseBefore),
    // And against the last release that was read: one that a caller
    // registered since has the number a new release would be given
    // here, which a deployment without modules would take with it.
    db
      .prepare(
        "INSERT INTO namespaces (name, slots, table_version, release, changed_at) SELECT '', NULL, 0, 0, 0 " +
          "WHERE (SELECT COALESCE(MAX(release), 0) FROM release_modules WHERE namespace = ?1) > ?2",
      )
      .bind(NAMESPACE, before?.last_release ?? 0),
    ...fresh.map((shard) =>
      db
        .prepare("INSERT INTO shards (namespace, number, object, config, added_at) VALUES (?1, ?2, ?3, ?4, ?5)")
        .bind(NAMESPACE, shard.number, shard.name, parameters(shard.config), now),
    ),
  ];
  // Rows of one kind, as many in a statement as it may be bound with:
  // two values that all of them share, and `each` of each row.
  const rows = (insert: string, version: number, each: number, values: (string | number)[][]): void => {
    const most = Math.floor((MOST_BOUND - 2) / each);
    for (let at = 0; at < values.length; at += most) {
      const some = values.slice(at, at + most);
      const marks = some.map((_, nth) => `(?1, ?2, ${Array.from({ length: each }, (_, part) => `?${3 + nth * each + part}`).join(", ")})`);
      statements.push(db.prepare(`${insert} VALUES ${marks.join(", ")}`).bind(NAMESPACE, version, ...some.flat()));
    }
  };
  if (tableVersion !== tableBefore) {
    rows(
      "INSERT INTO slots (namespace, version, first, last, shard)",
      tableVersion,
      3,
      want.slots!.map(({ first, last, shard }) => [first, last, shard]),
    );
  }
  if (release !== releaseBefore) {
    rows(
      "INSERT INTO release_modules (namespace, release, position, identity)",
      release,
      2,
      want.modules.map((identity, position) => [position, identity]),
    );
  }
  // The resources and the entries are those of the deployment as it is
  // now (contract 09 §2.1): a list takes the place of the one before.
  if (want.resources !== null) {
    statements.push(db.prepare("DELETE FROM resources WHERE namespace = ?1").bind(NAMESPACE));
    for (const { name, kind, rights, scope, keyed, binding, files, headers } of want.resources) {
      statements.push(
        db
          .prepare("INSERT INTO resources (namespace, name, kind, rights, scope, keyed, binding, files, headers) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)")
          .bind(NAMESPACE, name, kind, (rights.includes("read") ? 1 : 0) | (rights.includes("write") ? 2 : 0), scope, keyed ? 1 : 0, binding, files, JSON.stringify(headers)),
      );
    }
  }
  if (want.entries !== null) {
    statements.push(db.prepare("DELETE FROM entries WHERE namespace = ?1").bind(NAMESPACE));
    for (const { name, module, function: fn, durable, grants } of want.entries) {
      statements.push(
        db.prepare("INSERT INTO entries (namespace, name, module, function, durable, grants) VALUES (?1, ?2, ?3, ?4, ?5, ?6)").bind(NAMESPACE, name, module, fn, durable ? 1 : 0, JSON.stringify(grants)),
      );
    }
  }
  statements.push(
    db.prepare("UPDATE namespaces SET table_version = ?2, release = ?3, changed_at = ?4 WHERE name = ?1").bind(NAMESPACE, tableVersion, release, now),
    db
      .prepare("INSERT INTO deployments (namespace, worker_version, release, table_version, at) VALUES (?1, ?2, ?3, ?4, ?5)")
      .bind(NAMESPACE, worker, release, tableVersion, now),
  );
  try {
    await db.batch(statements);
  } catch (error) {
    // Nothing of it was written. If the namespace is no longer what was
    // read, its shards among it, that is why.
    const now = await registered(db);
    // A release that a caller registered since has the number this one
    // would have had.
    if ((now?.table_version ?? 0) !== tableBefore || (now?.release ?? 0) !== releaseBefore || (now?.last_release ?? 0) !== (before?.last_release ?? 0) || !same(now?.shards ?? [], before?.shards ?? [])) {
      throw new Refused(409, "the registry was written by another meanwhile: nothing of this deployment is written");
    }
    throw error;
  }
  forget();
  const after = await registered(db);
  if (after === null) throw new Error("the registry has no namespace after it was written");
  return { ...after, kept_config: kept };
}

/** The parameters as they are stored: JSON with the ids in their order,
 *  so that two that say the same are the same text. */
function parameters(config: Record<string, number>): string {
  const pairs = Object.entries(config).sort((a, b) => Number(a[0]) - Number(b[0]));
  return JSON.stringify(Object.fromEntries(pairs));
}
