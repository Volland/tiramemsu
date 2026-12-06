-- Format 7: merge-back and rebase tables (OpenSpec changes add-memory-merge-back
-- and add-memory-rebase).
--
-- `merge_map` maps child-new statement, node and blank-node ids to their parent
-- ids (append-only). `merge_cursor` records the last child transaction merged
-- into this parent. `merge_source` records provenance for every merged statement
-- (append-only). `rebase_map` maps pre-rebase fork ids to their rebased ids in
-- a rebased fork (append-only).

CREATE TABLE merge_map (
  fork      TEXT    NOT NULL,
  kind      INTEGER NOT NULL CHECK (kind IN (0, 1, 2)),
  child_id  INTEGER NOT NULL,
  parent_id INTEGER NOT NULL,
  PRIMARY KEY (fork, kind, child_id)
) WITHOUT ROWID, STRICT;

CREATE TRIGGER merge_map_no_update BEFORE UPDATE ON merge_map
BEGIN SELECT RAISE(ABORT, 'merge_map rows are immutable'); END;

CREATE TRIGGER merge_map_no_delete BEFORE DELETE ON merge_map
BEGIN SELECT RAISE(ABORT, 'merge_map rows cannot be deleted'); END;

CREATE TABLE merge_cursor (
  fork         TEXT    PRIMARY KEY,
  last_child_t INTEGER NOT NULL
) WITHOUT ROWID, STRICT;

CREATE TABLE merge_source (
  eid           INTEGER NOT NULL,
  merge_t       INTEGER NOT NULL,
  op            INTEGER NOT NULL CHECK (op IN (0, 1, 2)),
  fork          TEXT    NOT NULL,
  child_eid     INTEGER NOT NULL,
  child_t       INTEGER NOT NULL,
  child_instant INTEGER NOT NULL,
  PRIMARY KEY (eid, merge_t, op, fork, child_eid)
) WITHOUT ROWID, STRICT;

CREATE INDEX merge_source_merge_t ON merge_source (fork, merge_t, op, eid);

CREATE TRIGGER merge_source_no_update BEFORE UPDATE ON merge_source
BEGIN SELECT RAISE(ABORT, 'merge_source rows are immutable'); END;

CREATE TRIGGER merge_source_no_delete BEFORE DELETE ON merge_source
BEGIN SELECT RAISE(ABORT, 'merge_source rows cannot be deleted'); END;

CREATE TABLE rebase_map (
  fork   TEXT    NOT NULL,
  kind   INTEGER NOT NULL CHECK (kind IN (0, 1, 2)),
  old_id INTEGER NOT NULL,
  new_id INTEGER NOT NULL,
  PRIMARY KEY (fork, kind, old_id)
) WITHOUT ROWID, STRICT;

CREATE TRIGGER rebase_map_no_update BEFORE UPDATE ON rebase_map
BEGIN SELECT RAISE(ABORT, 'rebase_map rows are immutable'); END;

CREATE TRIGGER rebase_map_no_delete BEFORE DELETE ON rebase_map
BEGIN SELECT RAISE(ABORT, 'rebase_map rows cannot be deleted'); END;
