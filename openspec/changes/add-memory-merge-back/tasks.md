# Tasks

## Dependencies

- `add-memory-fork` (lineage, high-water marks, `SameIdentity`, `sys:mergedBack`).
- Sealed-value tasks (5.x) wait for `add-crypto-shredding`.

## 1. Tables and errors

- [ ] 1.1 `merge_map`, `merge_cursor`, `merge_source` in SQLite (with the fork format or the next one) and redb (same layout rule); append-only triggers on `merge_map` and `merge_source`; `convert` copies them.
- [ ] 1.2 Errors `UnknownFork`, `ForkExpired`, `MergeConflictUnresolved` with JSON bridge codes.

## 2. Core

- [ ] 2.1 Net change of the child (design B1) on top of `crates/tm-core/src/diff.rs`, including restore cancellation. Annotate with `@tg: implements:: [[openspec:memory-merge-back#Merge-back applies the child's net change]]`.
- [ ] 2.2 Id mapping and references-first insertion (B2), sharing the remap code of `crates/tm-core/src/checkpoint.rs`. Annotate with `@tg: implements:: [[openspec:memory-merge-back#Inherited ids are kept and new ids are mapped]]`.
- [ ] 2.3 Apply order, already-retracted and late arrivals (B3). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Late arrivals are kept but not live]]`.
- [ ] 2.4 `on_conflict` for `sys:one` and `sys:unique` (B4). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Concurrent values are never replaced silently]]`.
- [ ] 2.5 Derivations through `derive` (B5). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Derivations are reused]]`.
- [ ] 2.6 `merge_source`, `sys:mergedBack`, skipped bookkeeping counts (B6). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Bookkeeping stays and provenance is recorded]]`.
- [ ] 2.7 Automatic tag before merge (B8). Annotate with `@tg: implements:: [[openspec:memory-merge-back#Merge-back is undoable]]`.
- [ ] 2.8 Embedding copy for statements whose model exists in the parent; `unembedded` otherwise.

## 3. Preview and policy

- [ ] 3.1 `Db::preview_merge_back` as a dry run, `clean` (B7), `Db::merge_back_if_clean` under one writer lock. Annotate with `@tg: implements:: [[openspec:memory-merge-back#Preview equals apply and defines clean]]`.

## 4. Surfaces

- [ ] 4.1 JSON bridge `previewMergeBack`, `mergeBack`; Node and Python wrappers with typed reports.
- [ ] 4.2 `tm merge-back [--dry-run] [--prefer parent|child] [--allow-expired] [--no-tag]`.
- [ ] 4.3 MCP `preview_merge_back`; `merge_back` behind `--allow-merge`, clean previews only. Annotate with `@tg: implements:: [[openspec:memory-merge-back#Agents apply merges only by opt-in]]`.

## 5. Sealed values (after `add-crypto-shredding`)

- [ ] 5.1 Re-seal child-new sealed values under the parent's key; `propagate_erasure` (B9).

## 6. Tests

- [ ] 6.1 `crates/tiramemsu/tests/merge_back.rs`, on both backends: one test per scenario of `memory-merge-back`, each with one `@tg: verifies::` comment directly above it.
- [ ] 6.2 Property test: for random child histories (asserts, retracts, supersedes, `sys:one` writes, reverts) with no concurrent parent writes, the parent's live content after merge-back equals the child's live content.
- [ ] 6.3 Property test: merge-back twice with no child change in between changes nothing.
- [ ] 6.4 Benchmark: merge-back of 10⁴ and 10⁵ child changes, writer-lock time.

## 7. Documentation

- [ ] 7.1 `lat.md/branching.md` (mark D62, D65–D72 accepted), `lat.md/time-model.md#Checkpoints`, `lat.md/data-model.md#Fact Bundles` (bundles vs merge-back vs sync), `lat.md/api.md#MCP Tools`; site article "Fork, review, merge back"; `tg check`, `tg ontology check`, `openspec validate add-memory-merge-back`.
