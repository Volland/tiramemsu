# Proposal

## Why

Profiling and 1M-statement backend benchmarks (`docs/performance-review.md`, `bench/backends/README.md`) expose severe, format-independent bottlenecks on both SQLite and redb: SQLite bulk load spends 76% of wall time spilling statement journals to disk and stalls for ~390 ms every 1,000 commits on full `ANALYZE`; SQLite concurrent reads collapse past 2 threads (0% scaling from 1 to 16 threads) due to per-bind `sqlite3Reprepare` and global page-cache/LRU mutexes; Cypher property queries on SQLite run up to 38× slower than redb because empty `volatile` tables still emit un-flattenable `UNION ALL` subqueries; and redb pays 40% of point-query latency opening 24 tables eagerly per snapshot (twice per query), 23% of bulk-load time opening tables per statement, 11% updating `pred_stats` per statement, and 2.5× slower shortest/trail paths due to double-sorting and per-probe boxed iterators. All of these can be fixed without changing SQLite format version 6 or redb layout 2 and without relaxing any ACID, crash-consistency, or `forbid(unsafe_code)` guarantee.

## What Changes

- **SQLite storage & write engine (`tm-core`, `tm-rusqlite`, `tiramemsu`)**:
  - Set `PRAGMA temp_store = MEMORY`, configurable writer `cache_size` (default 64 MiB), configurable native reader `mmap_size` (default 256 MiB), `wal_autocheckpoint`, and `PRAGMA query_only = ON` on readers (all exposed via `OpenOptions`).
  - Scale automatic `ANALYZE` triggers by statement mutations (`max(optimize_every, last_analyzed_statements / 4)`) instead of fixed commit counts, and bump `schema_version` only when analysis ran.
  - Persist writer-side `pred_multi` (`multi_seen`) and `schema_cache` across transactions (validated via `PRAGMA data_version`), classify predicates without repeated IRI clones, and use `UPDATE triple ... RETURNING p` in `retract_row`.
  - Optimize `tm-rusqlite`: borrowed `ValueRef` parameter binding, `st.execute` for non-returning statements, `prepare_cached` for transaction boundaries, and an `AtomicBool` fast path for the vtab error slot.
- **SQLite query execution & shared front end (`tm-exec`, `tm-core`, `tiramemsu`)**:
  - Enable `SQLITE_DBCONFIG_ENABLE_QPSG` on `tm-rusqlite` connections and order multi-pattern SQL BGPs in `tm-exec` from cached/probed selectivity via `CROSS JOIN`, eliminating per-bind `sqlite3Reprepare` while keeping all data bound as SQL parameters.
  - Lower `PVolatile` to a plain `PTriple` scan whenever `volatile` has no rows (or none for that predicate), eliminating un-flattenable `UNION ALL` subqueries on Cypher property lookups.
  - Replace single-`Mutex` `TermCache` / `TermReader` with sharded concurrent caches, add a positive-only read-side `TermKey → ObjectId` cache, cache `pred_multi` by `multi_version`, cache vocabulary settings in `Db`, guard `QueryEngine::run_hook` with an `AtomicBool`, and default `OpenOptions::readers` to `available_parallelism().clamp(4, 8)`.
- **redb storage & write engine (`tm-redb`, `tm-store`, `tiramemsu`)**:
  - Open `RedbRead` tables lazily via `OnceLock` and share a single read snapshot across settings lookup, planning, and execution.
  - Hold open redb `Table` handles across a write transaction (scoped write session), replace heap-allocated `Vec<u8>` permutation/log keys with stack arrays (`[u8; 32]`, `[u8; 40]`, `[u8; 16]`), accumulate `pred_stats` deltas per predicate until commit, and add zero-allocation callback/existence/count fast paths (`ReadStore::scan_each`, direct `count`).
  - Persist `multi_seen` and `schema_cache` on `tm_store::Engine` and return the retracted predicate from `WriteStore::retract`.
