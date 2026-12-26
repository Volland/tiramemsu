---
openspec: [backend-benchmarks]
---
# Roadmap

Milestones in dependency order. Each is an OpenSpec change under `openspec/changes/` with a proposal, specs, a design and tasks.

## Milestones

The core comes first. After the IR lands, the two front ends and the path engine can proceed in parallel.

| Milestone | OpenSpec change | Delivers | Depends on |
|---|---|---|---|
| M0 | `add-core-store` | `tm-core` + `tm-rusqlite` + `tiramemsu` facade: executor trait, ObjectId, terms, schema + triggers, tx engine, views, event log, `with`, volatile, predicate schema, planner statistics | — |
| M1 | `add-query-ir-and-sql-planner` | `tm-ir`, `tm-exec`: IR, views and scans, virtual predicates, SQL codegen, decoding, plan tests on skewed data | M0 |
| M2a | `add-sparql-frontend` | `tm-sparql`: SPARQL 1.1 subset + 1.2 annotations + time IRIs | M1 |
| M2b | `add-cypher-frontend` | `tm-cypher`: openCypher subset + dual view + time clauses + differential suite | M1 |
| M3 | `add-path-engine` | Native path operator, `tm_path` table function, SPARQL/Cypher path lowering | M1 (M2 for lowering) |
| M4 | `add-lftj-operator` (implemented, opt-in) | Leapfrog triejoin for pure cyclic patterns as `tm_lftj`, with routing reasons in explain ([[query#Physical Planning#LFTJ]]) | M1, benchmark evidence |
| M5 | bindings: Python, Node, `add-mcp-adapter` and `add-wasm-sqlite-host` done | Python, Node and WASM over the JSON bridge, the `tiramemsu-mcp` stdio server ([[api#MCP Tools]]), the WebAssembly host ([[architecture#WebAssembly Host]]) | M0–M3 |
| M6 | done on SQLite: `add-crypto-shredding` | `sys:sensitive`, `SEALED` terms, `seal_key`, erase transaction. See [[time-model#Erasure]] | M0 |
| M7 | `add-text-retrieval`, `add-vector-recall`, `add-hybrid-recall` (implemented, archived) | FTS5 over string terms (`term_fts`, format 2) with evidence ranking ([[query#Text Recall]]); exact, view-aware vector recall over the append-only `embedding` table of format 5 ([[query#Vector Recall]]); and their fusion ([[query#Hybrid Recall]]), from Rust, SPARQL, Cypher, the bridge, MCP and the bindings | M1, M2 |

Six smaller changes built on M0–M3 add the layer features of [[recipes]]: `add-statement-instants`, `add-typed-layers`, `add-query-provenance`, `add-fact-bundles`, `add-graph-scoped-paths` and `add-time-respecting-paths` (all archived). `add-query-budgets` adds opt-in deadlines, cancellation, reader timeouts and result limits ([[query#Query Budgets]]). `add-bulk-import` adds import sessions with deferred statistics ([[query#Bulk Import]]). `add-text-retrieval` adds opt-in text recall with evidence ranking over a derived FTS5 index introduced by format 2 ([[query#Text Recall]], [[storage#Text Index]]). `add-mcp-adapter` adds the opt-in `tiramemsu-mcp` crate, a local stdio MCP server with typed memory tools, read-only mode, budgets and provenance coverage ([[api#MCP Tools]]). `add-saved-answer-invalidation` adds saved answers with conservative event-driven invalidation in the derived tables of format 3 ([[query#Saved Answers]], [[storage#Saved Answers]]). `add-temporal-path-syntax` adds the SPARQL `SERVICE <tm:timeRespecting…>` scope with `tm:arrival`, the Cypher `MATCH TIME RESPECTING` modifier and path completeness reporting ([[query#Temporal Path Syntax]]). `add-lftj-operator` adds the opt-in native cyclic-join operator with conservative routing and explain reasons ([[query#Physical Planning#LFTJ]]). `add-memory-conflict-review` adds read-only conflict inspection with attributed evidence and noncommitting bundle import previews ([[query#Conflict Inspection]], [[data-model#Fact Bundles#Import Preview]]). `add-optional-query-frontends` makes the query engine and both front ends optional cargo features of the facade, with a core-only build that links no parser and a CI feature matrix ([[architecture#Crates#Cargo Features]]). `add-wasm-sqlite-host` adds `tm-wasm`, a host on SQLite compiled to WebAssembly with memory and OPFS storage and capabilities probed at open ([[architecture#WebAssembly Host]]). All ten are archived (2026-10-04). `reserve-replica-id` is decided and implemented: it reserves 12 origin bits in allocated ids so that agent memories can merge later ([[data-model#ObjectId#Origin Bits]]); merging itself is future work.

M7 exists because recall by text or embedding, not by graph pattern, is how agents usually query their memory. Ranking by support is part of it: a hit can be ordered by its confidence layers, its `sys:confirmedBy` count, the number of distinct transaction authors behind it and its `tm:addedAt`, all of which the store already holds ([[recipes]]). oxilite's design (index definitions stored as data, tables kept current by triggers, one k-NN statement per query) is the template ([[prior-art#oxilite]]).

Status as of 0.4.0: M0–M5 are done, M4 as an opt-in operator; M7 had its text half done and M6 was future work. 0.5.0 completes M7 with vector and hybrid recall (storage format 5). 0.4.0 adds the conformance repairs of [[overview#Formal Model]] and storage format 4.

The releases after 0.4.0 were proposed on 2026-10-10 in `docs/feature-roadmap.md` (see [[project-review#Second Review]]). That plan was replaced on 2026-12-26 by the one below; its outcome is listed at the end of the same file.

### Releases After 0.14

The plan of 2026-12-26 puts adoption before engine depth: release what is built, reach agent frameworks, then make memory defensible, provable and visible.

It follows the product strategy in `docs/product-strategy.md`, which compares tiramemsu with other agent-memory products and ranks features by expected adoption. The release plan is `docs/feature-roadmap.md`. None of the new items has an OpenSpec proposal yet.

| Release | Theme | Headline items |
|---|---|---|
| 0.15 | Ship trust and erasure | Crypto-shredding ([[time-model#Erasure]]), peer sync ([[branching]]), signed bundles and volatile leases released; leases on every surface |
| 0.16 | Fits your stack | Framework adapters (Vercel AI SDK, LangGraph, CrewAI, LlamaIndex), MCP prompts and resources ([[api#MCP Tools]]), a Claude Code plugin, the optional `tiramemsu-ingest` companion |
| 0.17 | Memory you can defend | Taint trace over provenance and `sys:derivedFrom` ([[derived-beliefs]]), poisoning rollback, quarantine forks, trust-aware recall, verified authors, read-time salience |
| 0.18 | Memory you can prove | Signed audit export of the event log ([[time-model#Event Log]]) with a verifier, decision receipts over saved answers ([[query#Saved Answers]]), an interop profile |
| 0.19 | Memory you can see | A memory inspector on the WASM host ([[architecture#WebAssembly Host]]) with timeline, "why", fork diff and merge review |
| Track E | Evidence | An open temporal-memory benchmark, LongMemEval and LoCoMo runs, `add-scale-benchmarks` |
| Track L | Time in every language | `add-cypher-temporal-types`, `add-interval-algebra`, `fix-sparql-value-semantics` |
| 1.0 | Stability | Format and API stability, migration tooling, hosted docs |

The store still calls no model: `tiramemsu-ingest` is a separate package, and a network server or hosted service stays out of scope.

### Proposed Changes

Eleven OpenSpec proposals (2026-10-10) cover the releases after 0.4.0 in `docs/feature-roadmap.md`. Vector and hybrid recall are implemented and archived (`openspec/changes/archive/2026-10-11-*`); libSQL is deferred (2026-10-11); the rest are open.

Six more (2026-10-27) add the redb backend and its native runner ([[backends]]). Four more (2026-10-28) add Datalog ([[datalog]]). Four more (2026-10-31) add ELPI on lean-elpi 0.4 ([[elpi#Prerequisite And Four Changes]]): all four are built, archived and released in 0.12.0.

| Release | Change | Delivers |
|---|---|---|
| 0.5 | `add-scale-benchmarks` | Scale ceiling (10⁷ statements, 1 000 versions per key), nightly benchmark gates, `Db::metrics()` |
| — | `add-libsql-host` (deferred) | An optional libSQL host that may later offer an approximate vector tier; not the vector path |
| 0.6 | `add-vector-recall` (M7, archived) | Models as `sys:` statements, append-only `embedding` table (format 5), exact view-aware `vector_search`, SPARQL and Cypher |
| 0.6 | `add-hybrid-recall` (archived) | Text and vector fusion by reciprocal rank, expansion to layers and subject facts, evidence ranking, SPARQL and Cypher forms |
| 0.6 | `add-derived-beliefs` | `Tx::derive` with support cascade, read-time salience |
| 0.7 | `add-cypher-temporal-types` | Cypher temporal values (1 064 TCK scenarios) |
| 0.7 | `add-interval-algebra` | Allen relations over valid time in SPARQL and Cypher |
| 0.7 | `fix-sparql-value-semantics` | Exact decimals, language-tag-preserving strings, zoned dates, `!p` paths |
| 0.8 | `add-crypto-shredding` (M6) | Sealed terms under per-subject keys and erase, per [[time-model#Erasure]] |
| 0.8 | `add-signed-bundles` | Ed25519-signed bundles with a trust policy |
| 0.13 | `add-memory-checkpoints` (released in 0.13.0; erasure scenarios wait for `add-crypto-shredding`) | Tags on transactions, net diff, revert as a compensating transaction, preview; every surface, MCP `revert` opt-in ([[time-model#Checkpoints]]) |
| 0.13 | `upgrade-redb` (released in 0.13.0) | redb 4.4 → 5.0 with no layout change, a redb 4.4 fixture test, MSRV 1.90 ([[storage#redb Layout]]) |
| 0.14 | `add-memory-fork` | Copy-on-write forks with file identity, lineage statements, `forks` listing, expiry and discard; forks from a checkpoint; MCP tools take a `branch`, with fork limits and clean-up ([[branching#Fork Is A Copy-On-Write Clone]], [[branching#Agents Address Branches By Label]]) |
| 0.14 | `add-memory-merge-back` | Squash merge-back of a fork into its parent: preview with an approval digest, id map, conflict policies, a declared merge policy, merge requests, queryable provenance, undo of one merge ([[branching#Two Merge Modes]], [[branching#The Policy Is The Parent's]]) |
| 0.14 | `add-memory-rebase` | Rebase a fork onto its parent's present by re-fork and replay; conflicts land in the branch ([[branching#Rebase Re-Forks And Replays]]) |
| 0.15 | `add-memory-merge` (revised 2026-12-03: sync only) | Peer sync over the reserved origin bits, origins assigned by the parent, authorship carried with the statements ([[branching#Sync Origins Come From The Parent]], [[branching#Authorship Survives Sync]], [[data-model#ObjectId#Origin Bits]]) |
| 0.8 | `add-store-trait` | Typed storage trait, the shared transaction engine over it, an in-memory reference store, the SQLite engine as oracle ([[backends#Typed Storage Trait]]) |
| 0.8 | `add-redb-backend` | redb storage with six live permutations, exact statistics, FTS5-compatible text index, detection, `Db::create`, `durability`, lossless `convert` ([[backends#Same Logical Database]]) |
| 0.8 | `add-native-runner` | `tm-native`: the whole IR over the storage trait with hybrid and worst-case-optimal joins ([[backends#Hybrid Join Engine]]) |
| 0.8 | `add-tm-cli` | The `tm` command-line tool ([[backends#Backend Detection and CLI]]) |
| 0.8 | `add-backend-benchmarks` | redb vs SQLite vs Oxigraph, with an honest strengths-and-weaknesses report and two articles |
| 0.9 | `move-sqlite-onto-store` | SQLite on the storage trait behind a 5 % regression gate ([[backends#One Engine In Two Phases]]) |
| — | `add-datalog-engine` | `tm-datalog`: semi-naive engine with DatalogMTL over valid time, magic-set goals, `warn` checks, every surface ([[datalog]]) |
| — | `add-datalog-constraints` | `error` constraints enforced at commit, seeded by the transaction's changes ([[datalog#Warn And Error Constraints]]) |
| — | `add-datalog-materialization` | Programs materialized through `derive`, reconciliation, incremental runs ([[datalog#Shared Materialization With Reconciliation]]) |
| — | `add-datalog-query-calls` | Datalog goals from SPARQL `SERVICE` and Cypher `CALL` ([[datalog#Goal Calls In SPARQL And Cypher]]) |
| — | `add-elpi-engine` (archived) | `tm-elpi`: λProlog over lean-elpi with host callback builtins, queries and `warn` checks ([[elpi]]) |
| — | `add-elpi-programs` (archived) | `tm-elpi-store`: program nodes with includes, delta-seeded enforcement at commit ([[elpi#Two Constraint Entry Points]]) |
| — | `add-elpi-materialization` (archived) | Program-stated support through the shared materialize path, reconciliation ([[elpi#Reconciled Materialization]]) |
| — | `add-elpi-query-calls` (archived) | ELPI goals from SPARQL `SERVICE` and Cypher `CALL` ([[elpi#Own Calls]]) |

```plantuml
@startuml milestones
skinparam shadowing false
rectangle "M0 add-core-store\n(done)" as M0
rectangle "M1 add-query-ir-and-sql-planner\n(done)" as M1
rectangle "M2a add-sparql-frontend\n(done)" as M2a
rectangle "M2b add-cypher-frontend\n(done)" as M2b
rectangle "M3 add-path-engine\n(done)" as M3
rectangle "M4 add-lftj-operator\n(done, opt-in)" as M4
rectangle "M5 bindings: Python, Node,\nMCP, WASM host (done)" as M5
rectangle "M6 add-crypto-shredding\n(SQLite)" as M6
rectangle "M7 retrieval\ntext: add-text-retrieval (done)\nvectors + hybrid (done)" as M7
M0 --> M6
M1 --> M7
M2a --> M7
M2b --> M7
M0 --> M1
M1 --> M2a
M1 --> M2b
M1 --> M3
M2a ..> M3 : path lowering
M2b ..> M3 : path lowering
M1 --> M4 : triangle benchmark
M3 --> M5
M2a --> M5
M2b --> M5
@enduml
```

## Benchmarks

The benchmarks are tracked from M0 onwards. Targets will be fixed once the scale ceiling is known. See [[overview#Open Inputs]].

The ten follow-up changes from the 2026-10-03 review (budgets, bulk import, text retrieval, MCP, saved answers, temporal syntax, cyclic joins, conflict previews, optional frontends and the WASM host) are implemented and archived under `openspec/changes/archive/2026-10-04-*`, and shipped in 0.3.0.

- **Churn:** N updates per key (N = 1, 10, 100, 1000). As-of throughput should stay at ≥ 70 % of the no-history baseline, the bar set by CozoDB's measurements. See [[prior-art#CozoDB]].
- **Point and 2-hop latency** at 10⁶ and 10⁷ statements, for the now, asOf and validAt views. The SPARQL variant (`crates/tiramemsu/benches/sparql.rs`) runs the same shapes through `View::sparql`; `SPARQL_BENCH_STATEMENTS` sets the size (default 10⁵).
- **Triangles:** SQL nested loops versus the M4 threshold. This decided that LFTJ is built. See [[query#Physical Planning#LFTJ]]. First result (`bench/triangles/`): SQLite's plan matches an intersection join on a uniform graph (1.0×) but is 41× slower on a hub-and-spoke graph and 36–104× slower on layered graphs, growing with size. The threshold is met for skewed cyclic patterns, so M4 is justified for them. With M4 built, `cargo run --release -p tiramemsu --example triangles` compares both routes through tiramemsu on one file after checking equal counts; at the small scale the native route is 1.3× faster on a uniform graph, 12× on hub-and-spoke and 2–4× on layered graphs (results in `bench/triangles/README.md`).
- **Paths:** all-endpoints shortest path and 3-hop trail latency, reachability over a chain and a small world, all-shortest paths on a grid, and the `rarray` chunk size (`crates/tiramemsu/benches/path.rs`; `PATH_BENCH_STATEMENTS` sets the size, default 10⁵). Trail errors fail the benchmark. Recorded results are in `crates/tiramemsu/benches/README.md`.
- **Backends:** tiramemsu on SQLite (with and without LFTJ) and on redb against Oxigraph on RocksDB, through `crates/tm-bench` and `bench/backends/` (`tm bench` runs the SQLite-and-redb part). Every query is checked for equal results on every engine before it is timed, and a query that passes 60 s is recorded as a timeout. After the `tune-native-runner` change (2026-10-27), at 10⁵ statements redb wins every cyclic join (a skewed triangle 57× over SQLite's own plan and 1.5× over LFTJ), the Cypher 2-hop (6×), concurrent readers (3.1× at 16 threads), bulk load (2.5×), F1 (2.1×) and lookups in every view. It loses Cypher variable-length paths (about 2.5×), stars and aggregates with selective constants (1.4–1.8×, down from 2.1–3.8×) and size (3.5×). Oxigraph wins writes, load, size and 16-thread readers and loses joins. At 10⁶ a skewed triangle takes 21 ms on redb, 4.9 s on SQLite without LFTJ and 55 s on Oxigraph; F1 is 20 ms against SQLite's 23 ms (0.8.0: 83 ms); redb alone answers the skewed 4-cycle within the cap; a fresh bulk load leaves redb at 7.5× SQLite's size until `tm compact`. The change made C1 1.7×, F1 4.1× and the Cypher 2-hop 124× faster at 10⁶; a larger redb cache changed nothing. Report: `bench/backends/README.md`; decisions [[backends#Hybrid Join Engine]] and [[backends#Snapshot Readers]]. `cargo run --release -p tm-bench --example probe` keeps the loaded files and compares answers before timing, for tuning runs.
- **Datalog:** closures, demand goals, same-generation and a DatalogMTL run on SQLite and redb against N3 and Soufflé (`cargo run --release -p tm-bench --features datalog,n3 --example datalog`); results and gate verdicts in `bench/datalog/README.md` ([[datalog#Gates And Oracles]]). After [[changes#Tune Datalog Performance]] (2026-10-29) closures are 2.5–4× faster (1.0–1.4× Soufflé's interpreter) and `datalog_reason` on the hub 11× faster, so both proposed gates are met; the benchmark prints evaluation and result time apart.
- **Size:** bytes per statement, and index overhead against raw data. Baseline: about 153 bytes per statement, with indexes at 5.3× the table ([[storage#Measured Footprint]]). This benchmark also decides whether `hist_*` becomes partial.
- **Supersede:** cost as a function of the cascade set size.
- **Plan quality:** a skewed fixture (one huge class, one rare predicate, churned properties) run with bound parameters, with and without statistics. It guards [[query#Physical Planning#Join Ordering]] and decides whether the forced-order fallback is built.
- **Head-to-head with oxilite:** oxilite's `write-cost` (rows written per triple) and `as-of-latency` (present, past and depth, 80 000–400 000 triples) harnesses, ported to run on both engines. They test the claim that covering history indexes read the past faster than oxilite's change log. See [[prior-art#oxilite]].
- **Fork:** `cargo run --release -p tm-bench --example fork -- --sizes 100000,10000000` times `Db::fork` (clone and full copy, idle and under a write load), the longest commit a concurrent writer waited, and the first open of the fork, on both backends ([[branching#Files Have An Identity And A Lineage]]). Initial run (2026-12-05): idle SQLite cloned in 9–25 ms from 10⁵ to 10⁷ (under writes at 10⁷: 13.7 s clone, 13.4 s writer wait), while redb took 0.9 s / 13.1 s / 129 s because first open repaired a file cloned while open. After `RedbStore::with_closed` (re-measured at 10⁵ and 10⁶), idle redb clones dropped to 53 ms at 10⁵ and 1.07 s at 10⁶ (12–17× faster), and SQLite 10⁶ writer wait under writes dropped from 1.34 s to 3.8 ms. First open of a fork is 3–11 ms everywhere. The `Full` rows are not physical copies on macOS. The report with all sizes is `bench/fork/README.md`.
- **Merge-back:** `cargo run --release -p tm-bench --example merge_back -- --sizes 10000,100000` times `preview_merge_back` (including SHA-256 digest), `merge_back` with `expect`, concurrent parent writer wait time, and `undo_merge_back` on both backends ([[branching#Merge-Back Applies The Net Change]]). Measured (2026-12-05): at 10⁴ child changes SQLite takes 250 ms preview / 278 ms apply (265 ms writer wait) / 145 ms undo, and redb takes 141 ms preview / 324 ms apply (170 ms writer wait) / 112 ms undo; at 10⁵ child changes SQLite takes 2.68 s preview / 2.79 s apply (2.72 s writer wait) / 1.55 s undo, and redb takes 1.44 s preview / 1.63 s apply (1.59 s writer wait) / 0.97 s undo. Report: `bench/merge-back/README.md`.
