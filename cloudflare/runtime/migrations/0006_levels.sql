-- The upgrade of the runtime (contract 10 §6.3): the level of a
-- deployment, the builds it was given, and what its shards last said of
-- theirs. The first two name a namespace that need not be written yet:
-- a release notes its build before its bootstrap writes the deployment.

-- The level of a namespace. One without a row is at level 1, which is
-- what a Worker of before the levels takes every namespace to be at.
CREATE TABLE levels (
  namespace TEXT PRIMARY KEY,
  level INTEGER NOT NULL,
  raised_at INTEGER NOT NULL
) STRICT;

-- The deploys of a namespace, in their order: the build of each (the
-- first bytes of the SHA-256 of its module), the levels it runs at, and
-- when the versions of the deployment last changed for it. `wait_ms` is
-- how long after that an object of the build before may still run
-- (step 2), and `kept_at` when the build was kept (step 3); null before.
CREATE TABLE builds (
  namespace TEXT NOT NULL,
  n INTEGER NOT NULL,
  build TEXT NOT NULL,
  oldest INTEGER NOT NULL,
  newest INTEGER NOT NULL,
  deployed_at INTEGER NOT NULL,
  wait_ms INTEGER NOT NULL,
  kept_at INTEGER,
  PRIMARY KEY (namespace, n)
) STRICT;

-- What each shard last said of its build: the build, the level its
-- instance is opened at, and the levels the build runs at. A shard
-- writes its own row when one of them is not what it last said.
CREATE TABLE shard_builds (
  namespace TEXT NOT NULL,
  shard INTEGER NOT NULL,
  build TEXT NOT NULL,
  level INTEGER NOT NULL,
  oldest INTEGER NOT NULL,
  newest INTEGER NOT NULL,
  at INTEGER NOT NULL,
  PRIMARY KEY (namespace, shard),
  FOREIGN KEY (namespace, shard) REFERENCES shards (namespace, number)
) STRICT;
