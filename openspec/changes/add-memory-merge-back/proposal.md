# Memory merge-back: review a fork and bring it home

Phase 2b of git-like memory, after `add-memory-fork`. The decisions are D62, D65–D72 and D78–D86 in `lat.md/branching.md`. Peer sync stays in `add-memory-merge` (2c).

Revised on 2026-12-04 after an architecture review for agent use. The review kept the squash design and changed four things: approval is bound to a digest of what was reviewed, the policy is a declared value owned by the parent, a merge that needs review is recorded as a request, and provenance is readable in queries. It also removed one rule (cardinality replacement during merge-back) that could replace a parent value without a conflict.

## Why

A fork is only half a feature: an agent tries something in a sandbox, and the useful result has to come back to the main memory after someone (or a policy) has looked at it. Forking products ship without merge-back (AWS Aurora PostgreSQL branching, Neon, E2B), so a reviewed merge-back is where tiramemsu can differ.

Most forks live for one task, so merge-back must not spend one of the 4 095 origin numbers on each fork (D62). It does not need to: a fork knows its parent and the id high-water marks at the fork (`add-memory-fork`), so every id at or below the marks is the parent's own id, and every id above them is new. Merge-back can therefore be a **squash**: the parent applies the child's net change in one transaction, changes inherited statements by id, and mints parent ids for the child's new statements, as `revert_to` already does for restored statements.

Agents use merge-back in four ways, and each one shaped a rule:

- **Fan-out and fan-in.** An orchestrator forks once per sub-agent and merges what comes back. The merges must give the same result in any order, and a fact two agents both found must arrive once, with both sources.
- **Review without the author.** The agent that did the work is gone when a person looks at it. The request has to be in the parent, and the approval has to cover exactly what the person saw.
- **Consolidation.** A clean-up agent mostly corrects existing facts. A policy that sends every correction to a reviewer makes such agents useless; a policy that lets them delete freely makes them dangerous.
- **Recovery.** One agent turns out to be wrong. Its contribution has to come out without undoing everyone else's.

## What Changes

- **`Db::preview_merge_back(&child, opts)`** runs the merge-back as a dry run and returns a `MergeBackReport`:
  - `inserted`: child-new statements, with their future parent ids burned like any dry run;
  - `existing`: child-new statements whose content the parent already holds (D83);
  - `retracted`: inherited or earlier-merged statements the child retracted, with kind;
  - `cascaded`: parent dependents retracted as a consequence, and late arrivals (D68);
  - `layers_lost`: parent statements newer than the fork that fall with a child retraction;
  - `conflicts`: `sys:one` values that would both be live (D67), `sys:unique` clashes, and corrections made on both sides;
  - `failures`: commit-time schema, Datalog and ELPI check failures;
  - `skipped`: tags, transaction metadata and skipped derivations, with counts;
  - `through`: the child transaction the preview read;
  - `digest`: what an approval is bound to (D78);
  - `review_reasons` and `clean` under the given policy (D79).
- **`Tx::merge_back(&child, opts)`** applies it as one parent transaction, revalidating:
  - **Snapshot:** the child is read in one snapshot, up to its last transaction or `through`.
  - **Inherited ids:** ids ≤ the fork's high-water marks are the parent's ids; their child retractions are applied by id, with the child's retraction kind, and cascade in the parent.
  - **New ids:** child-new statements, nodes and blank nodes get fresh parent ids, references remapped, inserted references-first; the map is stored in `merge_map(fork, kind, child_id, parent_id)`, and `View::resolve_merged` reads it.
  - **Net change:** only the child's net change since the last merge-back of this child (or the fork's base) is applied; statements created and retracted in between are left out; content mode makes a child revert read as no change (D66).
  - **Cardinality:** insertions never replace. `on_conflict: KeepBoth` (default), `PreferParent` or `PreferChild` (D67); a `sys:unique` clash fails unless a preference is set.
  - **Late arrivals:** a child-new statement whose referent is live in the child but not in the parent is inserted and retracted with kind `Cascade` in the same transaction (D68).
  - **Derivations:** derived child statements go through `derive` with remapped supports (D70), or are left to the parent's own rules with `derived: Skip`.
  - **Embeddings:** embeddings of merged statements are copied when their model exists in the parent; others are listed in `unembedded`.
  - **Provenance (D69, D84):** a `merge_source` row per statement; the metadata of each contributing child transaction as statements on a source transaction IRI; the virtual predicate `tm:mergedFrom`; `View::merge_source`; evidence that names the original authors.
  - **Tag first:** with `tag_before` (default `merge-back/<label>/<t>`) the parent's previous transaction is tagged, so `revert_to` undoes the merge (D72).
  - **Cursor:** the parent records the child's last merged transaction; `fork_status` reports `ahead` from it.
  - **Approval:** `expect: digest` fails with `PreviewStale` when the apply would differ from the reviewed preview (D78).
  - **Filter:** `filter` merges part of the change and leaves the cursor (D86).
