-- The register of devices (docs/edge/gateway.md §3). No row is deleted: a
-- source stays its device's, as its readings stay.
CREATE TABLE sites (
  name TEXT PRIMARY KEY,
  -- Where its object was asked to be made: a location hint.
  hint TEXT NOT NULL
) STRICT;

CREATE TABLE devices (
  -- In hex, as is the key.
  id TEXT PRIMARY KEY,
  public_key TEXT NOT NULL,
  site TEXT NOT NULL REFERENCES sites (name),
  -- Its number in the time series of the site.
  source INTEGER NOT NULL CHECK (source BETWEEN 0 AND 32767),
  revoked INTEGER NOT NULL DEFAULT 0,
  UNIQUE (site, source)
) STRICT;
