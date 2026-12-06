# Spec Delta

## ADDED Requirements

### Requirement: Empty-volatile Cypher pattern simplification
When planning a `Volatile` pattern under the `Now` view, the planner SHALL check whether the `volatile` table holds any entry for that predicate (or any entry at all); when none exists, it SHALL lower the pattern directly to a plain `Triple` scan so SQLite can seek covering indexes without an un-flattenable `UNION ALL` subquery. When a volatile value exists for the predicate, full triple-over-volatile resolution SHALL run unchanged.

#### Scenario: Cypher property query with no volatile rows compiles without UNION ALL
- **WHEN** a database has no volatile rows and a Cypher query matches `(u {name: 'User 7'})-[:follows]->(f)`
- **THEN** `explain_cypher` contains no `UNION ALL` over `volatile` and returns the exact matching rows

#### Scenario: Cypher property query still resolves volatile fallback when present
- **WHEN** a node has a volatile `name` value and no live `name` statement
- **THEN** the Cypher property query returns the volatile value and shadows it once a live `name` statement is asserted

### Requirement: Concurrent shared term and encoding caches
Read-side term decoding (`TermCache`, `TermReader`) SHALL use sharded concurrent storage so parallel reader threads do not serialize on a single mutex. Read-side constant encoding SHALL cache positive committed `TermKey` to `ObjectId` resolutions (while probing storage on misses) and `QueryEngine` SHALL check for an installed test hook via an atomic flag before locking. Default SQLite reader pool size SHALL scale with available CPU parallelism clamped to `[4, 8]`.

#### Scenario: Positive encoding cache never serves stale misses
- **WHEN** a query plans a constant IRI that is absent, a transaction then asserts that IRI, and the same query runs again
- **THEN** the first query returns empty and the second query finds the newly asserted statement

#### Scenario: Concurrent readers decode without single-mutex stall
- **WHEN** 8 threads concurrently execute decoded 2-hop lookups on the same database
- **THEN** every thread receives identical exact results with no deadlock or cache corruption

### Requirement: Per-bind re-preparation avoidance on SQLite
Native SQLite connections SHALL enable `SQLITE_DBCONFIG_ENABLE_QPSG` so repeated executions of cached parameterised SQL statements do not trigger `sqlite3Reprepare` on every bind. Multi-pattern SQL BGPs SHALL still select a selective starting pattern using statistics-driven `CROSS JOIN` ordering in `tm-exec` while keeping all data values bound as SQL parameters.

#### Scenario: Repeated point and 2-hop queries reuse compiled bytecode
- **WHEN** a database with STAT4 statistics runs 100 point and 2-hop queries with distinct bound subject IRIs
- **THEN** every query returns exact results while keeping all data values bound as SQL parameters and avoiding per-bind re-preparation

## MODIFIED Requirements

### Requirement: Join order from statistics
The executor SHALL produce selective join orders for SQL BGPs that do not depend on the textual order of the patterns in the IR, given the planner statistics or bounded probes available on the snapshot. For multi-pattern BGPs, `tm-exec` MAY order patterns using statistics-driven `CROSS JOIN` so that SQLite connections can enable `SQLITE_DBCONFIG_ENABLE_QPSG` and avoid per-bind re-preparation without losing selectivity. The executor SHALL NOT require an explicit `optimize()` call for good plans. Stale or missing statistics SHALL only change a plan's speed, never its results.

The skewed fixture used below is loaded through the ordinary API with bound parameters: one class holds 90 % of the nodes, one predicate has 50 rows, and some properties are churned (asserted, retracted and asserted again).

#### Scenario: Selective pattern first
- **WHEN** a four-pattern BGP on the skewed fixture joins the 90 % class, a high-fanout predicate and the 50-row predicate, and is explained without an explicit `optimize()` call
- **THEN** the region's query plan starts from the 50-row predicate's pattern

#### Scenario: Textual order does not matter
- **WHEN** the same BGP is explained with its patterns permuted in the IR
- **THEN** every permutation's plan starts from the same most selective pattern, and all permutations return the same result multiset

#### Scenario: Predicate-only patterns
- **WHEN** a BGP whose patterns bind only their predicates, one of them the 50-row predicate, is explained on the skewed fixture
- **THEN** the plan starts from the 50-row predicate's pattern

#### Scenario: Stale statistics keep results
- **WHEN** a large batch of statements is committed after the statistics were gathered, and a golden BGP runs before any further `PRAGMA optimize`
- **THEN** its result equals the result of the same BGP after `Db::optimize()`
