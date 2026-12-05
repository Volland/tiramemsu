# Design

## Context

See `proposal.md` (Why) and `docs/performance-review.md` for the profiling evidence across both SQLite (`tm-core` + `tm-rusqlite` + `tm-exec`) and redb (`tm-redb` + `tm-store` + `tm-native`).

External constraints that bind every decision below:
- `[[constraints#Same Logical Database]]` (`constrains`, strength `must`): SQLite format 6 and redb layout 2 stay unchanged; every transaction and query must yield identical eids, counters, and results across backends.
- `[[constraints#Crash Consistency]]` (`constrains`, strength `must`): no optimization may allow a crash to corrupt a file or lose durable commits.
- `[[constraints#No Unsafe Code]]` (`constrains`, strength `must`): `#![forbid(unsafe_code)]` across the entire workspace; held redb tables and sharded caches must be 100% safe Rust.
- `[[constraints#Never Forget]]` (`constrains`, strength `must`): all SQLite invariant triggers (`triple_no_delete`, `triple_retract_once`, `triple_no_replace`, date guards) remain active.
- `[[constraints#Single Writer]]` (`constrains`, strength `must`): shortening writer-held work directly improves concurrency.

## Goals / Non-Goals

**Goals:**
- Cut SQLite bulk load by ~4–6× (`temp_store = MEMORY` + writer `cache_size`), eliminate per-1000-commit `ANALYZE` stalls, unlock multi-core SQLite read scaling (`QPSG` + `CROSS JOIN` BGP ordering + reader `mmap_size` + sharded caches), and eliminate the 38× Cypher empty-volatile regression.
- Cut redb point-lookup latency by ~30–40% (lazy `OnceLock` tables + single snapshot per query + gated explain formatting), cut redb write/bulk-load overhead by ~25–35% (held write tables + stack keys + batched `pred_stats`), and close the 2.5× redb path gap and cyclic-join allocation overhead (`scan_each` + single-sort paths + flat CSR trie).
- Preserve 100% compatibility with existing SQLite format 6 and redb layout 2 database files (including redb 4.4 fixtures).

**Non-Goals:**
- Changing SQLite format version 6 or redb layout 2 (e.g., dropping `l_ops`/`l_sop`, merging live/hist tables, or removing triggers). Those remain future layout-3 / format-7 candidates.
- Changing `sql-execution#One parameterised SQL statement per query` to inline data literals into SQL text.
- Adding background group-commit batching or background WAL checkpoint threads (deferred to a follow-up concurrency change).

## Decisions

### Decision 1: SQLite Memory Statement Journals, Page Cache, and Reader Memory Mapping
- **Choice**: Configure `PRAGMA temp_store = MEMORY` on SQLite connections, default writer `cache_size` to 64 MiB (`OpenOptions::sqlite_cache_size`), default native reader `mmap_size` to 256 MiB (`OpenOptions::sqlite_mmap_size`, 0 on WASM/hosts without mmap), default `wal_autocheckpoint` configurable (`OpenOptions::sqlite_wal_autocheckpoint`), and `PRAGMA query_only = ON` on pooled readers.
- **Alternatives rejected**: Dropping `RAISE(ABORT)` triggers (violates `[[constraints#Never Forget]]`); using `SQLITE_CONFIG_STMTJRNL_SPILL` via FFI (violates `[[constraints#No Unsafe Code]]`).
- **Relations**:
  - `motivated_by:: [[constraints#Single Writer]] {weight: primary}`
  - `motivated_by:: [[constraints#Crash Consistency]] {weight: secondary}` (statement journals are intra-process only; WAL crash recovery is unaffected)

### Decision 2: Growth-Scaled Automatic `ANALYZE`
- **Choice**: Track `last_analyzed_statements` (initialized from `triple` row count on open/analyze) and `mutated_since_analyze` in `Stats`. Trigger automatic `ANALYZE` + `PRAGMA optimize` + `refresh_readers` when `mutated_since_analyze >= max(optimize_every, last_analyzed_statements / 4)` (or on `BulkImport::finish` / `Db::optimize`).
- **Alternatives rejected**: Disabling automatic `ANALYZE` completely (breaks `[[openspec:storage-format#Planner statistics are part of the store]]`); keeping fixed `every = 1000` commits (O(commits × N) amortized stalls).
- **Relations**:
  - `motivated_by:: [[constraints#Single Writer]] {weight: primary}`
  - `supersedes:: [[query#Physical Planning#Join Ordering]] {reason: "scales analysis frequency logarithmically with data size"}`

