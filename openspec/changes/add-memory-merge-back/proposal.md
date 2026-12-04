# Memory merge-back: review a fork and bring it home

Phase 2b of git-like memory, after `add-memory-fork`. The decisions are D62 and D65–D72 in `lat.md/branching.md`. Peer sync stays in `add-memory-merge` (2c).

## Why

A fork is only half a feature: an agent tries something in a sandbox, and the useful result has to come back to the main memory after someone (or a policy) has looked at it. Forking products ship without merge-back (AWS Aurora PostgreSQL branching, Neon, E2B), so a reviewed merge-back is where tiramemsu can differ.

Most forks live for one task, so merge-back must not spend one of the 4 095 origin numbers on each fork (D62). It does not need to: a fork knows its parent and the id high-water marks at the fork (`add-memory-fork`), so every id at or below the marks is the parent's own id, and every id above them is new. Merge-back can therefore be a **squash**: the parent applies the child's net change in one transaction, changes inherited statements by id, and mints parent ids for the child's new statements, as `revert_to` already does for restored statements.

## What Changes

- **`Db::preview_merge_back(&child, opts)`** runs the merge-back as a dry run and returns a `MergeBackReport`:
  - `inserted`: child-new statements, with their future parent ids burned like any dry run;
  - `retracted`: inherited or earlier-merged statements the child retracted, with kind;
  - `cascaded`: parent dependents retracted as a consequence, and late arrivals (D68);
  - `conflicts`: `sys:one` values that would both be live (D67), and `sys:unique` clashes;
  - `failures`: commit-time schema, Datalog and ELPI check failures;
  - `skipped`: tags and transaction metadata left behind (D69), with counts;
  - `clean`: true when there are no conflicts, failures, cascades into parent statements or retractions of parent statements (D71).
- **`Tx::merge_back(&child, opts)`** applies it as one parent transaction, revalidating:
  - **Inherited ids:** ids ≤ the fork's high-water marks are the parent's ids; their child retractions are applied by id, with the child's retraction kind, and cascade in the parent.
  - **New ids:** child-new statements, nodes and blank nodes get fresh parent ids, references remapped, inserted references-first; the map is stored in `merge_map(fork, kind, child_id, parent_id)` so the next merge-back of the same child reuses it.
  - **Net change:** only the child's net change since the last merge-back of this child (or the fork) is applied; statements created and retracted in between are left out; content mode makes a child revert read as no change (D66).
  - **Cardinality:** `on_conflict: KeepBoth` (default), `PreferParent` or `PreferChild` (D67). `KeepBoth` never retracts a parent statement asserted after the fork; a `sys:unique` clash fails unless a preference is set.
  - **Late arrivals:** a child-new statement whose base is retracted in the parent is inserted and retracted with kind `Cascade` in the same transaction (D68).
  - **Derivations:** derived child statements go through `derive` with remapped supports, so a conclusion the parent already holds over the same supports is reused (D70).
  - **Embeddings:** embeddings of merged statements are copied when their model exists in the parent; others are listed in `unembedded`.
  - **Provenance:** the merge transaction carries `(tx sys:mergedBack …)` on the fork node; each merged or retracted statement gets a `merge_source(eid, fork, child_eid, child_t, child_instant)` row, plus the child transaction's `sys:author` and `sys:reason` (D69).
  - **Tag first:** with `tag_before` (default `merge-back/<label>/<n>`) the parent's previous transaction is tagged, so `revert_to` undoes the merge (D72).
  - **Cursor:** the parent records the child's last merged transaction; `fork_status` reports `ahead` from it.
- **Policy (D71).** `MergePolicy { auto_apply: bool }`: `Db::merge_back_if_clean` applies only a clean preview and otherwise returns the report with `needs_review = true`.
- **Surfaces.**
  - JSON bridge: read `previewMergeBack`; op `mergeBack`.
  - Node and Python wrappers.
  - `tm merge-back <parent> <child> [--dry-run] [--prefer parent|child] [--allow-expired]`.
  - MCP: `preview_merge_back` (read), and `merge_back`, listed only with `--allow-merge` and refused in read-only mode; without `--allow-merge`, an agent can preview but not apply.
- **Not breaking.** The tables `merge_map`, `merge_cursor` and `merge_source` come in the same format bump as `add-memory-fork` if both land in one release, else in the next free number.

## Capabilities

### New Capabilities

- `memory-merge-back`: preview, squash application, id mapping, conflict policies, late arrivals, provenance, policy gating, surfaces.

### Modified Capabilities

None.

## Impact

- **`crates/tm-core`:** new `src/merge_back.rs` on the backend-neutral write handle, reusing the diff of `src/diff.rs` and the references-first restore of `src/checkpoint.rs`; `src/storage/` (`merge_map`, `merge_cursor`, `merge_source`); `src/error.rs` (`MergeConflictUnresolved`, `ForkExpired`).
- **`crates/tm-redb`, `crates/tm-store`:** the two tables in layout 2 (or the next layout); conversion copies them.
- **Facade (`crates/tiramemsu`):** `src/fork.rs` gains `preview_merge_back`, `merge_back_if_clean`; `src/review.rs` the report types.
- **CLI, MCP, bindings:** `tm merge-back`; MCP `--allow-merge`; `bindings/json`, Node, Python.
- **Docs:** `lat.md/branching.md`, `lat.md/time-model.md#Checkpoints`, `lat.md/data-model.md#Fact Bundles` (bundles, merge-back and sync side by side), `lat.md/api.md#MCP Tools`.

## Non-goals

- Peer sync with stable ids across files (`add-memory-merge`).
- Bringing the parent's newer changes into the child: that is `add-memory-rebase`, which reuses this change's replay with the new fork as target.
- Merging a fork into anything but its own parent, or a grandchild directly into its grandparent (merge into the intermediate parent first).
- Three-way content merge of literal values: two different values are two statements, and the policy decides.
- Merging volatile values, saved answers or tags.
