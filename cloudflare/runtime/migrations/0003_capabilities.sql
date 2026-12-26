-- What a deployment lets its programs reach and its callers do
-- (contract 09 §2.1, §2.6, §8). The bootstrap writes the resources and
-- the entries, from `deployment.json`, and gives every shard the
-- resources; the gateway reads the entries and the keys.

-- A resource: a thing outside the shards, under a name. `rights` is 1
-- for read, 2 for write, 3 for both and 0 for a kind that has none;
-- `binding` is the binding of the Worker that stands behind the name,
-- and `headers` the headers the host adds, as JSON: each the name of a
-- secret of the Worker and a prefix, never the secret.
CREATE TABLE resources (
  namespace TEXT NOT NULL REFERENCES namespaces (name),
  name TEXT NOT NULL,
  kind TEXT NOT NULL,
  rights INTEGER NOT NULL,
  scope TEXT NOT NULL,
  keyed INTEGER NOT NULL,
  binding TEXT,
  headers TEXT NOT NULL,
  PRIMARY KEY (namespace, name)
) STRICT;

-- An entry: a way to start a root actor, or to make a request, with
-- the resources it is granted, their names as a JSON list.
CREATE TABLE entries (
  namespace TEXT NOT NULL REFERENCES namespaces (name),
  name TEXT NOT NULL,
  module TEXT NOT NULL,
  function TEXT NOT NULL,
  durable INTEGER NOT NULL,
  grants TEXT NOT NULL,
  PRIMARY KEY (namespace, name)
) STRICT;

-- A key of a caller from outside: the SHA-256 of its secret, in hex,
-- and its rights as JSON. The secret is not here.
CREATE TABLE keys (
  namespace TEXT NOT NULL REFERENCES namespaces (name),
  name TEXT NOT NULL,
  digest TEXT NOT NULL UNIQUE,
  rights TEXT NOT NULL,
  changed_at INTEGER NOT NULL,
  PRIMARY KEY (namespace, name)
) STRICT;