### Decision 3: Eliminate `sqlite3Reprepare` via `SQLITE_DBCONFIG_ENABLE_QPSG` + Statistics-Driven `CROSS JOIN`
- **Choice**: Enable `SQLITE_DBCONFIG_ENABLE_QPSG` on `tm-rusqlite` connections (safe rusqlite `Connection::set_db_config` API), and in `tm-exec` (`sqlgen`), order multi-pattern BGPs (≥ 2 triple patterns) using greedy-from-every-first-pattern cardinality estimation (reading bounded probes / cached predicate counts on the snapshot) and emit `CROSS JOIN` in the chosen order. All data values stay bound as SQL parameters.
- **Alternatives rejected**: Inlining predicate IDs as SQL literals (violates `[[openspec:sql-execution#One parameterised SQL statement per query]]` and `Stable text across constant values`); enabling `QPSG` without `tm-exec` BGP ordering (breaks `[[openspec:sql-execution#Join order from statistics]]` on skewed joins).
- **Relations**:
  - `motivated_by:: [[constraints#Read Performance First]] {weight: primary}`
  - `motivated_by:: [[constraints#No Unsafe Code]] {weight: secondary}`

### Decision 4: Empty-Volatile Lowering in Planner
- **Choice**: Expose `has_volatile(&mut self, key: ObjectId) -> Result<bool>` on `PlanSource` (checking `EXISTS (SELECT 1 FROM volatile WHERE key = ?1 LIMIT 1)` or an even cheaper cached `volatile_empty` / `volatile_keys` check). When false under `Now`, `Planner` lowers a Cypher property pattern directly to `Node::Triple` instead of `Node::Volatile`, eliminating the un-flattenable `UNION ALL` subquery on SQLite.
- **Alternatives rejected**: Rewriting `Gen::volatile` with `LEFT JOIN` (still prevents `live_pos(p, o)` index seeks on property equality filters like `{name: 'User 7'}`).
- **Relations**:
  - `motivated_by:: [[constraints#Read Performance First]] {weight: primary}`

### Decision 5: Sharded Concurrent Term Caches & Positive-Only Read Encoding Cache
- **Choice**: Replace single `Mutex<LruCache>` in `tm_exec::TermCache`, `tm_core::TermReader`, and `tm_store::TermCache` with a 32-shard `RwLock`/SLRU (or clock) cache storing `Arc<Value>` / `Arc<Term>` (zero-contention reads, bounded memory, safe Rust). Add a 32-shard positive-only `TermKey → ObjectId` cache in `QueryEngine` used under `CacheMode::Shared` (safe because terms are immutable and never deleted; misses still probe storage). Cache `pred_multi` keyed by `meta.multi_version`, cache vocabulary settings on `Db` invalidated on writes touching settings predicates, guard `QueryEngine::run_hook` with `AtomicBool`, and default `OpenOptions::readers` to `available_parallelism().clamp(4, 8)`.
- **Alternatives rejected**: External lock-free cache crate requiring `unsafe` or heavy deps (keep minimal safe Rust); caching negative term misses (unsound under concurrent writers).
- **Relations**:
  - `motivated_by:: [[constraints#Read Performance First]] {weight: primary}`
  - `motivated_by:: [[constraints#Never Forget]] {weight: secondary}` (immutability of terms makes positive caching sound)

### Decision 6: Lazy `RedbRead` Tables & Single Snapshot per Query
- **Choice**: Store `ReadTransaction` inside `RedbRead` and wrap each of the 24 `ReadOnlyTable` handles in `std::sync::OnceLock` (fixed arrays `[OnceLock<...>; 6]` for `live` and `[OnceLock<...>; 3]` for `hist`), opening each table on first access. Pass a single `&dyn ReadStore` snapshot through settings resolution, planning, execution, and decoding in `tiramemsu/src/view.rs`, `sparql.rs`, and `cypher.rs`.
- **Alternatives rejected**: Keeping eager table opening (40% of point-query time); using `RefCell` (breaks `Sync` required by `ReadStore::as_sync` for parallel morsels).
- **Relations**:
  - `motivated_by:: [[backends#Snapshot Readers]] {weight: primary}`
  - `motivated_by:: [[constraints#No Unsafe Code]] {weight: secondary}`