- **Policy (D79).** `MergePolicy { auto_apply, scope, max_changes, max_behind, max_corrections }`. `Db::merge_back_if_clean` applies only a preview that is clean under it and otherwise returns the report with `needs_review` and the reasons.
- **Merge requests (D80).** `Db::request_merge_back`, `Db::merge_requests`, `Db::decline_merge_back`; the fork state `pending`.
- **Undo (D85).** `Tx::undo_merge_back(fork, merge_t)` and its preview take one merge-back out again.
- **Surfaces.**
  - JSON bridge: reads `previewMergeBack`, `mergeRequests`, `mergeSource`, `resolveMerged`, `previewUndoMergeBack`; ops `mergeBack`, `requestMergeBack`, `declineMergeBack`, `undoMergeBack`.
  - Node and Python wrappers.
  - `tm merge-back <parent> <child> [--dry-run] [--expect <digest>] [--prefer parent|child] [--filter …] [--allow-expired]`, `tm merge-requests <parent>`, `tm decline-merge`, `tm undo-merge`.
  - MCP: `preview_merge_back` and `merge_requests` (reads), `request_merge_back` (lineage only), `merge_back` (listed only with `--allow-merge`; clean previews under the server's `--merge-policy` only; refused in read-only mode), `undo_merge_back` (with `--allow-revert`). Reports are bounded.
- **Not breaking.** The tables `merge_map`, `merge_cursor` and `merge_source` come in the same format bump as `add-memory-fork` if both land in one release, else in the next free number.

## Capabilities

### New Capabilities

- `memory-merge-back`: preview, squash application, id mapping, conflict policies, late arrivals, provenance, approval digest, merge policy, merge requests, undo, partial merge-back, surfaces.

### Modified Capabilities

None. `tm:mergedFrom` is a requirement of `memory-merge-back`; the `virtual-predicates` requirements stay as they are.

## Impact

- **`crates/tm-core`:** new `src/merge_back.rs` on the backend-neutral write handle, reusing the diff of `src/diff.rs` and the references-first restore of `src/checkpoint.rs`; an insert path without cardinality replacement (shared with `add-memory-merge`); `src/storage/` (`merge_map`, `merge_cursor`, `merge_source`); `src/vocab.rs` and `src/engine/reserved.rs` (`sys:mergeRequested`, `sys:mergeDeclined`, `sys:mergeUndone`, `sys:mergeApproval`, the `urn:tiramemsu:fork:` subject namespace); `src/error.rs` (`MergeConflictUnresolved`, `ForkExpired`, `PreviewStale`).
- **Query engine:** the virtual predicate `tm:mergedFrom` in `tm-core`, `tm-sparql`, `tm-cypher` and the native runner; evidence in `src/conflict.rs` and recall.
- **`crates/tm-redb`, `crates/tm-store`:** the three tables in layout 2 (or the next layout); conversion copies them.
- **Facade (`crates/tiramemsu`):** `src/fork.rs` gains `preview_merge_back`, `merge_back_if_clean`, the request and undo calls; `src/review.rs` the report types and the digest.
- **CLI, MCP, bindings:** `tm merge-back` and friends; MCP `--allow-merge` and `--merge-policy`; `bindings/json`, Node, Python.
- **Dependencies:** a SHA-256 implementation (`sha2`), for the digest.
- **Docs:** `lat.md/branching.md`, `lat.md/time-model.md#Checkpoints`, `lat.md/data-model.md#Fact Bundles` (bundles, merge-back and sync side by side), `lat.md/api.md#MCP Tools`.

## Non-goals

- Peer sync with stable ids across files (`add-memory-merge`).
- Bringing the parent's newer changes into the child: that is `add-memory-rebase`, which reuses this change's replay with the new fork as target.
- Merging a fork into anything but its own parent, or a grandchild directly into its grandparent (merge into the intermediate parent first).
- Three-way content merge of literal values: two different values are two statements, and the policy decides.
- Entity resolution between nodes created in different forks.
- Merging volatile values (access counters included), saved answers or tags.
- Tracking what a fork read. Staleness is estimated by `max_behind`, not proven.
