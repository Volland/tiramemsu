# Spec Delta

## ADDED Requirements

### Requirement: Lazy table opening and single snapshot per query
`RedbRead` SHALL open each redb `ReadOnlyTable` lazily on first access (`OnceLock`) rather than opening all tables when a read transaction starts. Query entry points on redb (`View::sparql*`, `View::cypher*`) SHALL read vocabulary/prefix settings, plan, execute, and decode within one shared read snapshot.

#### Scenario: Query settings and execution share one snapshot
- **WHEN** a concurrent writer commits a prefix change and a new statement between the start and end of a SPARQL query on redb
- **THEN** the query observes a consistent single snapshot for both its vocabulary settings and its graph rows

#### Scenario: Read-only point lookup does not open unused tables
- **WHEN** a point lookup runs on a `RedbRead` snapshot
- **THEN** only the tables touched by the lookup are initialized and results match the full-table scan

### Requirement: Held write tables and allocation-free keys
A redb write transaction SHALL hold its opened `Table` handles for the duration of a scoped write session (`Backend::write_with`) instead of reopening tables on every operation, and SHALL encode fixed-width permutation, log, volatile, and embedding keys on the stack without heap `Vec` allocation. `ReadStore` SHALL provide a callback-based `scan_each` method and direct count fast path that avoid boxing iterators or decoding unused fields.

#### Scenario: Scoped write matches transaction oracle
- **WHEN** the random-history oracle test suite runs assertions, retractions, supersedes, cascades, text indexing, and embeddings on redb
- **THEN** every report, counter, row, and predicate statistic matches SQLite identically

#### Scenario: Callback scan and fast count match full scan
- **WHEN** `scan_each` and `count` run across all eight bound-position combinations in both `Live` and `All` scopes on redb
- **THEN** both return the exact same rows and counts as `scan`

## MODIFIED Requirements

### Requirement: Exact predicate statistics
For every predicate, the redb store SHALL keep the number of live statements, of distinct live subjects and of distinct live objects, updated in the same write transaction as the data. Within a write transaction, the store MAY buffer predicate-statistics deltas in memory and flush each modified predicate once before commit, provided reads within the same write transaction still observe uncommitted statistics accurately.

#### Scenario: Statistics follow writes
- **WHEN** a transaction asserts `(a p 1)`, `(a p 2)` and `(b p 1)` and a later one retracts `(a p 2)`
- **THEN** after the first commit `p` has 3 live, 2 subjects and 2 objects, and after the second 2 live, 2 subjects and 1 object

#### Scenario: Statistics are visible inside the writing transaction
- **WHEN** a transaction asserts `(a p 1)` and `(b p 1)`, reads predicate statistics before commit, then retracts `(b p 1)` and commits
- **THEN** the in-transaction read reports 2 live, 2 subjects, 1 object and the committed state reports 1 live, 1 subject, 1 object

#### Scenario: Failed transactions leave statistics unchanged
- **WHEN** a transaction asserts statements and then fails
- **THEN** the statistics equal those before it
