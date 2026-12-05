# Spec Delta

## ADDED Requirements

### Requirement: SQLite memory and I/O connection tuning
Native SQLite connections SHALL configure `PRAGMA temp_store = MEMORY`, a configurable writer page cache (`OpenOptions::sqlite_cache_size`, default 64 MiB), a configurable reader memory-mapped I/O window (`OpenOptions::sqlite_mmap_size`, default 256 MiB on native hosts and 0 on hosts without mmap), configurable `wal_autocheckpoint`, and `PRAGMA query_only = ON` on pooled readers. File format version 6 and crash-consistency guarantees SHALL remain unchanged.

#### Scenario: Statement journals stay in memory on the writer
- **WHEN** a database is opened with default `OpenOptions` on the native `rusqlite` host and `PRAGMA temp_store` is queried on the writer
- **THEN** `PRAGMA temp_store` reports `2` (`MEMORY`), and a rolled-back statement that violates an invariant trigger leaves no partial row behind

#### Scenario: Configurable writer cache and reader mmap
- **WHEN** a database is opened with explicit `sqlite_cache_size` and `sqlite_mmap_size` on the native host
- **THEN** `PRAGMA cache_size` on the writer and `PRAGMA mmap_size` plus `PRAGMA query_only` on pooled readers reflect the configured settings

### Requirement: Cross-transaction writer caches
The SQLite writer SHALL retain its committed `pred_multi` set and predicate-schema cache across transactions, invalidating them whenever a schema-flag statement is written or retracted or whenever `PRAGMA data_version` advances due to an external writer. Retraction bookkeeping SHALL obtain the retracted statement's predicate without issuing an extra lookup query.

#### Scenario: Repeated single-statement transactions reuse schema and multi caches
- **WHEN** a database commits a predicate schema flag, then commits 20 single-statement transactions asserting that predicate, then retracts the flag and commits another transaction
- **THEN** every transaction enforces the active schema accurately and observes the schema change immediately after the flag retraction

#### Scenario: External SQLite writer invalidates cached writer metadata
- **WHEN** a second SQLite connection writes a schema flag directly to the database file while the primary writer is idle
- **THEN** the next transaction on the primary writer detects the `data_version` change and reloads the updated schema

## MODIFIED Requirements

### Requirement: Planner statistics are part of the store
Planner statistics SHALL be kept current by the engine, not left to the caller. Every open SHALL run `PRAGMA optimize=0x10002` after initialisation or migration, which analyses tables that were never analysed, and, when the host declares `stat4` and the file holds data but no `sqlite_stat4` samples, a full `ANALYZE`, because `PRAGMA optimize` alone writes no STAT4 samples and the planner then cannot tell a rare predicate from a common one. After a bulk load and whenever the number of mutated statements since the last analysis reaches at least `max(OpenOptions.optimize_every, last_analyzed_statements / 4)` (default `optimize_every = 1000`), the writer SHALL run a full `ANALYZE` followed by `PRAGMA optimize`, and SHALL bump the schema cookie so that pooled readers reload the statistics. `Db::optimize()` SHALL run a full `ANALYZE`. Statistics SHALL live only in SQLite's own `sqlite_stat1` (and `sqlite_stat4` when the host declares `stat4`), outside the graph and outside never-forget, and SHALL only ever change a plan's speed, never a result.

#### Scenario: Statistics exist without an explicit optimize
- **WHEN** a database is opened, loaded with a skewed data set through the ordinary write API, closed and reopened, without any call to `Db::optimize()`
- **THEN** `sqlite_stat1` holds rows for the `triple` indexes

#### Scenario: Periodic optimize
- **WHEN** a database is opened with `optimize_every = 10` and 25 small transactions commit
- **THEN** the writer has run its statistics upkeep exactly twice after opening, and a reader opened before the upkeep sees the new statistics

#### Scenario: Growth-scaled optimize avoids stalls on large databases
- **WHEN** a database holds 10 000 analyzed statements with `optimize_every = 100` and 500 single-statement transactions commit
- **THEN** automatic `ANALYZE` does not run during those 500 commits because mutations remain below one quarter of the analyzed statement count

#### Scenario: Stale statistics never change results
- **WHEN** heavy churn is committed without re-analysis, a set of lookups over every view runs, then `Db::optimize()` runs and the same lookups run again
- **THEN** both runs return identical results

#### Scenario: Full analysis on request
- **WHEN** `Db::optimize()` is called
- **THEN** it runs `ANALYZE` and `sqlite_stat1` holds a row for every index of `triple`
