-- Format 9: peer sync (OpenSpec change add-memory-merge).
--
-- `origin` is the registry of origin numbers: number to lineage UUID, assigned once
-- and never reused. `origin_range` says that local ids of one kind up to `hi` belong
-- canonically to `origin` (inherited from a parent at the fork). `merged_from` keeps
-- the original transaction and instant of every statement a sync merged in.
-- `sync_peer` holds the cursors per peer (the one mutable table here). `meta.origin`
-- is this file's own number, 0 until it becomes a peer. Graph rows are untouched.

CREATE TABLE origin (
  n             INTEGER PRIMARY KEY CHECK (n BETWEEN 1 AND 4095),
  uuid          TEXT    NOT NULL UNIQUE,
  label         TEXT,
  registered_t  INTEGER NOT NULL
) STRICT;

CREATE TRIGGER origin_no_delete BEFORE DELETE ON origin
BEGIN SELECT RAISE(ABORT, 'tiramemsu: origin numbers are never reused'); END;
CREATE TRIGGER origin_no_update BEFORE UPDATE ON origin
BEGIN SELECT RAISE(ABORT, 'tiramemsu: origin rows are immutable'); END;

CREATE TABLE origin_range (
  kind    INTEGER NOT NULL CHECK (kind IN (0, 1, 2)),  -- 0 statement, 1 node, 2 blank node
  hi      INTEGER NOT NULL,                            -- counters up to hi
  origin  INTEGER NOT NULL,
  PRIMARY KEY (kind, hi)
) WITHOUT ROWID, STRICT;

CREATE TRIGGER origin_range_no_delete BEFORE DELETE ON origin_range
BEGIN SELECT RAISE(ABORT, 'tiramemsu: origin ranges are never deleted'); END;
CREATE TRIGGER origin_range_no_update BEFORE UPDATE ON origin_range
BEGIN SELECT RAISE(ABORT, 'tiramemsu: origin ranges are immutable'); END;

CREATE TABLE merged_from (
  eid             INTEGER PRIMARY KEY,  -- the local statement a sync inserted
  origin          INTEGER NOT NULL,
  origin_t        INTEGER NOT NULL,     -- the transaction at the origin
  origin_instant  INTEGER NOT NULL
) STRICT;

CREATE TRIGGER merged_from_no_delete BEFORE DELETE ON merged_from
BEGIN SELECT RAISE(ABORT, 'tiramemsu: merged_from rows are never deleted'); END;
CREATE TRIGGER merged_from_no_update BEFORE UPDATE ON merged_from
BEGIN SELECT RAISE(ABORT, 'tiramemsu: merged_from rows are immutable'); END;

CREATE TABLE sync_peer (
  uuid           TEXT PRIMARY KEY,
  received_to_t  INTEGER NOT NULL,  -- the peer's transactions applied so far
  sent_to_t      INTEGER NOT NULL   -- this file's transactions exported to it
) WITHOUT ROWID, STRICT;
