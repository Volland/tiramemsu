# Performance review: write and read workloads (tiramemsu 0.13.0)

Reviewed on 2026-12-05 at commit `acdeedc` plus the uncommitted fork work. The review read the storage and query specs in `lat.md/` (`storage`, `backends`, `architecture`, `constraints`, `query`), the write engines (`tm-core`, `tm-store`, `tm-redb`), the read path (`tm-exec`, `tm-native`, the facade) and the benchmark records in `bench/`. Every finding below was then measured or profiled; nothing in the engine was changed.

## Verdict

The architecture is sound and needs no redesign for speed. Most of the cost found is in a few places that sit outside the design: SQLite settings that were never set, work repeated on every query, and bookkeeping done once per statement that could be done once per transaction.

Five changes account for most of the available gain:

| # | Change | Workload | Measured effect |
|---|---|---|---|
| 1 | Keep SQLite's statement journal in memory (`temp_store = MEMORY`) and give the writer a larger page cache | SQLite bulk load and multi-statement transactions | Load of 301 000 statements 25.7 s → 4.5 s (5.7×); 100-statement transactions 63 → 22 µs per statement |
| 2 | Stop SQLite re-planning the generated SQL on every execution | SQLite reads | Point query 35 → 18 µs; four reader threads 27 000 → 88 000 queries/s |
| 3 | Memory-map the file for readers (on top of 2) | SQLite concurrent reads | Four threads 88 000 → 156 000 queries/s; eight threads 40 000 → 126 000 |
| 4 | Trigger `ANALYZE` by data growth, not every 1000 commits | SQLite single-statement writes | Removes a 0.39 s stall per 1000 commits; mean commit 572 → 153 µs at this size |
| 5 | Open redb tables lazily and use one snapshot per query | redb reads | Opening snapshots is 40 % of a point query today; expected 36 → about 24 µs |

