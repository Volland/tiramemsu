# Spec Delta

## ADDED Requirements

### Requirement: Zero-overhead execution without explain formatting
During normal query execution (`tm_native::execute`), the BGP engine SHALL skip constructing explain plan strings and SHALL NOT perform extra dictionary lookups (`describe()`) for explain output. Explain formatting SHALL run only when `explain` is explicitly requested.

#### Scenario: Count query performs zero dictionary lookups during execution
- **WHEN** `SELECT (COUNT(*) AS ?n) WHERE { ?a :knows ?b . ?b :knows ?c }` runs via `execute` on redb
- **THEN** no dictionary term lookup occurs during BGP execution or decoding

#### Scenario: Explain still reports full plan steps
- **WHEN** `explain_sparql` runs on the same query on redb
- **THEN** the returned plan lists each join step, permutation scan, and cardinality estimate

### Requirement: Allocation-free probes and single-sort native paths
Native index nested loop joins and `StoreFetch` path neighbour fetching SHALL stream rows via `ReadStore::scan_each` without per-probe boxed iterators or double sorting, and `path::eval` SHALL reuse relationship-view (`rv`) and system-predicate (`sys`) caches across outer input rows.

#### Scenario: Shortest and trail paths match SQLite identically
- **WHEN** reachability, shortest-path, trail, and multi-row correlated path queries run on both redb and SQLite
- **THEN** redb returns the exact same paths, hop counts, and ordering as SQLite

## MODIFIED Requirements

### Requirement: Worst-case-optimal cyclic joins
For a cyclic core of a basic graph pattern the native runner SHALL use a multiway intersection join over flat sorted CSR tries with reusable recursion scratch buffers, so that its work is bounded by the worst-case output size of the core without per-node hash-map heap allocations.

#### Scenario: Skewed triangle
- **WHEN** a triangle query runs on the hub-and-spoke fixture of the triangle benchmark
- **THEN** explain shows a generic-join step for the triangle and the number of keys read is within a constant factor of the AGM bound of the fixture

#### Scenario: Skewed diamond and 4-cycle match SQLite
- **WHEN** diamond, 4-cycle, and tailed-triangle queries with and without multiplicity or isomorphism run on redb
- **THEN** the multiset of solutions equals SQLite on every graph

#### Scenario: Acyclic stays binary
- **WHEN** a star or chain query runs
- **THEN** explain shows no generic-join step