- **Native query runner (`tm-native`)**:
  - Gate `Bgp` explain formatting and `describe()` term lookups behind `collect_plan: bool` (off during `execute`).
  - Use `ReadStore::scan_each` in index nested loop joins and path neighbour fetching, eliminate double-sorting in `StoreFetch`, and reuse `StoreFetch` caches across outer rows in `path::eval`.
  - Replace recursive `FxHashMap` `Trie` in `Bgp::generic_join` with a flat sorted CSR trie and reusable recursion scratch buffers.

## Capabilities

### New Capabilities
<!-- None: all changes refine existing storage and query execution capabilities without introducing new file formats or user-facing subsystems. -->

### Modified Capabilities
- `storage-format`: Add memory/I/O PRAGMA tuning (`temp_store = MEMORY`, configurable `cache_size` and reader `mmap_size`, `query_only` on readers), growth-scaled automatic `ANALYZE` trigger, and cross-transaction writer caches (`pred_multi`, predicate schema) while keeping format version 6 unchanged.
- `sql-execution`: Eliminate per-bind STAT4 re-preparation via `SQLITE_DBCONFIG_ENABLE_QPSG` + statistics-driven `CROSS JOIN` BGP ordering (keeping zero data in SQL text), lower empty-volatile Cypher patterns to plain `PTriple`, shard shared term/encode caches, and scale default reader pool size.
- `redb-storage`: Lazy table opening in `RedbRead`, single-snapshot query execution, held write-transaction tables with stack keys and per-tx batched `pred_stats`, and callback/fast-count `ReadStore` extensions while keeping redb layout 2 unchanged.
- `native-query-execution`: Gate explain plan formatting off the execution hot path, use allocation-free callback scans for INLJ and paths, eliminate path double-sorting, and use a flat CSR trie for cyclic `generic_join`.

## Impact

- **Crates touched**: `tm-core`, `tm-rusqlite`, `tm-store`, `tm-redb`, `tm-exec`, `tm-native`, `tiramemsu` (plus `tm-wasm` capability guard for `mmap_size`).
- **Public API**: Additive `OpenOptions` fields (`sqlite_cache_size`, `sqlite_mmap_size`, `sqlite_wal_autocheckpoint`) with `Default` preserved; additive default-implemented methods on `ReadStore` (`scan_each`) and `Backend` (`write_with`); unchanged file formats (SQLite format 6, redb layout 2).
- **`lat.md/` sections touched**:
  - `[[storage#Schema]]`, `[[storage#Term Dictionary]]`, `[[storage#redb Layout]]`
  - `[[architecture#Connections and Concurrency]]`, `[[architecture#Storage Backends]]`
  - `[[query#Physical Planning#Join Ordering]]`, `[[query#Native Runner]]`
  - `[[backends#Snapshot Readers]]`, `[[backends#Hybrid Join Engine]]`
- **Binding decisions & constraints**:
  - `[[constraints#Same Logical Database]]` (`constrains` — both backends keep identical logical rows, eids, counters, and query results)
  - `[[constraints#Crash Consistency]]` (`constrains` — `temp_store = MEMORY` only affects intra-process statement journals; WAL / redb durability guarantees unchanged)
  - `[[constraints#No Unsafe Code]]` (`constrains` — all held-table, sharded-cache, and CSR-trie implementations stay `#![forbid(unsafe_code)]`)
  - `[[constraints#Never Forget]]` (`constrains` — all SQLite invariant triggers and append-only guarantees remain intact)
  - `[[constraints#Read Performance First]]` (`constrains` — no transactional guarantee or security invariant traded for speed)
  - `[[constraints#Single Writer]]` (`constrains` — removing per-1000-commit `ANALYZE` stalls and reducing per-statement write work shortens single-writer lock hold time)
- **Requirements modified**:
  - `[[openspec:storage-format#Tables are STRICT and the journal is WAL]]`
  - `[[openspec:storage-format#Planner statistics are part of the store]]`
  - `[[openspec:sql-execution#Join order from statistics]]`
  - `[[openspec:sql-execution#Triple pattern compilation]]`
  - `[[openspec:redb-storage#Readers without a pool]]`
  - `[[openspec:redb-storage#Exact predicate statistics]]`
  - `[[openspec:native-query-execution#Native explain]]`
  - `[[openspec:native-query-execution#Worst-case-optimal cyclic joins]]`
