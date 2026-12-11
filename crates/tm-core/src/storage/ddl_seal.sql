-- Format 8: sealing keys (OpenSpec change add-crypto-shredding).
-- One row per (data subject, key generation). `key` holds the raw key, the key
-- wrapped under the host's key-encryption key, or NULL when the key lives with an
-- external provider (`provider_ref`). Erasure is the one allowed update: the row
-- goes from live to destroyed, the key is overwritten with NULL and `destroyed_t`
-- records the erasing transaction. No row is ever deleted.

CREATE TABLE seal_key (
  subject      INTEGER NOT NULL,  -- ObjectId of the data subject (IRI, NODE or BNODE)
  generation   INTEGER NOT NULL,  -- 1 for the first key, +1 after each erasure
  key          BLOB,              -- raw or wrapped key bytes; NULL once destroyed
  provider_ref TEXT,              -- external key reference; NULL for in-file keys
  created_t    INTEGER NOT NULL,  -- transaction that created the key
  destroyed_t  INTEGER,           -- transaction that destroyed it; NULL while live
  PRIMARY KEY (subject, generation)
) STRICT, WITHOUT ROWID;

CREATE TRIGGER seal_key_no_delete BEFORE DELETE ON seal_key
BEGIN SELECT RAISE(ABORT, 'tiramemsu: sealing keys are never deleted'); END;

CREATE TRIGGER seal_key_destroy_once BEFORE UPDATE ON seal_key
WHEN NOT (
  OLD.destroyed_t IS NULL AND NEW.destroyed_t IS NOT NULL AND NEW.key IS NULL
  AND NEW.subject = OLD.subject AND NEW.generation = OLD.generation
  AND NEW.created_t = OLD.created_t AND NEW.provider_ref IS OLD.provider_ref
)
BEGIN SELECT RAISE(ABORT, 'tiramemsu: a sealing key can only be destroyed, once'); END;
