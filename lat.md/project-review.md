# Project Review

Three reviews record measured behavior and proposed work without changing the implemented architecture. Reports live in `docs/`; the probes of the first and third are in `docs/review-results/`.

## Performance Review

The 2026-12-05 review of 0.13.0 covers write and read workloads only. It is in `docs/performance-review.md`, with its probe and raw figures in `docs/review-results/perf-probe/`. Nothing in the engine was changed.

It measured 301 000 statements on both engines and profiled each hot loop. Its five main findings, none of which trades a guarantee of [[constraints#Read Performance First]]:

- **Statement journal on disk.** The `RAISE(ABORT)` triggers of [[storage#Invariant Triggers]] make SQLite journal every page a statement modifies, to a temporary file. With `temp_store = MEMORY` and a 256 MiB writer cache a bulk load went from 25.7 s to 4.5 s.
- **Re-planning per execution.** The re-preparation that generated joins rely on ([[query#Physical Planning#Join Ordering]]) is 38 % of a point query and makes SQLite readers slower past two threads, because the SQL planner's allocations share one lock. With it off, four reader threads went from 27 000 to 88 000 queries per second; with a memory-mapped file as well, to 156 000.
- **Analysis in the commit path.** The full `ANALYZE` every 1000 commits took 0.38 s at this size and was two thirds of the time of one-statement writes. The proposal is a trigger by data growth.
- **redb snapshots.** A view opens all 26 tables, and a SPARQL query opens two views; that is 40 % of a point query on redb ([[storage#redb Layout]]).
- **redb write bookkeeping.** Tables are opened per operation (23 % of a load) and predicate statistics are rewritten per statement (11 %).

Lower-priority items cover commit batching, the checkpoint, the shared term cache, a plan cache, `LIMIT` in the native runner ([[query#Native Runner]]) and two layout options that need a benchmark first. The report lists what was checked and found not to matter, and the gaps in its evidence: one machine, one run per figure, one scale.

## Second Review

The 2026-10-10 review of 0.4.0 is in `docs/project-review.md`, with the proposed releases in `docs/feature-roadmap.md`. It scores the project 8/10 overall and finds no data-loss bugs.

Its high-priority items are evidence at scale (the scale ceiling in [[overview#Open Inputs]] is still unset and the as-of churn target of [[roadmap#Benchmarks]] is unmet), release legibility (no CHANGELOG, npm unpublished) and missing Cypher temporal types. Medium items include row-by-row cascade loading in supersede, term-cache clearing on large transactions, a spinning bounded writer lock, unbounded LFTJ input materialisation, SPARQL decimal and language-tag deviations, and the Lean store model at the repository root, which cannot build as laid out.

Most 0.4.x items were fixed the same day. Isolating the history-depth slowdown also found that STAT4 re-prepared every fixed-plan lookup, fixed with `+?N` parameters ([[query#Physical Planning#Join Ordering]], [[tests#Review Fixes]]).

The roadmap orders work as 0.4.x hardening, 0.5 scale evidence, 0.6 hybrid recall, 0.7 temporal types, 0.8 crypto-shredding, 0.9 memory merge and 1.0 stability ([[roadmap#Milestones]]).

## First Review

The 2026-10-03 review found panic-safety gaps, repeated statistics analysis during bulk loads and misleading benchmark labels, and proposed ten follow-up changes, all shipped in 0.3.0.

### Resource Safety

Caught panics could leave a transaction open or lose a checked-out reader. The follow-up patch restored transaction, dictionary and pooled-reader cleanup.

Panic payloads and speculative burned ids are retained. Regression tests are under [[tests#Recovery]]. Bounded borrowing followed in `add-query-budgets`: reader timeouts, deadlines, cancellation and result limits ([[query#Query Budgets]]).

### Performance Evidence

The review exercised [[roadmap#Benchmarks]] with churn, cascade size, query size, path bounds, pool sizes, cache sizes and statistics thresholds, as exploratory local runs.

Point SPARQL queries stayed near 58 microseconds from 10,000 to 100,000 statements. As-of lookups rose about 30 times with 1,000 versions per key. Repeated full analysis added bulk-load cost, and reduced layered triangle fixtures supported the [[query#Physical Planning#LFTJ]] operator.

### Proposed Priorities

Resource safety and ingestion observability came first, then text recall and an agent adapter. All ten proposed changes were implemented and archived on 2026-10-04 ([[roadmap#Milestones]]).
