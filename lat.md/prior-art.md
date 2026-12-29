# Prior Art

Systems studied for the design, with what was taken from each and what was avoided. The full comparison with sources is in `docs/design-options.md`.

## MillenniumDB

A research graph database (GPL-2.0) whose domain graph gives every edge an id, with tagged 64-bit ObjectIds, B+tree permutations, leapfrog triejoin and automaton-based path search.

- **Taken:** edge ids as first-class objects ([[data-model#Statements]]); inline small values in a tagged id ([[data-model#ObjectId]]); permutation indexes ([[storage#Schema]]); product-automaton paths ([[query#Physical Planning#Path Engine]]); LFTJ as a later option ([[query#Physical Planning#LFTJ]]).
- **Facts checked (2026-09-30):** GPL-2.0, C++, single node, and the README says it is "not production ready". Its only tag is `v1.0.0`, though commits continue into August 2026. It has MQL updates (atomic on failure) but SPARQL updates are only `INSERT DATA` and `DELETE DATA`, SPARQL `GRAPH` and `FROM` are not implemented, and it has no temporal support. Wikidata Truthy (1.26 billion triples) takes 203 GB, about 161 bytes per triple. On its authors' own 2023 benchmarks it answers single-pattern queries in 0.07 s on average and path queries with no timeouts in 1 683 queries, where Neo4j, Jena and Blazegraph time out on dozens.
- **Measured here:** worst-case-optimal joins are 36–104× faster than SQLite's plan on skewed and layered cyclic patterns and no faster on uniform graphs (`bench/triangles/`), which supports the deferred M4 ([[query#Physical Planning#LFTJ]]).
- **Not taken:** custom B+trees and buffer manager (SQLite does this), the GPL, and a high-byte tag.
- **Changed:** the tag moves to the low bits for SQLite's signed varints; the separate Properties table is dropped, so properties have ids too; one store serves SPARQL and Cypher, where MillenniumDB keeps separate physical models.

## Datomic

Immutable datoms `[e a v tx added?]`, transactions as entities, and `as-of`, `since`, `history` and `with` database values. Transaction time only.

- **Taken:** reified transactions; the four views; `with` as speculation ([[time-model#Speculative Transactions]]); cardinality one ([[time-model#Operations#Cardinality One]]); the log ([[time-model#Event Log]]).
- **Changed:** statement-level identity (datoms have none); valid time added ([[time-model#Valid Time]]); no excision ([[time-model#Never Forget]]).

## CozoDB

A Datalog database on SQLite and RocksDB. Its time travel orders versions newest-first per key and seeks straight to the version for a time, which keeps most throughput under heavy history.

**Taken:** `t_add DESC` in the history indexes, so as-of seeks land on the right version directly ([[storage#Schema]]).

## Fluree

An RDF database (BUSL-1.1) with SPARQL, openCypher, RDF 1.2 edge annotations and time travel. It keeps history in a sidecar, so current-state scans skip old versions.

**Taken:** keeping history out of the hot path, done here with partial indexes ([[storage#Triple Table]]); annotations as durable facts on edges.

## Graphiti

An agent-memory temporal knowledge graph (Apache-2.0) whose edges carry both world validity and system time. A contradiction closes the old edge's validity window.

**Taken:** valid time as a first-class concern for agent memory ([[time-model#Valid Time]]).

## Positorium

An embedded Rust evidence database (MIT or Apache-2.0, beta 0.3.4) for facts that disagree, by Lars Rönnbäck. Posits are immutable and conflicting claims coexist, with resolution left to the query.

Read on 2026-11-22: README, `Cargo.toml`, the roadmap, and the Model, Storage, Theory, Constraints and Decisions docs (first 170 lines of the last three). Its Traqula reference and code were not read.

- **Model:** a posit is `(AppearanceSet, LiteralValue, Time)` with a separate identity. Re-adding the same proposition is idempotent. Collections and n-ary relations are reified as Things, because an appearance set holds one Thing per role.
- **Time:** valid time carries its expressed precision, so `2024` is the interval `[2024-01-01, 2025-01-01)` and differs from the instant `2024-01-01T00:00`.
- **Evidence:** who ascertained a posit, with signed certainty and time, is stored as separate assertion posits. Preferring one source or certainty is a named query policy (`in effect`, snapshots), and append order is never a tie-breaker.
- **Constraints:** saved queries are checked on demand. Each check names the policy revision it used and the evidence behind its findings.
- **Engine:** append-only log (CRC32C frames, manifest) replayed into in-memory bitmap indexes, with EXPLAIN, work budgets and published benchmarks. One writer, no authentication, and the log is not tamper-proof.
- **Taken:** signed per-source opinions with withdrawal, as a recipe over existing layers ([[recipes#Signed Opinions On A Disputed Fact]]).
- **Proposed:** precision-aware valid time, as a layer first (`docs/precision-aware-valid-time.md`).
- **Candidates, not yet taken:** named resolution policies beside `asOf` and `validAt` ([[query#Temporal Syntax]]); constraint reports that list their evidence and unresolved cases ([[datalog]]).
- **Not taken:** a single bespoke query language, and a single-writer in-memory index as the only storage. Tiramemsu keeps transaction time ([[time-model#Transaction Time]]), which Positorium does not describe in what was read.

## Neptune OneGraph

Amazon's 1G model makes every statement first-class with an id, so RDF triples, LPG edges and LPG properties are all statements that can carry further statements.

**Taken:** the uniform statement model and the RDF/LPG mapping ([[data-model#Vocabulary Mapping]]). Its hard problem, global IRIs versus local LPG ids, is solved here by skolem IRIs ([[data-model#Nodes and Identity]]).

## oxilite

An Oxigraph-compatible RDF database by the same author (MIT/Apache-2.0) that runs SPARQL, Cypher and Datalog on SQLite. It is a shipped system that has already solved much of what tiramemsu needs.

It has a core with no I/O of its own over rusqlite, dlopen, Turso, Cloudflare D1 and wasm. Other features: hashed tagged term ids, `quads` with three covering permutations, an own statistics-driven join order, Cypher lowered to SPARQL algebra, and optional versioning by an append-only change log beside the present table. It passes the W3C suites and 96 % of the openCypher TCK.

- **Taken:** statistics as a precondition for SQLite join ordering ([[query#Physical Planning#Join Ordering]]); a declared-capability executor boundary ([[architecture#Executor]]); its hand-written Cypher parser as the fallback ([[query#Front Ends#Cypher]]); allow-list test harnesses in which every expected deviation is listed with a reason and any unexpected pass fails; the `write-cost` and `as-of-latency` benchmarks ([[roadmap#Benchmarks]]); `SERVICE` rather than `GRAPH` for version scoping ([[query#Temporal Syntax]]); the retrieval design ([[roadmap#Milestones]]).
- **Changed:** statement identity instead of quads with optional reifiers ([[data-model#Statements]]); lifetime columns and covering history indexes instead of a change log, so the past is one index range and not a log probe ([[storage#Triple Table]]); valid time, which oxilite lacks ([[time-model#Valid Time]]); dictionary counters instead of hashes, because the single embedded writer can afford a lookup and small ids keep varints short; one IR with semantic flags instead of lowering Cypher to SPARQL.
- **Not taken:** D1 as a target (no interactive transactions), and oxilite's purge, which rewrites history. Tiramemsu erases by crypto-shredding ([[time-model#Erasure]]).

## DuckDB

An embedded columnar SQL engine, evaluated as an alternative storage and execution engine and rejected. It wins at whole-store analytics and loses at every per-request operation an agent-memory store runs.

Measured on 2026-09-29 with DuckDB 1.5.6 against SQLite on the same 11 million statements (`bench/engine-comparison/`, Apple M2 Max, Python bindings):

| Workload | SQLite | DuckDB |
|---|---|---|
| Point lookup, now / as-of | 4.2 / 5.6 µs | 414 / 563 µs |
| 2-hop from a bound node | 7.5 µs | 1 057 µs |
| Skewed 4-pattern BGP | 4.5 ms | 31 ms |
| One BFS layer, 256 nodes | 0.68 ms | 8.4 ms |
| Assert / retract transaction | 206 / 121 µs | 1 043 / 573 µs |
| Live count per predicate, whole store | 2 968 ms | 36 ms |
| As-of aggregate, whole history | 579 ms | 23 ms |
| File size / growth after 3 000 small transactions | 1 760 MB / +20 MB | 883 MB / +157 MB |

- **Blockers in 1.5.6** (checked against its docs and source): no partial indexes; an ART index is used only when a scan has exactly one filter on a single-column index, so `s = ? AND p = ?` always scans; no `SAVEPOINT` ([[time-model#Speculative Transactions]]); no triggers ([[storage#Invariant Triggers]]); no Rust-to-WASM build; full-text indexes are not updated on write. DuckDB 2.0 (due 2026-10-21) adds only partial trigger support.
- **Why it is slow per request:** a fixed cost per query (`SELECT 1` takes 66 µs, against 0.9 µs for SQLite, through the bindings), no multi-column index lookups, and compressed column storage that turns single-row writes into block rewrites. Its docs say that many small concurrent queries are not a design goal.
- **Taken:** read-only analytics. DuckDB's `sqlite` extension can attach the tiramemsu file (`ATTACH '…' (TYPE sqlite, READ_ONLY)`), and it ran the whole-store aggregates in 207 ms and 167 ms, 3.5–14× faster than SQLite itself, with no change to storage. It runs as a separate tool, never inside the library, because DuckDB warns against linking two SQLite copies into one process.

## Oxigraph

The reference Rust RDF store (MIT/Apache-2.0) on RocksDB, with quads in several permutations and its own SPARQL evaluator. It is the external baseline of the backend benchmark ([[roadmap#Benchmarks]]).

Measured on 2026-10-27 at 10⁵ statements (`bench/backends/`, Apple M2 Max, Oxigraph 0.5.13), after the native runner was tuned:

- **Oxigraph is far ahead on writes and size:** a single insert takes 5 µs against 110–120 µs for either tiramemsu engine, bulk load is 19–47× faster, and files are 5–17× smaller. Its writes add quads; ours are transactions with statement ids, history, schema checks and cascades ([[constraints]]).
- **It falls behind on joins:** the tiramemsu engines are 1.8–50× faster on WatDiv-style templates and 8–740× faster on cyclic patterns, where its evaluator has no worst-case-optimal join; skewed diamonds and 4-cycles take it 49–50 s against 1.4–5.8 s.
- **Readers:** it scales best on 16 threads (91 000 two-hop lookups per second against 50 000 on redb and 16 000 on SQLite).
- **At 10⁶ statements** the same holds: a skewed triangle takes it 55 s against 21 ms on redb, it loads a million statements in 2.0 s against 51–89 s, it passes the 60 s cap on the skewed diamond and 4-cycle, and on one or four reader threads redb overtakes it (18 700 against 11 700 lookups per second on one).
- **Taken:** canonical term encoding and the `spargebra` parser ([[query#Front Ends#SPARQL]]).

## Kùzu

An embedded property-graph database (MIT) with columnar storage, CSR adjacency lists and a factorised, vectorised executor. It is the closest precedent for the native runner's join choice.

- **Taken:** hash joins for acyclic parts and worst-case-optimal multiway joins for cyclic ones, chosen per query ([[backends#Hybrid Join Engine]], [[query#Native Runner#Join Strategy]]); morsel-driven parallelism ([[query#Native Runner#Parallel Morsels And Budgets]]).
- **Not taken:** factorised intermediate results and columnar storage. The workload is many small requests with history, not analytics over a static graph.

## Umbra

A relational research system from TU Munich. Freitag et al. (VLDB 2020) add worst-case-optimal joins to it as hash tries built lazily inside an otherwise binary plan, used only where the optimizer detects a growing intermediate result.

- **Taken:** hash tries for the generic join of a cyclic core, built once per pattern from one scan, inside a binary plan ([[crates/tm-native/src/bgp.rs]]).
- **Not taken (yet):** the lazy trie expansion and the cost model that decides per join whether a binary plan would grow; cyclic detection is structural.

## Free Join

Wang et al. (SIGMOD 2023): one plan language that covers both binary hash joins and generic joins, with a column-oriented trie (COLT) built lazily. It shows that the two families are points of one space.

- **Not taken:** it is recent research without a production precedent, so the native runner keeps the simpler split between binary steps and a generic join for cyclic cores. It is the obvious next step if the split loses on mixed shapes.

## Dolt

A version-controlled SQL database (Apache-2.0, Go) with Git's commands over tables. DoltLite, its embedded SQLite fork, is the closest neighbour of [[branching]]. Both version rows; tiramemsu versions statements.

Read on 2026-12-28: the Dolt and DoltLite READMEs, DoltLite's storage, merge, GC, remote and concurrency docs, and DoltHub's posts on agent memory. No code was read and nothing was run. The full table is in `docs/design-options.md`, section 7.

- **Storage:** a prolly tree, a content-addressed B-tree whose shape depends only on its content. Versions share equal chunks, a diff skips equal subtrees, and equal data has an equal root hash.
- **History:** the unit is the Dolt commit, which a SQL commit does not create by default. In tiramemsu every transaction is history ([[time-model#Event Log]]). No built-in valid time was found.
- **Merge:** three-way, per cell in Dolt and per row in DoltLite. Conflicts are normally resolved before the commit. Here both values stay live and are reported ([[branching#Concurrent Cardinality Is Not Resolved Silently]]).
- **DoltLite:** created in March 2026, beta since 2026-08-31, with Rust, Python, Node and WASM bindings and versioned vector tables. Its file is not a SQLite file, and it took 12 format changes to reach beta.
- **Adoption:** Dolt is the storage of Beads, an issue tracker and memory for coding agents, and DoltHub markets it for agent memory.
- **Changed:** Git-style workflow was first left out, then adopted as forked files with merge-back, rebase and sync ([[branching#A Branch Is A Forked File]]). There are still no branches inside one file ([[time-model#Speculative Transactions]]).
- **Not taken:** prolly trees, which would replace SQLite and redb; heads inside a file; collection of states no commit reaches, which breaks [[time-model#Never Forget]].
- **Erasure:** content stays in Dolt while a commit reaches it, so removing it should mean rewriting history (inferred, not tested). Here destroying a key is enough ([[time-model#Erasure]]).
- **Candidates, not decided:** remotes that carry change sets ([[branching#Peers Exchange Change Sets]]), an incremental state hash to prove that peers converged, less merge work under the writer lock, and a published nightly benchmark.

## Others

Other systems were studied and informed smaller choices or gave warnings about what to avoid.

- **Apache AGE:** Cypher → SQL translation plus a native variable-length operator ([[query#Physical Planning]]).
- **XTDB v2:** bitemporal columns, and keeping current state separate from history.
- **TerminusDB:** git-style branches as delta layers inside one store, not adopted ([[time-model#Speculative Transactions]]). A branch here is a forked file ([[branching#A Branch Is A Forked File]]).
- **Kùzu (archived 2025), CozoDB, cr-sqlite:** single-sponsor embedded databases stall, so the core is kept small and standard-tracking.
- **simple-graph:** edges without ids and recursive-CTE traversal, both avoided.
