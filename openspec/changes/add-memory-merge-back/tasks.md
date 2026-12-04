# Tasks

## Dependencies

- `add-memory-fork` (lineage, high-water marks, `base_t`, `SameIdentity`, `sys:mergedBack`, the MCP branch argument).
- Sealed-value tasks (7.x) wait for `add-crypto-shredding`.

## 1. Tables and errors

- [ ] 1.1 `merge_map`, `merge_cursor`, `merge_source` in SQLite (with the fork format or the next one) and redb (same layout rule); append-only triggers on `merge_map` and `merge_source`; `convert` copies them.
- [ ] 1.2 Errors `UnknownFork`, `ForkExpired`, `MergeConflictUnresolved` (carrying the clashing statements), `PreviewStale` with JSON bridge codes.
- [ ] 1.3 Engine-owned `sys:mergeRequested`, `sys:mergeDeclined`, `sys:mergeUndone`, `sys:mergeApproval`; user writes with a subject under `urn:tiramemsu:fork:` fail with `ReservedNamespace`.

## 2. Core

- [ ] 2.1 Net change of the child (design B1) on top of `crates/tm-core/src/diff.rs`: one read snapshot, `through`, restore cancellation, lineage statements as bookkeeping, base restores standing for their originals. Annotate with `@tg: implements:: [[openspec:memory-merge-back#Merge-back applies the child's net change]]`, `[[openspec:memory-merge-back#Merge-back reads one snapshot of the child]]` and `[[openspec:memory-merge-back#A fork's own lineage is not merged]]`.
- [ ] 2.2 Id mapping and references-first insertion (B2), sharing the remap code of `crates/tm-core/src/checkpoint.rs`; `View::resolve_merged`, composed rows for rebased forks. Annotate with `@tg: implements:: [[openspec:memory-merge-back#Inherited ids are kept and new ids are mapped]]` and `[[openspec:memory-merge-back#Child ids resolve in the parent]]`.
- [ ] 2.3 Existing content is mapped, not inserted (B2, D83). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Content the parent already holds is not duplicated]]`.
- [ ] 2.4 Apply order, already-retracted, late arrivals defined against the child (B3). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Late arrivals are kept but not live]]`.
- [ ] 2.5 `layers_lost` (B3). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Parent layers lost to a child retraction are reported]]`.
- [ ] 2.6 `DivergentCorrection` conflicts (B3). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Corrections on both sides are reported]]`.
- [ ] 2.7 Insertion without cardinality replacement; `on_conflict` for `sys:one` and `sys:unique` (B4). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Merge-back never replaces a parent value by cardinality]]` and `[[openspec:memory-merge-back#A preference resolves conflicts explicitly]]`.
- [ ] 2.8 Derivations through `derive`; `derived: Skip` (B5). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Derivations are reused]]`.
- [ ] 2.9 `merge_source` rows, `sys:mergedBack`, `sys:mergeApproval`, skipped bookkeeping counts; `View::merge_source` following supersede and restore links (B6). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Bookkeeping stays and provenance is recorded]]`.
- [ ] 2.10 Source transaction statements; the virtual predicate `tm:mergedFrom` in the SQL engine, the native runner, SPARQL and Cypher (`tiramemsu.mergedFrom`); source authors and sources in conflict and recall evidence (B6). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Provenance is queryable]]`; the reserved subject namespace (task 1.3) with `[[openspec:memory-merge-back#Provenance cannot be forged]]`.
- [ ] 2.11 Automatic tag `merge-back/<label>/<t>` before merge (B8). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Merge-back is undoable]]`.
- [ ] 2.12 Embedding copy for statements whose model exists in the parent; `unembedded` otherwise.
- [ ] 2.13 `filter` with closure, cursor left in place (B12). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Partial merge-back]]`.

## 3. Preview, approval and policy

