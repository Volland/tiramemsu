---
type: Constraint
---
# Constraints

External rules and project-level commitments that bind several decisions. Each names its source and what it constrains.

## Same Logical Database

Every backend stores the same integers for the same history: statement ids, both clocks, terms and counters, because the paper's guarantees and the differential tests are stated over those rows.

- constrains:: [[backends#Typed Storage Trait]] {strength: must, source: "paper/layered-bitemporal-graphs.tex"}
- constrains:: [[backends#Same Logical Database]] {strength: must, source: "paper/layered-bitemporal-graphs.tex"}

## Grounded Memory

A live statement never rests on a retracted one: what refers to a statement, and what was concluded from it, is retracted with it in the same transaction, so memory keeps no conclusion whose grounds are gone.

- constrains:: [[derived-beliefs#Support Links Extend The Referent Relation]] {strength: must, source: "paper/layered-bitemporal-graphs.tex, the ground core and the least grounded retraction"}
- constrains:: [[derived-beliefs#Idempotent Per Support Set]] {strength: must, source: "paper/layered-bitemporal-graphs.tex"}
- constrains:: [[ai-sdk#Forget Is A Retraction With A Reason]] {strength: must, note: "a forgotten memory takes its text, confidence and source layers with it"}
- constrains:: [[integrations#Removal Is A Retraction With A Reason]] {strength: must, note: "a retracted record takes its layers, memberships and vector with it"}

## Crash Consistency

A crash or power loss never leaves a database that fails to open or violates an invariant; at most the newest committed transactions may be lost, and only when the durability mode allows it.

- constrains:: [[backends#Durability Modes]] {strength: must, source: "SQLite WAL with synchronous = NORMAL, the baseline since M0"}

## Read Performance First

On the redb backend, read and join speed is the priority, ahead of write cost and file size, which are measured and reported rather than optimised first. Transactional guarantees and security are never traded for speed.

- constrains:: [[backends#Hybrid Join Engine]] {strength: should, source: "design interview 2026-10-27"}
- constrains:: [[backends#Snapshot Readers]] {strength: should, source: "design interview 2026-10-27"}
- constrains:: [[backends#Six Live Permutations]] {strength: should, source: "design interview 2026-10-27"}

## No Unsafe Code

The workspace forbids `unsafe_code`; every backend and runner is safe Rust, and dependencies are chosen so that this holds for the crates of this repository.

- constrains:: [[backends#Typed Storage Trait]] {strength: must, source: "Cargo.toml [workspace.lints.rust]"}

## Never Forget

Nothing is deleted or rewritten: corrections are supersedes and forgetting is a retraction that stays in history ([[time-model#Never Forget]]).

- constrains:: [[reasoning#Read-Only And Materialized]] {strength: must, source: "lat.md/time-model.md#Never Forget"}
- constrains:: [[reasoning#Stored Rule Sets]] {strength: must, source: "lat.md/time-model.md#Never Forget"}
- constrains:: [[reasoning#Widening]] {strength: must, source: "lat.md/time-model.md#Never Forget"}
- constrains:: [[mcp-surfaces#Notifications Come From Reading Not Checking]] {strength: must, note: "detection reads; no resource or prompt adds, retracts or marks"}
- constrains:: [[plugins#Routing By Hook Per Call From The Git Branch]] {strength: must, note: "the plugin discards no fork and deletes no memory file"}
- constrains:: [[plugins#Merge-Back Is Suggested And Done By A Skill]] {strength: must, note: "an expired fork stays mergeable with tm merge-back --allow-expired until --fork-grace"}
- constrains:: [[openspec:ai-sdk-memory#Forget retracts and never deletes]] {strength: must}
- constrains:: [[openspec:ai-sdk-memory#Correct supersedes with a reason]] {strength: must}
- constrains:: [[openspec:langgraph-store#Delete retracts with a reason]] {strength: must}
- constrains:: [[openspec:langgraph-checkpointer#Thread deletion retracts]] {strength: must}
- constrains:: [[langgraph#Delete Is A Retraction With A Reason]] {strength: must, note: "no store operation deletes a row; the file does not shrink"}
- constrains:: [[langgraph#Thread Deletion Retracts]] {strength: must}
- constrains:: [[openspec:framework-memory#Deletes are retractions with a reason]] {strength: must}
- constrains:: [[integrations#Removal Is A Retraction With A Reason]] {strength: must, note: "no adapter erases or deletes a row"}
- constrains:: [[openspec:memory-ingest#Conflicts are surfaced]] {strength: must}
- constrains:: [[ingest#Conflicts Are Items Not Writes]] {strength: must, note: "a correction is a supersede the caller chose"}
- constrains:: [[openspec:quickstart-templates#Four use-case templates]] {strength: must, note: "the assistant corrects by supersede and answers the old fact as of its transaction"}
- constrains:: [[templates#Datalog For Sanctions]] {strength: must, note: "a refused payment is never written; the decision record and the listing stay in history"}
- constrains:: [[openspec:hero-demos#Demo scripts]] {strength: must, note: "erasure seals values and keeps every statement; undo of a merge is new history"}

## Single Writer

One writer commits at a time ([[architecture#Connections and Concurrency]]), so work held inside a write transaction delays every other write.

- constrains:: [[reasoning#Explicit Materialization]] {strength: must, source: "lat.md/architecture.md#Connections and Concurrency"}
- constrains:: [[reasoning#Snapshot Then Commit]] {strength: must, source: "lat.md/architecture.md#Connections and Concurrency"}
- constrains:: [[datalog#Warn And Error Constraints]] {strength: must, source: "lat.md/architecture.md#Connections and Concurrency", note: "checks are seeded by the change and budgeted"}
- constrains:: [[mcp-surfaces#Notifications Follow The Response]] {strength: must, note: "a watch tick takes a reader, never the writer"}
- constrains:: [[plugins#One Memory Per Repository In The Git Directory]] {strength: must, note: "sessions in several worktrees share one SQLite file; their writes serialise"}
- constrains:: [[ai-sdk#Embeddings Before The Transaction]] {strength: must, note: "vectors are computed before the write transaction, never inside it"}
- constrains:: [[langgraph#Index Statements Carry Text And Vectors]] {strength: must, note: "IndexConfig.embed runs before the write transaction"}
- constrains:: [[langgraph#Async By Worker Thread]] {strength: must, note: "abatch moves native calls off the event loop; writes still serialise"}
- constrains:: [[integrations#Async By Worker Thread]] {strength: must, note: "asave and adelete queue on the writer; the adapter does not retry"}
- constrains:: [[ingest#Apply Revalidates]] {strength: must, note: "model calls run before the write transaction, never inside it"}

## Publishable Crates

Every crate published to crates.io must depend only on registry crates; Cargo refuses git and path-only dependencies, optional ones included.

- constrains:: [[reasoning#Eyeron From Crates.io]] {strength: must, source: "cargo publish"}

## Caller Owns The Clock

The core never reads a clock to judge time-limited state: lease instants come from the caller. Only the outermost surfaces, the MCP server and the `tm` CLI, may default an instant to the wall clock, and they report the instant they used.

- constrains:: [[volatile-surfaces#Instants Are Required Below The Edges]] {strength: must, source: "openspec/changes/archive add-volatile-leases, design L2"}
- constrains:: [[storage#Leases]] {strength: must, source: "add-volatile-leases"}

## Store Never Calls A Model

The store and its packages never call an embedding or language model: vectors and model output come from the caller, so a store works offline and its results do not change with a provider.

- constrains:: [[templates#Offline Embeddings By Feature Hashing]] {strength: must, note: "templates hash words into vectors; a real model is the caller's"}
- constrains:: [[openspec:quickstart-templates#Templates run offline without keys]] {strength: must}
- constrains:: [[ingest#The Model Is A Callable]] {strength: must}

The rule is stated where vectors are written ([[query#Vector Recall#Embeddings And Models]]); companions that call a model, such as `tiramemsu-ingest`, take it as an argument.

## Site Has No Build Or Scripts

The website in `site/` is plain HTML and one stylesheet, with no build step, scripts, trackers or external loads, because `datenschutz.html` says so ([[architecture#Project Website]]).

- constrains:: [[templates#Quoted Regions]] {strength: must, note: "quotes on the site are checked by a script, not generated"}
- constrains:: [[templates#VHS Recordings]] {strength: must, note: "recordings are local MP4 files played by plain <video>"}
- constrains:: [[openspec:quickstart-templates#Documentation quotes the tested files]] {strength: must}
- constrains:: [[openspec:hero-demos#Reproducible recordings]] {strength: must}