### Decision 7: Scoped Held-Table Write Session, Stack Keys, and Batched `pred_stats` on redb
- **Choice**: Add `Backend::write_with(&self, f: &mut dyn FnMut(&mut dyn WriteStore) -> Result<bool>) -> Result<()>` (with a default implementation delegating to `Backend::write`) so `RedbStore` can create `WriteTransaction` on the stack and hold lazily-opened `Table<'txn, ...>` handles in a `RedbWriteSession<'txn>` struct for the entire transaction — zero `unsafe`, zero self-referential crates! Replace heap-allocated `Vec<u8>` keys in `tm-redb` (`live_key`, `hist_key`, `log_add`, `log_ret`, `volatile`, `embedding`) with fixed stack arrays (`[u8; 32]`, `[u8; 40]`, `[u8; 16]`) and `Prefix` in `prefix_count`. Buffer `pred_stats` entries in `FxHashMap<i64, (u64, u64, u64)>` inside `RedbWriteSession` and flush each dirty predicate once before `commit()`.
- **Alternatives rejected**: Self-referential crate like `ouroboros`/`yoke` (adds unsafe/dependency risk); keeping per-operation `open_table` (23% of bulk load).
- **Relations**:
  - `motivated_by:: [[constraints#No Unsafe Code]] {weight: primary}`
  - `motivated_by:: [[constraints#Single Writer]] {weight: primary}`

### Decision 8: Zero-Allocation `ReadStore::scan_each`, Single-Sort Native Paths, Gated Explain, and Flat CSR `Trie`
- **Choice**:
  1. Add `ReadStore::scan_each(&self, pat: Pattern, scope: Scope, f: &mut dyn FnMut(&StmtRow) -> Result<ControlFlow<()>>) -> Result<()>` (default impl over `scan`; `RedbRead` iterates the redb `Range` directly without `Box<dyn Iterator>`). Implement `RedbRead::count` directly on `Range::take(cap).count()` without row decoding.
  2. Gate `Bgp::plan` and `Bgp::describe()` behind `collect_plan: bool` (`false` in `execute`, `true` in `explain`).
  3. Update `tm-native/src/path.rs` (`StoreFetch`) to stream via `scan_each` directly into `Vec<Nb>` (eliminating `scan_eid`'s intermediate `Vec` + first sort) and hoist `StoreFetch`/`rv`/`sys` reuse across outer rows in `path::eval`.
  4. Replace `Bgp::generic_join`'s recursive `FxHashMap<i64, Trie>` with a flat CSR sorted-array trie (`levels: Vec<Level>` where each level has contiguous `keys: Vec<i64>` and `offsets: Vec<u32>` / leaf `counts: Vec<u64>`) and precomputed per-depth participant lists + reusable scratch buffers in `descend`.
- **Alternatives rejected**: Keeping `Box<dyn Iterator>` per INLJ probe and per frontier node; building a B-tree cursor LFTJ directly over redb (would require layout/cursor changes and still needs sorted intersection for history/valid-time filtered patterns).
- **Relations**:
  - `motivated_by:: [[backends#Hybrid Join Engine]] {weight: primary}`
  - `motivated_by:: [[constraints#Read Performance First]] {weight: primary}`

## Risks / Trade-offs

- **[Risk] `PRAGMA mmap_size` on corrupted/truncated files causes `SIGBUS`** → Mitigation: Expose `OpenOptions::sqlite_mmap_size` (0 disables mmap); disable automatically on WASM/non-native hosts; document in `OpenOptions`.
- **[Risk] `PRAGMA temp_store = MEMORY` increases peak RAM during huge transactions or `ANALYZE`** → Mitigation: Statement journals only hold pages modified by one single statement (typically ~10 pages = 40 KiB); `BulkImport` chunks stay bounded; expose pragma knob if needed.
- **[Risk] `SQLITE_DBCONFIG_ENABLE_QPSG` + `CROSS JOIN` changes golden SQL snapshots for multi-pattern BGPs** → Mitigation: Single-pattern SQL is unchanged; multi-pattern BGPs stay 100% parameterised with deterministic alias/param order; update `insta` golden snapshots and verify `join_order.rs` + full differential test suite.
- **[Risk] Cross-transaction `schema_cache` / `multi_seen` could go stale if another process writes to the SQLite file** → Mitigation: Check `PRAGMA data_version` at `Tx::begin` (cheap 1-integer in-memory SQLite pragma) and clear caches whenever `data_version` changes.
- **[Risk] Existing uncommitted fork/review edits in `crates/tm-redb/src/store.rs` and `lat.md/`** → Mitigation: Stage and commit only files/hunks belonging to this change so existing uncommitted fork work stays untouched.