- [ ] 3.1 `Db::preview_merge_back` as a dry run with the full report (B7). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Preview equals apply]]`.
- [ ] 3.2 Canonical encoding and SHA-256 digest of the effects; `expect` and `PreviewStale` (B7, D78). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Approval is bound to what was reviewed]]`.
- [ ] 3.3 `MergePolicy`, review reasons, corrections, `Db::merge_back_if_clean` under one writer lock (B7, D79). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Only a clean preview applies without review]]`, `[[openspec:memory-merge-back#The policy defines clean]]` and `[[openspec:memory-merge-back#Corrections are bounded and deletions are reviewed]]`.
- [ ] 3.4 `Db::request_merge_back`, `Db::merge_requests`, `Db::decline_merge_back`; fork state `pending`; `fork_status` shows a declined request (B10). Annotate with `@tg: implements:: [[openspec:memory-merge-back#A merge request waits for a reviewer]]` and `[[openspec:memory-merge-back#A refusal reaches the agent]]`.

## 4. Undo

- [ ] 4.1 `Tx::undo_merge_back` and `Db::preview_undo_merge_back` (B11). Annotate with `@tg: implements:: [[openspec:memory-merge-back#One merge-back can be undone]]` and `[[openspec:memory-merge-back#An undone merge-back stays undone]]`.

## 5. Surfaces

- [ ] 5.1 JSON bridge reads and ops of the proposal; Node and Python wrappers with typed reports.
- [ ] 5.2 `tm merge-back [--dry-run] [--expect] [--prefer parent|child] [--filter] [--allow-expired] [--no-tag]`, `tm merge-requests`, `tm decline-merge`, `tm undo-merge [--dry-run]`.
- [ ] 5.3 MCP `preview_merge_back`, `merge_requests`, `request_merge_back`; `merge_back` behind `--allow-merge` with `--merge-policy <file>`; `undo_merge_back` behind `--allow-revert`; no policy or preference arguments. Annotate with `@tg: implements:: [[openspec:memory-merge-back#Agents apply merges only by opt-in]]` and `[[openspec:memory-merge-back#Agents cannot choose the policy]]`.
- [ ] 5.4 Bounded MCP reports with totals and per-predicate and per-graph counts (B13). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Agent-facing reports are bounded]]`.

## 6. Tests

- [ ] 6.1 `crates/tiramemsu/tests/merge_back.rs`, on both backends: one test per scenario of `memory-merge-back`, each with one `@tg: verifies::` comment directly above it.
- [ ] 6.2 Property test: for random child histories (asserts, retracts, supersedes, `sys:one` writes, reverts) with no concurrent parent writes, the parent's live content after merge-back equals the child's live content.
- [ ] 6.3 Property test: merge-back twice with no child change in between changes nothing.
- [ ] 6.4 Property test: for random sibling forks under `KeepBoth` without `sys:unique` clashes, every merge order gives the same live content.
- [ ] 6.5 Property test: preview, then random parent and child writes, then apply with `expect`: the apply either fails with `PreviewStale` or commits exactly the previewed effects.
- [ ] 6.6 Property test: merge-back, random later writes, undo: every statement the merge inserted is not live, and every statement it retracted is live again or listed in `not_restored`.
- [ ] 6.7 Benchmark: merge-back of 10⁴ and 10⁵ child changes, writer-lock time, digest time.

## 7. Sealed values (after `add-crypto-shredding`)

- [ ] 7.1 Re-seal child-new sealed values under the parent's key; `propagate_erasure` (B9).

## 8. Documentation

- [ ] 8.1 `lat.md/branching.md` (mark D62, D65–D72 and D78–D86 accepted), `lat.md/time-model.md#Checkpoints`, `lat.md/data-model.md#Fact Bundles` (bundles vs merge-back vs sync), `lat.md/query.md` (`tm:mergedFrom`), `lat.md/api.md#MCP Tools`; site article "Fork, review, merge back"; `tg check`, `tg ontology check`, `openspec validate add-memory-merge-back`.
