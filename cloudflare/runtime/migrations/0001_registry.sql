-- The registry of a deployment (specification §10.3): what is
-- administrative, and nothing an actor's message needs on its way.
-- `src/registry.ts` reads and writes it; the bootstrap of a release is
-- who writes (`scripts/bootstrap.mjs`).
--
-- A migration only adds: the Worker that served before a release must
-- still read what the release left, since a roll back takes the Worker
-- back and not the schema (docs/engineering_setup.md §7).

-- A namespace of shards: one tenant (D11). `table_version` is the slot
-- table that holds, `release` the modules its shards are given; 0 is none.
CREATE TABLE namespaces (
  name TEXT PRIMARY KEY,
  slots INTEGER NOT NULL,
  table_version INTEGER NOT NULL,
  release INTEGER NOT NULL,
  changed_at INTEGER NOT NULL
) STRICT;

-- The shards of a namespace: the number a shard is opened with, the name
-- of its Durable Object, and its parameters by their id (contract 07
-- §3.2) as JSON. A shard keeps all three for its life.
CREATE TABLE shards (
  namespace TEXT NOT NULL REFERENCES namespaces (name),
  number INTEGER NOT NULL,
  object TEXT NOT NULL,
  config TEXT NOT NULL,
  added_at INTEGER NOT NULL,
  PRIMARY KEY (namespace, number),
  UNIQUE (namespace, object)
) STRICT;

-- A slot table, version by version: the slots `first` to `last` are on
-- the shard `shard`. The ranges of a version cover every slot once.
CREATE TABLE slots (
  namespace TEXT NOT NULL,
  version INTEGER NOT NULL,
  first INTEGER NOT NULL,
  last INTEGER NOT NULL,
  shard INTEGER NOT NULL,
  PRIMARY KEY (namespace, version, first),
  FOREIGN KEY (namespace, shard) REFERENCES shards (namespace, number)
) STRICT;

-- A module file that the runtime took: its identity, its size, and where
-- it is in R2.
CREATE TABLE modules (
  identity TEXT PRIMARY KEY,
  bytes INTEGER NOT NULL,
  r2_key TEXT NOT NULL,
  added_at INTEGER NOT NULL
) STRICT;

-- A release: the modules the shards of a namespace are given, in their
-- order.
CREATE TABLE release_modules (
  namespace TEXT NOT NULL REFERENCES namespaces (name),
  release INTEGER NOT NULL,
  position INTEGER NOT NULL,
  identity TEXT NOT NULL REFERENCES modules (identity),
  PRIMARY KEY (namespace, release, position)
) STRICT;

-- Each time a deployment was written: the version of the Worker that
-- wrote it, and the release and the slot table it left.
CREATE TABLE deployments (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  namespace TEXT NOT NULL REFERENCES namespaces (name),
  worker_version TEXT NOT NULL,
  release INTEGER NOT NULL,
  table_version INTEGER NOT NULL,
  at INTEGER NOT NULL
) STRICT;
