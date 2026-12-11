# Overview

Tiramemsu is an embedded graph database on SQLite: addressable triples, Datomic-style time travel plus valid time, and SPARQL and Cypher over one store.

The full option analysis and interview record live in `docs/design-options.md`. This knowledge graph holds the **decided** design only.

## Goals

The database targets agent and personal memory: facts with provenance, beliefs about facts, and exact answers to "what did we know, and when".

- Every triple has an identity (eid), so it can carry properties and be referenced by other triples, to any depth. See [[data-model#Statements]].
- Every change is kept forever with its transaction time and operation. See [[time-model]].
- A fact carries the valid-time interval of when it was true in the world. See [[time-model#Valid Time]].
- SPARQL and Cypher both query the same store with the same results. See [[query#Front Ends]].
- It runs in-process on SQLite, with a Rust core that reaches SQLite through a small executor trait. See [[architecture]] and [[architecture#Executor]].

## Capabilities in 0.3

Release 0.3.0 turns the store into an agent memory: bounded, searchable, reviewable, and reachable from Rust, Node, Python, a browser and any MCP client. The map with entry points is [[architecture#Agent Memory Features]].

- **Bounded calls:** deadlines, cancellation, reader timeouts and row or byte limits per operation, with typed errors and no partial results ([[query#Query Budgets]]).
- **Large loads:** bulk import sessions commit chunks under a write lease and analyse statistics once ([[query#Bulk Import]]).
- **Recall by words:** FTS5 over stored strings, ranked by lexical score and then by the evidence layers the graph already holds ([[query#Text Recall]]).
- **Trust over time:** saved answers record what they cited and turn later events into `recheck` and `stale` marks ([[query#Saved Answers]]).
- **Disagreement made visible:** conflict inspection and dry-run bundle previews, never an automatic winner ([[query#Conflict Inspection]]).
- **Journeys in queries:** time-respecting paths in SPARQL and Cypher, and every path search says whether it was complete ([[query#Temporal Path Syntax]]).
- **Cyclic joins:** an opt-in leapfrog triejoin for skewed cyclic patterns, with explained routing ([[query#Physical Planning#LFTJ]]).
- **Small embeds and new hosts:** the query engine and front ends are cargo features, and the engine runs on SQLite compiled to WebAssembly ([[architecture#Crates#Cargo Features]], [[architecture#WebAssembly Host]]).
- **Agent tools:** the `tiramemsu-mcp` stdio server exposes typed, auditable memory tools ([[api#MCP Tools]]).

The file format is 3 ([[storage#Format Versioning]]); older files migrate on open without rewriting history.

## Non-Goals

These are explicitly out of scope, so the design can stay small and exact.

- Server-grade analytics at 10⁹+ triples, where custom storage (MillenniumDB, Kùzu) wins.
- Physical deletion or excision of facts. See [[time-model#Never Forget]]. Legal erasure is served by crypto-shredding instead, which deletes no row. See [[time-model#Erasure]].
- Persistent git-style branches inside one file. Short speculative transactions exist, and named checkpoints with diff and revert ([[time-model#Checkpoints]]). A branch is a forked file, merged back into its parent or synced with peers ([[branching]], proposed). See [[time-model#Speculative Transactions]].
- Multi-writer replication in v1. The event log is kept ready for it. See [[time-model#Event Log]].
- Datalog as a query language in v1. Reversed by DL1 ([[datalog#One Language Three Uses]]) on 2026-10-28: goal queries, reasoning and constraint checks ship in `add-datalog-engine`.

## Decision Record

Every row is a decision taken in the design interview of 2026-09-29, with the section that specifies it. Rows D29–D34 were added on 2026-09-30 with the layer features collected in [[recipes]].

Rows D19–D25 were added the same day, after a comparison with oxilite ([[prior-art#oxilite]]) and after measuring SQLite 3.53 plans on the schema ([[query#Physical Planning#Join Ordering]], [[storage#Measured Footprint]]). D26 follows a SQLite versus DuckDB benchmark on the same workload ([[prior-art#DuckDB]]).

D35 was added on 2026-10-01: it reserves origin bits so that agent files can later merge without rewriting ids. D36 was added the same day: a statement can name a graph, so an edge can hold a subgraph. D37–D44 come from the storage-backend interview of 2026-10-27 ([[backends]]). D45–D52 come from the change `add-derived-beliefs` of 2026-10-28 ([[derived-beliefs]]). DL1–DL24 come from the Datalog interview of the same day ([[datalog]]). E1–E13 come from the ELPI interview of 2026-10-31 ([[elpi]]).

| ID | Decision | Specified in |
|---|---|---|
| D1 | Scope: embedded agent / personal memory (10⁴–10⁷ triples) | [[overview#Goals]] |
| D2 | Rust core with bundled SQLite via `rusqlite`, the first executor host (D22); M0 built directly in Rust | [[architecture#Crates]] |
| D3 | "Layered" means layers built on triple ids (metagraph); no named-graph key column | [[data-model#Layers]] |
| D4 | Uniform statements: properties are triples with eids too | [[data-model#Statements]] |
| D5 | `assert` is idempotent; `create` always mints a new eid | [[time-model#Operations#Assert]] |
| D6 | Eids may appear as s or o of other triples; no direct self-reference | [[data-model#Layers]] |
| D7 | Valid time as immutable `v_from`/`v_to` columns on the triple | [[time-model#Valid Time]] |
| Q10 | `supersede` corrects a fact by cascade-and-replay | [[time-model#Operations#Supersede]] |
| D8 | Retract cascades recursively over subject and object positions | [[time-model#Cascade]] |
| D9 | One `triple` table carries its own lifetime `t_add`/`t_ret`; ids never reused | [[storage#Triple Table]] |
| D10 | 64-bit ObjectId with a 4-bit low tag | [[data-model#ObjectId]] |
| D12 | Hybrid execution: SQL codegen + native paths + opt-in LFTJ | [[query#Physical Planning]] |
| D13 | SPARQL and Cypher built in parallel over one IR with differential tests | [[query#Front Ends]] |
| Q14 | Cypher dual view: an eid is both a relationship and a `:Statement` node | [[query#Front Ends#Cypher Dual View]] |
| Q15 | One `@vocab` base plus a versioned prefix table | [[data-model#Vocabulary Mapping]] |
| D14 | Time in the API and in queries, scoped per pattern | [[query#Temporal Syntax]] |
| D15 | Paths in queries, the API and a SQL table function; virtual `sys:subject`/`sys:object` hops | [[query#Physical Planning#Path Engine]] |
| D16 | Optional predicate schema stored as `sys:` triples | [[data-model#Predicate Schema]] |
| D17 | Never forget: no DELETE on triples or terms | [[time-model#Never Forget]] |
| Q20 | High-churn state goes in a `volatile` side table, not the graph | [[storage#Volatile Table]] |
| D18 | Speculative `with` via SQLite SAVEPOINT; no branches | [[time-model#Speculative Transactions]] |
| D19 | Planner statistics are mandatory and kept current automatically; an engine-forced join order is a benchmark-gated fallback | [[query#Physical Planning#Join Ordering]] |
| D20 | `DATETIME` keeps its timezone offset inside the inline payload; numbers still collapse to their value | [[data-model#ObjectId#Canonical Encoding]] |
| D21 | SPARQL scopes time per group with `SERVICE <tm:…>`, not `GRAPH`, so `GRAPH` stays free for named graphs | [[query#Temporal Syntax]] |
| D22 | The core reaches SQLite through a synchronous executor trait with declared capabilities | [[architecture#Executor]] |
| D23 | Reuse from oxilite: its Cypher parser as the fallback, its allow-list test harnesses, and its write-cost and as-of benchmarks | [[prior-art#oxilite]] |
| D24 | Crypto-shredding is scheduled (M6); format 1 reserves tag 15 and `sys:sensitive` for it | [[time-model#Erasure]] |
| D25 | Retrieval (FTS5 over the term dictionary, vectors on hosts that have them) is a planned milestone; the FTS5 part shipped in 0.3.0 | [[roadmap#Milestones]], [[query#Text Recall]] |
| D27 | SPARQL removes duplicate `(s, p, o)` only for predicates recorded in `pred_multi`; the eid stays as the statement identity | [[storage#Multi-Eid Predicates]] |
| D28 | Named graphs are tags: a graph is a node and membership is a layer statement `(e sys:inGraph g)`, so there is no quad column; the default graph is the union | [[data-model#Named Graphs]] |
| D26 | SQLite stays the engine. DuckDB was benchmarked on the workload and is only an optional read-only analytics tool over the SQLite file | [[prior-art#DuckDB]] |
| D29 | `tm:addedAt` / `tm:retractedAt` expose the commit instants of a statement as virtual predicates; Cypher reads them as `r.addedAt` / `r.retractedAt` | [[query#Views and Scans#Virtual Predicates]] |
| D30 | `sys:subjectType` constrains the subject kind of a predicate (typed layers); several values mean any of them | [[data-model#Predicate Schema]] |
| D31 | SPARQL provenance is opt-in per query and never changes the rows; it cites what matched, not what a filter tested | [[query#Front Ends#SPARQL#Query Provenance]] |
| D32 | `dependents` is the cascade walk as an untruncated read on any view; fact bundles build on it and import by assert | [[time-model#Cascade#Dependents]], [[data-model#Fact Bundles]] |
| D33 | Recursive paths filter by graph membership on every traversed statement, in the path's own view | [[query#Physical Planning#Path Engine]] |
| D34 | Time-respecting paths use earliest-arrival semantics: a hop needs its fact to hold at the walk's time, which only moves forward | [[query#Physical Planning#Path Engine#Time-Respecting Search]] |
| D35 | The high 12 payload bits of `NODE`, `BNODE`, `STMT` and `TX` are a reserved origin (format 1 writes 0 and rejects others); counters stop at 2⁴⁸ − 1 | [[data-model#ObjectId#Origin Bits]] |
| D36 | A statement eid is a graph name: an edge holds a subgraph, its memberships cascade with it, and supersede replays them onto the new eid | [[data-model#Named Graphs#Statement Graphs]] |
| D37 | A typed storage trait (`ReadStore`/`WriteStore`) and one transaction engine over it; redb is not a SQL host | [[backends#Typed Storage Trait]] |
| D38 | A redb file holds the same logical rows as a SQLite file; conversion is lossless; text recall has an FTS5-compatible index in redb | [[backends#Same Logical Database]] |
| D39 | redb keeps six live and three history permutations and exact per-predicate statistics | [[backends#Six Live Permutations]] |
| D40 | One `durability` option (`Normal`, `Immediate`, `None`) for both backends | [[backends#Durability Modes]] |
| D41 | The trait engine runs on redb first with the SQLite engine as oracle; SQLite moves onto it later behind a 5 % gate | [[backends#One Engine In Two Phases]] |
| D42 | The native runner uses hybrid joins: index nested loop and hash joins with semijoin filters for acyclic parts, worst-case-optimal intersection for cycles | [[backends#Hybrid Join Engine]] |
| D43 | redb views are MVCC snapshots with no reader pool; large scans run as parallel morsels | [[backends#Snapshot Readers]] |
| D44 | The backend is detected from the file header; SQLite stays the default; the `tm` CLI | [[backends#Backend Detection and CLI]] |
| D45 | `sys:derivedFrom` support links are engine-owned and extend the referent relation, so the cascade reaches derived beliefs | [[derived-beliefs#Support Links Extend The Referent Relation]] |
| D46 | Support is conjunctive within one derivation and disjunctive across parallel derivations | [[derived-beliefs#Conjunctive Within A Derivation]] |
| D47 | `derive` is idempotent only for the same live support set; independent facts never become dependent | [[derived-beliefs#Idempotent Per Support Set]] |
| D48 | Supersede of a support drops the derived beliefs it reaches; supersede of a belief replays its links | [[derived-beliefs#Supersede Drops Derived Dependents]] |
| D49 | Bundles carry derivations and import re-derives them | [[derived-beliefs#Bundles Carry Derivations]] |
| D50 | Derivation behaves identically in the SQL and the trait engine, checked by the oracle | [[derived-beliefs#Both Engines One Oracle]] |
| D51 | `upsert_derived` reuses a node only through a key derived from exactly the same support | [[derived-beliefs#Derived Upsert For Invented Nodes]] |
| D52 | A derived interval widens by supersede, keeping its support | [[derived-beliefs#Widening Is A Supersede]] |
| D53 | `tm export --format sg-nt12` writes LeanRDF's proven statement-graph format byte for byte; valid time as `tm:validFromMs`/`tm:validToMs`, apart from the `xsd:dateTime` virtual predicates | [[api#Statement Graph Export]] |
| D54 | A tag is the engine-owned statement `(tx sys:tag "name")`, unique among live tags | [[checkpoints#A Tag Is A Statement On A Transaction]] |
| D55 | Diff reads only rows with an event in the range; content mode sees through restores | [[checkpoints#Diff Reads Only The Changed Rows]] |
| D56 | Revert retracts, then restores with fresh eids and `sys:restoredFrom` links | [[checkpoints#Revert Retracts Then Restores]] |
| D57 | Revert leaves bookkeeping and annotations of it alone | [[checkpoints#Bookkeeping Is Left Alone]] |
| D58 | Erased content is not restored | [[checkpoints#Erased Content Stays Erased]] |
| D59 | Revert preview is a dry run reporting failures | [[checkpoints#Preview Is A Dry Run]] |
| D60 | MCP `revert` only with `--allow-revert`; branches are forked files | [[checkpoints#Agents Revert Only By Opt-In]] |
| D61 | A branch is a forked file; no heads inside one file (proposed) | [[branching#A Branch Is A Forked File]] |
| D62 | Two merge modes: squash merge-back without an origin, sync with one (proposed) | [[branching#Two Merge Modes]] |
| D63 | Every file has a UUID in `lineage`; forks are lineage statements in the parent (proposed) | [[branching#Files Have An Identity And A Lineage]] |
| D64 | Fork is a copy-on-write clone under the writer lock, full-copy fallback (proposed) | [[branching#Fork Is A Copy-On-Write Clone]] |
| D65 | Merge-back keeps inherited ids and maps child-new ids (proposed) | [[branching#Squash Keeps Inherited Ids And Maps New Ones]] |
| D66 | Merge-back applies the child's net change, reverts cancel (proposed) | [[branching#Merge-Back Applies The Net Change]] |
| D67 | Concurrent `sys:one` values are kept both or resolved by explicit preference (proposed) | [[branching#Concurrent Cardinality Is Not Resolved Silently]] |
| D68 | A statement arriving on a retracted base is inserted and cascaded (proposed) | [[branching#Late Arrivals Cascade]] |
| D69 | Tags and transaction metadata are not merged; `merge_source` keeps provenance (proposed) | [[branching#Bookkeeping Stays Home]] |
| D70 | Merge-back deduplicates derivations through `derive`; sync keeps both (proposed) | [[branching#Derivations Are Deduplicated On Merge-Back]] |
| D71 | Merge-back auto-applies only clean previews; MCP apply needs `--allow-merge` (proposed) | [[branching#Merge-Back Is Policy-Gated]] |
| D72 | Merge-back tags the parent first so it can be reverted (proposed) | [[branching#Merge-Back Tags The Parent First]] |
| D73 | Sync origins come from the parent, with inherited id ranges; closes the two questions `reserve-replica-id` left open: a `TX` origin occurs only as a value, and foreign ids render as `<origin>.<n>` | [[branching#Sync Origins Come From The Parent]] |
| D74 | Erasure reports forks holding keys and crosses merge-back (proposed) | [[branching#Erasure Crosses Forks]] |
| D75 | Rebase re-forks the parent and replays the fork's net change; no in-place pull (proposed) | [[branching#Rebase Re-Forks And Replays]] |
| D76 | Rebase leaves conflicts in the branch to be resolved before merge-back (proposed) | [[branching#Rebase Settles Conflicts In The Branch]] |
| D77 | Rebase gives fork-created statements new ids, mapped and resolvable (proposed) | [[branching#Rebase Renames What The Fork Created]] |

## Open Inputs

One fact is still unknown, and one has been settled by building every option. They affect priorities, not the design.

- **Scale ceiling:** triples per database and writes per second. This sets benchmark targets and how far LFTJ routing is tuned; LFTJ itself is built and opt-in, justified by the skewed triangle benchmark. See [[roadmap#Benchmarks]].
- **First consumer:** no longer a choice. The MCP server, Python, Node.js and WASM bindings all ship over one JSON bridge ([[api#Bindings]], [[bindings]]).

## Formal Model

The paper `paper/layered-bitemporal-graphs.tex` formalises this design and proves what its operations guarantee. It also shows how metagraphs inherit both clocks.

Its central operator is the ground core γ(X), the largest subset of X whose statements' referents all lie in X. Each result is stated against a section of this knowledge graph:

- The cascade retracts exactly X ∖ γ(X∖{e}), the least retraction that keeps memory grounded ([[time-model#Cascade]]).
- Support links extend the referent relation: the object of a live `(D sys:derivedFrom e)` counts as a referent of `D`. The ground core is the same construction over the extended relation, so the cascade, now also reaching derived beliefs, is still the least grounded retraction; the paper states this as a remark ([[derived-beliefs#Support Links Extend The Referent Relation]]).
- Every `asOf` view is grounded iff transaction lifetimes nest along references ([[time-model#Transaction Time]]). Valid time does not nest by design. Its largest grounded slice is the intersection of intervals over a statement's support ([[time-model#Valid Time]]).
- Supersede is an isomorphism on the ground core of its cascade set ([[time-model#Operations#Supersede]]).
- Metagraphs embed through membership statements that may be named by statements ([[data-model#Named Graphs#Statement Graphs]]). Snapshots commute with the encoding for well-formed temporal metagraphs ([[recipes#Metagraphs]]).

The paper review found four conformance gaps: `assert` accepted statements that were not live in subject or object position, and eids that were never allocated; supersede replayed layers of dropped memberships onto eids never inserted; and raw writes could backdate statement dates. All four are repaired in 0.4.0 (live endpoints, closed retention on correction, and the transaction-date guards of storage format 4), with regression tests in [[tests#Conformance Repairs]]. Version 0.3.0 still has them; see `paper/README.md`.
