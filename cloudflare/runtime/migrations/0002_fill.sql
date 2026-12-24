-- What each shard last said of its fill (specification §10.6): the
-- gateway places a root actor without a name by these, and asks no
-- shard for it. A shard writes its own row when its fill has changed by
-- a step, or has reached the mark from which it takes no such actor.
--
-- `fill` is in thousandths of the cap that is nearest: the actors of
-- `max_actors`, the bytes of `shard_bytes`, or what is stored of what an
-- object may store. The three counts beside it are what it was made of.
CREATE TABLE fill (
  namespace TEXT NOT NULL,
  shard INTEGER NOT NULL,
  fill INTEGER NOT NULL,
  actors INTEGER NOT NULL,
  bytes INTEGER NOT NULL,
  stored INTEGER NOT NULL,
  at INTEGER NOT NULL,
  PRIMARY KEY (namespace, shard),
  FOREIGN KEY (namespace, shard) REFERENCES shards (namespace, number)
) STRICT;