Changes 1, 3 and 4 are a few lines each. Change 2 needs a design choice (three options are given under [R1](#r1-every-execution-is-re-planned-by-sqlite)). Change 5 is a contained refactor of `RedbRead`.

None of the five trades a transactional guarantee for speed, which `lat.md/constraints#Read Performance First` forbids. The trade-offs that do exist are named with each finding.

## How it was measured

- **Probe:** `docs/review-results/perf-probe/` is a small program outside the workspace. It sets SQLite pragmas through the host's registration hook (`RusqliteHost::with_register`), so the engine ran unmodified. Raw output is in `results.log` beside it.
- **Data:** 301 185 statements of the WatDiv-style graph (`tm_bench::gen::watdiv(300000, 7)`), loaded through `Db::bulk_import` in chunks of 50 000.
- **Machine:** Apple M2 Max, 12 threads, macOS, release build.
- **Profiles:** macOS `sample`, six seconds per loop. Percentages below are shares of the worker thread's time.
- **Limits:** one run per figure, one machine, one scale. Treat differences under about 10 % as noise. The eight-thread figures include efficiency cores. The published benchmark in `bench/backends/` was not rerun.

## Baseline

| Measure | SQLite | redb |
|---|---|---|
| Bulk load | 92.7 µs per statement | 27.9 µs per statement |
| One-statement transaction, median | 147 µs | 137 µs |
| One-statement transaction, mean | 572 µs | 187 µs |
| One-statement transaction, slowest | 387 ms | 14.8 ms |
| 100-statement transactions | 68.5 µs per statement | 38.2 µs per statement |
| Query that touches no data | 7.0 µs | 17.0 µs |
| Point query, random subject | 51.3 µs | 35.8 µs |
| Two-hop query, 1 / 2 / 4 / 8 threads | 22 700 / 42 700 / 29 300 / 17 900 per s | 27 300 / 42 300 / 76 700 / 79 600 per s |
| File size | 67 MB | 570 MB |

Three things stand out. SQLite readers get slower past two threads. A one-statement transaction costs about five times as much per statement as a batched one on both engines. On SQLite the mean commit is four times the median, because of one stall per 1000 commits.

---

## Write path: SQLite

### W1. The statement journal goes to a temporary file

**Priority: high. Effort: one line.**

- **Evidence:** in the bulk-load profile 84 % of the time is `pwrite`, and about 76 % of the load is `subjournalPageIfRequired → unixWrite` under `sqlite3BtreeInsert`. The engine's own checks before the `INSERT` are under 10 %.
- **Cause:** the invariant triggers (`triple_no_replace`, `triple_add_date`, `term_no_replace`, `tx_no_replace` in `crates/tm-core/src/storage/ddl_v1.sql:90` and `ddl_date_guards.sql`) contain `RAISE(ABORT)`. SQLite must then be able to undo each statement on its own, so it copies every page the statement modifies into a statement journal first. An assert modifies about ten B-tree pages, and that journal is a file on disk by default.
- **Fix:** `PRAGMA temp_store = MEMORY` on the writer, in `configure_writer` (`crates/tm-core/src/storage/mod.rs:94`). The triggers stay as they are.
- **Measured:** load 25.7 s → 7.1 s; 100-statement transactions 63.0 → 23.3 µs per statement. One-statement transactions do not change.
- **Safety:** the statement journal only serves a rollback inside the running process. Crash recovery uses the write-ahead log, which is unaffected.
- **Side effect:** sorts and `ANALYZE` scratch space also move to memory. If that matters, `sqlite3_config(SQLITE_CONFIG_STMTJRNL_SPILL, -1)` moves only the statement journal.

### W2. The writer's page cache is SQLite's default of 2 MiB

**Priority: high. Effort: one line plus an option.**

- **Evidence:** no code sets `cache_size`, `mmap_size` or `wal_autocheckpoint`; the only pragmas are `synchronous`, `recursive_triggers` and `journal_mode` (`storage/mod.rs:94-100`, `:127`).
- **Cause:** nine indexes take inserts at random positions, so a large transaction keeps evicting and re-reading pages.
- **Fix:** set `cache_size` on the writer and expose it in `OpenOptions`, as redb's `cache_size` already is. 64 MiB is a reasonable default.
- **Measured:** on top of W1, with 256 MiB: load 7.1 s → 4.5 s. Without W1 the gain is about 10 %, because the journal dominates.

After W1 and W2 SQLite loads this data faster than redb (4.5 s against 8.4 s).

### W3. A full ANALYZE runs inside every 1000th commit

**Priority: high. Effort: small.**

- **Evidence:** `Stats::after_commit` (`crates/tm-core/src/storage/stats.rs:44`) runs `ANALYZE` then `PRAGMA optimize` after every `optimize_every` commits (default 1000), while the writer lock is held. At 301 000 statements one analysis takes 0.38 s. In the 5000-commit test the slowest commit was 387 ms and the mean was 572 µs; with the trigger off the mean is 153 µs.
- **Cost model:** the analysis reads every index, so its time grows with the file while the trigger stays at 1000 commits. The amortised cost per commit therefore grows with the database. At this size it is already about two thirds of the wall time of a one-statement write workload.
- **Second effect:** each analysis bumps the schema cookie (`refresh_readers`, `stats.rs:88`), so every pooled reader discards and re-prepares its cached statements.
- **Fix:** trigger on growth instead of commit count, for example when the statement count has grown by a quarter since the last analysis. The number of analyses then grows with the logarithm of the data instead of linearly with commits. `bulk_import` already defers the trigger and can stay as it is.
- **Longer term:** redb keeps exact per-predicate statistics in each write transaction and needs no analysis. The same counters on SQLite would let `tm-exec` choose the join order itself, which also resolves R1.

### W4. A commit is mostly WAL writes, and the checkpoint runs inline

**Priority: medium. Effort: small for the checkpoint, medium for batching.**

- **Evidence:** with the analysis trigger off, a one-statement commit takes 182 µs. `COMMIT` is 80 % of it: 64 % writing WAL frames and 16 % the automatic checkpoint, of which 9 % is `fsync`. The engine's own work is 15 %.
- **Cause:** one assert dirties a page in each B-tree it touches (the table, nine indexes, `tx`, `tx_instant`, `meta`, the dictionary: fifteen to twenty by count, not measured), and each is written as its own WAL frame. SQLite checkpoints every 1000 WAL pages, which is about every 60 such commits, on the committing thread.
- **Fix, checkpoint:** raise `wal_autocheckpoint`, or turn it off and run `wal_checkpoint(PASSIVE)` from a maintenance thread, as the redb flusher does for durability. Measured with 20 000 pages: 99th percentile 1298 → 238 µs and mean 153 → 130 µs, but one 44 ms pause when the larger checkpoint did run. That pause is why it belongs on another thread.
- **Fix, batching:** 100 statements in one transaction cost 63–68 µs each today and 22 µs with W1 and W2, against 115–150 µs alone. A group commit in the facade, which runs several queued logical transactions in one storage commit and keeps one transaction number each, would give agents that write one fact at a time most of that. Under `Durability::Normal` it loses nothing: that mode already allows the newest commits to be lost.
- **Fix, fewer B-trees:** every index removed saves one page write per commit. The benchmark-gated candidate in `lat.md/storage#Measured Footprint` (history indexes only for retracted rows) would save three.

### W5. Per-statement engine work that will matter after W1

**Priority: low.**

All of this is under 10 % of the load today, so it should wait until W1 and W2 are in.

- `find_overlapping` and `record_multi` (`crates/tm-core/src/engine/ops.rs:361`, `engine/mod.rs:787`) each probe the same `(s, p, o)` prefix. One query over `hist_spo` returning `eid, t_ret, v_from, v_to` answers both.
- `record_multi` asks the database on every insert unless this transaction already found a duplicate. The committed `pred_multi` set is small and could be cached in the store, keyed by `multi_version`.
- The predicate's IRI is cloned four times per assert (`iri_of` in `write`, twice in `check_statement_references`, once in `is_flag_predicate`), and `check_known` clones three `Term` rows. A per-transaction map from predicate id to its flags removes all of it.
- `schema_cache` is cleared on every retraction (`engine/mod.rs:863`), so a transaction that retracts and asserts in turn re-reads each predicate schema.
- `Counters::store` (`storage/meta.rs:80`) issues up to four `UPDATE` statements per commit; one statement would do.

---

## Write path: redb

### W6. Tables are opened once per operation

**Priority: high. Effort: medium.**

- **Evidence:** `open_table` is 23 % of the bulk load and 8 % of a one-statement commit. `RedbWrite::table` (`crates/tm-redb/src/store.rs:829`) opens a table for every call, and `insert_statement` (`:1081`) makes about fifteen such calls per statement.
- **Cause:** the comment on `RedbWrite` gives the reason: the transaction must not borrow from itself.
- **Fix:** hold the `Table` handles for the life of the write transaction. Two ways that keep `forbid(unsafe_code)`: give the engine a scoped write API (`backend.write(|w| …)`) so the handles can borrow the transaction on the stack, or use a self-referential holder crate.
- **Expected:** about 15–20 % off the load.

### W7. Predicate statistics are read and written per statement

**Priority: medium. Effort: small.**

- **Evidence:** `get_stats`, `put_stats` and two `prefix_count` range scans are 11 % of the load (`store.rs:1109-1117`).
- **Fix:** keep the deltas per predicate in the write transaction and write each predicate once at commit. The distinct-subject and distinct-object checks can look at the neighbouring keys when the `l_pso` and `l_pos` rows are inserted, instead of running a separate range scan.

### W8. Commit cost follows the number of tables touched

**Priority: medium. Effort: a layout change, so benchmark first.**

- **Evidence:** the commit is 52 % of a one-statement write. Inside it, flushing table roots into redb's table tree is 32–41 %, checksums of dirty pages 26 %, `PageAllocator::uncommitted` 15 % and `fsync` 11 %. One assert touches fourteen tables.
- **Option:** keep the six live permutations in one table whose key starts with a one-byte permutation tag, and the three history permutations in another. An assert would then touch about six tables, a statement would open five instead of fifteen, and a snapshot would open fewer too (R5). Keys grow by one byte.
- **Cost:** this is layout 3 and needs an in-place upgrade or `tm convert`. The gain should be measured on a branch first.
- **Upstream:** `PageAllocator::uncommitted` is inside redb. A 15 % share of every non-durable commit is worth an issue there.

### W9. Smaller items

**Priority: low.**

- **Duplicate checks:** `insert_statement`, `insert_term`, `insert_tx` and `insert_embedding` read a key before inserting it. redb's `insert` returns the previous value, so the check can follow the insert and restore the old value in the rare duplicate case.
- **Reads inside a write transaction:** `RedbWrite::scan` (`store.rs:906`) collects the whole range into a vector. A Cypher or SPARQL update whose `MATCH` covers a large predicate loads all of it. It should stream or be bounded.
- **File size and write count:** the history tables repeat every live row. On redb the native runner can merge a live cursor with a retracted-only cursor, without the SQL flattening problem that gates the same idea on SQLite. An assert would write eight trees instead of eleven and the file would shrink by roughly a quarter. As-of reads would need two seeks, so the as-of benchmarks are the gate.
- **Six live permutations:** `l_sop` and `l_ops` only serve joins whose predicate is a variable. Counting which permutations the benchmark corpus actually scans (`access_path`) would show whether they earn their two writes per assert.

---

## Read path: SQLite

### R1. Every execution is re-planned by SQLite

**Priority: high. Effort: medium; needs a decision.**

- **Evidence:** `sqlite3Reprepare` is 38 % of a single-threaded point query and 83 % of the time with eight reader threads. With eight threads, 9900 of 15 600 samples are waits on one lock, called from `sqlite3Malloc` and the frees of the SQL parser and planner.
- **Cause:** generated SQL binds constants as bare `?N` (`crates/tm-core/src/exec.rs:437`). With STAT4 samples SQLite then re-prepares the statement on each bind so that it can plan by the value. `lat.md/query.md:212` records this as intended for joins. The planner allocates heavily, and SQLite's allocator keeps its statistics under one global mutex, so readers queue behind each other.
- **Confirmed by experiment:** `SQLITE_DBCONFIG_ENABLE_QPSG` switches the re-preparation off. Point query 35.0 → 18.1 µs, random point 44.9 → 27.7 µs, and the two-hop query at 1 / 2 / 4 threads 26 400 / 48 700 / 27 500 → 44 300 / 76 800 / 88 600 per second.
- **Trade-off:** that switch also stops planning by value, which the four-pattern measurement in `query.md:208` depends on. It proves the cost; it is not automatically the fix.
- **Options:**
  1. Write predicate ids into the SQL as literals and bind subject and object constants as `+?N`. Skew between predicates is still seen at the first prepare, a query template compiles once per predicate set, and the 256-entry statement cache holds them. This keeps today's plans for the common case.
  2. Choose the join order in `tm-exec` from engine-kept predicate statistics and pin it with `CROSS JOIN`, binding everything as `+?N`. This is the redb design and also retires `ANALYZE` (W3). More work.
  3. Offer the switch as an open option for deployments that want latency over plan quality.
- **Recommendation:** option 1 now, option 2 when W3's longer-term change is taken up.

### R2. All readers share one page-cache lock

**Priority: high after R1. Effort: one line plus an option.**

- **Evidence:** with re-planning off, eight threads still reach only 40 000 queries/s, and all 8300 lock waits come from `pcache1Fetch` and `pcache1Unpin`.
- **Cause:** the bundled SQLite of `libsqlite3-sys` is compiled with `SQLITE_ENABLE_MEMORY_MANAGEMENT`, which puts every connection's page cache in one group behind one mutex.
- **Fix:** `PRAGMA mmap_size` on reader connections (`configure_reader`, `storage/mod.rs:99`). Pages read from the main file then bypass the page cache. It also removes the `pread` calls that are 12–15 % of a single-threaded query.
- **Measured (with R1's switch):** 1 / 2 / 4 / 8 threads 44 300 / 76 800 / 88 600 / 40 000 → 47 700 / 87 800 / 156 200 / 125 800 per second. Without R1 the gain is under 10 %, because re-planning dominates.
- **Risks:** an I/O error on a mapped file is a signal, not an error code, and a file truncated by another process is fatal. Make it an option, on by default for native hosts and off for WebAssembly.
- **Also:** `sqlite3_config(SQLITE_CONFIG_MEMSTATUS, 0)` once at host start removes the allocator mutex for every remaining allocation. The binaries the project ships (CLI, MCP server, wheels) can also be built without `SQLITE_ENABLE_MEMORY_MANAGEMENT` through `LIBSQLITE3_FLAGS`.

### R3. The default reader pool is four

**Priority: low. Effort: trivial.**

`OpenOptions::default()` sets `readers: 4` (`crates/tiramemsu/src/db.rs:166`). Once R1 and R2 are in, throughput follows the core count, so the default should follow `available_parallelism`, capped at about eight. The benchmark's 16-thread row runs on this default and measures the pool.

---

## Read path: redb and the native runner

### R4. A snapshot opens all 26 tables, twice per query

**Priority: high. Effort: small.**

- **Evidence:** opening one snapshot takes 6.1 µs. `RedbRead::new` (`store.rs:498`) is 40 % of a point query, 36 % of it in `open_table`. A query that touches no data costs 17 µs on redb against 7 µs on SQLite.
- **Cause:** every table is opened eagerly, including text, embedding, volatile and lineage tables that a join never reads. `View::sparql_env` (`crates/tiramemsu/src/sparql.rs:122`) then opens a first snapshot for the vocabulary settings and `run_prepared` a second for the query (`view.rs:114`).
- **Fix:** open each table on first use (`OnceCell` per table) and pass one snapshot through settings, planning and execution.
- **Expected:** about 12 µs off every query, so a point query near 24 µs. It also halves the calls into redb's transaction tracker, which is the second largest lock wait with eight threads.
- **Correctness note:** today the settings and the query can come from two different snapshots. One snapshot fixes that as well.

### R5. No early exit for LIMIT, and ORDER BY sorts everything

**Priority: medium. Effort: medium.**

- **Evidence:** `Exec::root` and `Node::OrderLimit` (`crates/tm-native/src/exec.rs:285-386`, `:506`) evaluate the whole input, sort it fully, then slice. A `LIMIT` without `ORDER BY` still computes every row.
- **Why it matters:** recall queries for an agent are mostly "the latest k" or "the best k".
- **Fix:** a bounded heap for `ORDER BY … LIMIT k`; for `LIMIT k` alone, stop the last join step once k rows have passed the filters.

### R6. Rows are copied and boxed above the join

**Priority: medium. Effort: medium.**

- **Evidence:** inside a basic graph pattern rows are flat `i64` slices, which is good. At its edge every row becomes a `Vec<V>` (`bgp.rs:910`), `root` clones each row up to three times (`exec.rs:315-343`), and `aggregate` (`:1331`) allocates a `Vec<Key>` per input row. The Cypher aggregate at 10⁶ statements takes 372 ms in `bench/backends`.
- **Fix:** keep id columns flat through project, distinct and aggregate, and decode only the rows that survive. Counting grouped by an id column needs no `V` at all.

### R7. Each index probe allocates

**Priority: medium. Effort: medium.**

- **Evidence:** `ReadStore::scan` returns `Box<dyn Iterator>`, and `Bgp::scan` (`bgp.rs:429`) collects it into a `Vec<StmtRow>`. A nested-loop join over N rows therefore makes two heap allocations per probe and decodes all eight fields of every row when it needs one or two.
- **Fix:** a scan that takes a callback or fills a reusable buffer, with the wanted columns named. The trait change is additive.

### R8. Paths on redb

**Priority: medium. Not profiled here.**

`bench/backends` has the shortest path at 3.9 s on redb against 1.6 s on SQLite at 10⁶ statements, and the path engine was outside the `tune-native-runner` change. `crates/tm-native/src/path.rs:178-225` fetches neighbours with one collected scan per node, so R7 applies directly. Profile it before changing it.

---

## Shared front end

### F1. Nothing is kept between two runs of the same query

**Priority: medium. Effort: small for settings, medium for the cache.**

- **Evidence:** per call, `View::sparql_with` (`sparql.rs:220`) reads the settings, parses, lowers, validates, plans and generates SQL. On SQLite, parsing and lowering are 8 %, the planner 7 % and the settings read 7 % of a point query. On redb the settings read is 23–31 %, because it opens its own snapshot (R4).
- **Fix, settings:** cache the vocabulary and prefix table in `Db` and drop the cache when a transaction writes them.
- **Fix, plans:** a small LRU from query text to the prepared query, keyed with the settings version, `multi_version` and the view kind.
- **Fix, API:** prepared queries with parameters in the facade and the JSON bridge, so an agent's query templates skip parsing. Cypher already takes `$params`; SPARQL takes them only for time-respecting scopes.

### F2. One mutex guards the shared term cache

**Priority: medium. Effort: small.**

- **Evidence:** `TermCache` is a `Mutex<LruCache<i64, Value>>` (`crates/tm-exec/src/decode.rs:31`), locked for every decoded dictionary cell, with the value cloned under the lock. It is the largest lock wait in the redb eight-thread profile, where throughput is flat from four threads to eight (76 700 → 79 600 per second). `TermReader` in `tm-core/src/term.rs:397` has the same shape.
- **Fix:** look in a per-query map first, shard the shared cache by id, and store `Arc`-backed values so that a hit copies a pointer. An LRU needs a write lock on every hit; a clock policy does not.

### F3. Results are copied three times before the caller sees them

**Priority: low. Effort: small.**

On SQLite every raw row is buffered (`exec.rs:157`) and then decoded into a second set of rows. `to_solutions` (`sparql.rs:57`) then clones every value into a third, and the bindings serialise that to JSON. `to_solutions` can take the result by value, and the decoder can run while rows stream if missing terms are fetched in one batch afterwards.

### F4. The test hook locks on every query

**Priority: low. Effort: trivial.**

`QueryEngine::run_hook` (`crates/tm-exec/src/lib.rs:227`) takes a mutex on each execution to look for a test hook. An atomic flag checked first removes a shared lock from the hot path.

### F5. As-of lookups on keys with deep history

**Priority: open from the second review.**

`docs/project-review.md` recorded 66 µs for an as-of lookup at 1000 versions of one key, because the scan reads every version. Nothing here changes that; it remains the open item of `add-scale-benchmarks`.

---

## Checked and not a problem

- **SQLite cache and mmap alone, for reads:** under 10 % until R1 is fixed. They matter after it.
- **The engine's checks before an insert:** under 10 % of a SQLite load. On redb the whole statement insert, storage included, is 21 % of a one-statement write. The storage layer dominates both.
- **The writer's term dictionary:** the segmented cache holds up; interning is 5 % of the SQLite load and 7 % of the redb load.
- **redb's page cache size:** `bench/backends/README.md` already found no effect from 2 GiB against 256 MiB.
- **Fork on redb:** `bench/fork/README.md` traces the slow first open to redb's repair scan, and the working tree already has `RedbStore::with_closed` for it. Not reviewed further.

## Gaps in the evidence

- **Scale:** 3 × 10⁵ statements. The analysis stall (W3) and the cache effects (W2) grow with size; the lock effects (R1, R2, F2) do not depend on it.
- **Mixed load:** readers were measured without a concurrent writer, and writers without readers.
- **Benchmark suite:** `tm bench` reports medians and 95th percentiles of five runs, and its concurrency test runs 100 queries per thread on the default pool of four readers. It cannot show W3's stall or R1's collapse. It needs a commit-latency histogram with the maximum, reader scaling from 1 to 16 threads over at least a second each, and a load figure.
- **Projections:** figures marked "expected" are estimates from profile shares, not measurements.

## Suggested order

1. **SQLite settings (W1, W2, R2, W4 checkpoint):** four pragmas and their open options. Days, and the largest gains in this review.
2. **Analysis trigger (W3):** by growth. Removes the write stall.
3. **Re-planning (R1):** option 1. Restores reader scaling on SQLite.
4. **redb snapshots and settings (R4, F1 settings):** removes fixed cost from every redb query.
5. **redb write bookkeeping (W6, W7):** tables held open, statistics once per transaction.
6. **Shared caches (F2, F1 plans, F4, R3):** term cache, plan cache, pool default.
7. **Native runner (R5, R6, R7, R8):** limit, flat rows, allocation-free probes, then paths.
8. **Group commit (W4 batching):** the remaining lever for agents that write one fact at a time.
9. **Layout changes (W8, W9 history tables):** only with a benchmark showing the gain, because they need a layout bump.

Rerun `bench/backends` after steps 1–3. The SQLite columns of `site/benchmarks.html` and the three redb articles that quote them will change.
