-- The quotas of a deployment (contract 10 §2.5): a name of contract 10
-- §2.1, the key it is of ('' for the namespace), and the amount. One
-- that is not here does not bound.
CREATE TABLE quotas (
  namespace TEXT NOT NULL REFERENCES namespaces (name),
  name TEXT NOT NULL,
  key TEXT NOT NULL,
  amount INTEGER NOT NULL,
  changed_at INTEGER NOT NULL,
  PRIMARY KEY (namespace, name, key)
) STRICT;
