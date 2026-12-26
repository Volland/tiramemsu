-- Format 10: leases (OpenSpec change add-volatile-leases).
--
-- One row per (subject, key): the holder of the lease, the instant of its latest
-- claim and the instant it expires at, both on the caller's clock. A lease is
-- live at instant `at` while `at < expires_at`. Like `volatile`, the table is
-- outside the never-forget invariant: rows are replaced on claim and deleted on
-- release or prune, and no statement, eid or history is ever written for them.

CREATE TABLE lease (
  s          INTEGER NOT NULL,  -- ObjectId of the leased subject
  key        INTEGER NOT NULL,  -- ObjectId of the lease key (an IRI)
  holder     INTEGER NOT NULL,  -- ObjectId of the holder
  claimed_at INTEGER NOT NULL,  -- caller instant of the latest claim or renewal
  expires_at INTEGER NOT NULL,  -- caller instant the lease expires at (exclusive)
  PRIMARY KEY (s, key)
) WITHOUT ROWID, STRICT;
