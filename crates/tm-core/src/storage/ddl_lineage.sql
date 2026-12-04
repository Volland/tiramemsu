-- Format 6: file identity and fork lineage (OpenSpec change add-memory-fork).
-- One row per role. `self` is the file's UUID (v4), written by this migration and
-- rewritten once by `fork` in the new copy. `parent` exists only in a fork: the
-- parent's UUID, its last transaction at the fork (`fork_t`), the child transaction
-- after which the fork's own work starts (`base_t`), and the parent's id
-- high-water marks (highest allocated counter) at the fork.

-- The defaults let the migration insert the `self` row with DEFAULT VALUES: the
-- UUID comes from SQLite's own PRNG, so no host function or Rust dependency is
-- needed and core statements keep to the portable subset.
CREATE TABLE lineage (
  role            TEXT PRIMARY KEY DEFAULT 'self' CHECK (role IN ('self', 'parent')),
  uuid            TEXT NOT NULL DEFAULT (lower(
                    substr(hex(randomblob(4)), 1, 8) || '-' || hex(randomblob(2)) || '-4' ||
                    substr(hex(randomblob(2)), 2, 3) || '-' ||
                    substr('89ab', 1 + (abs(random()) % 4), 1) ||
                    substr(hex(randomblob(2)), 2, 3) || '-' || hex(randomblob(6)))),
  fork_t          INTEGER,
  base_t          INTEGER,
  hw_stmt         INTEGER,
  hw_node         INTEGER,
  hw_bnode        INTEGER,
  created_instant INTEGER NOT NULL DEFAULT (CAST(strftime('%s', 'now') AS INTEGER) * 1000)
) STRICT;
