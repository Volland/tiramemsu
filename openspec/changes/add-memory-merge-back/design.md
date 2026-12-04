## Context

`add-memory-fork` gives each fork a `parent` lineage row: the parent's UUID, `fork_t`, and the high-water marks `hw_stmt`, `hw_node`, `hw_bnode`. Below the marks, the child's ids are the parent's ids, because the child is a copy. Above them, the child and the parent allocate independently, so equal numbers name different things.

`add-memory-checkpoints` already has the two building blocks: a net diff read from the event indexes, with a content mode that sees through `sys:restoredFrom` chains (`lat.md/checkpoints.md#Diff Reads Only The Changed Rows`), and a references-first restore with an eid map (`#Revert Retracts Then Restores`). Merge-back is a diff read from the child and a restore-like write into the parent.

Terms are file-local dictionary ids, so values travel by content, never by term id.

## Goals / Non-Goals

**Goals:**
- No origin number per fork; no rewritten row; the parent stays one gap-free history.
- A preview that is exactly what the apply does on an unchanged parent.
- Repeated merge-backs of a long-lived child are incremental and idempotent.
- Nothing in the parent is replaced silently.

**Non-Goals:**
- Stable ids across files (sync), merging non-parents. Rebase is `add-memory-rebase`; it reuses B1–B5, so they are written as a replay into a target (the parent here).

## Decisions

### B1. Reading the child's net change

Let `c0` be the child's transaction at the last merge-back of this child (the cursor in the parent's `merge_cursor` row for the fork UUID), or `fork_t` at the first merge-back. The change is the child's diff from `c0` to its last transaction, in statement mode, bookkeeping excluded, transient statements excluded. It splits into:

- **Inherited retractions:** removed statements with eid ≤ `hw_stmt`, or mapped in `merge_map`.
- **New statements:** added statements with eid > `hw_stmt` that are not in `merge_map`.
- **Restores in the child:** a new statement with a `sys:restoredFrom` chain ending in an inherited statement that is also among the removed ones, with equal content, cancels both (content-mode rule of D55). A child that tried something and reverted it therefore merges as nothing.

### B2. Id mapping

Ids ≤ the marks are kept. New ids are minted in the parent in ascending child order, which is references-first because a statement is always younger than what it references. The map is stored in `merge_map(fork TEXT, kind INTEGER, child_id INTEGER, parent_id INTEGER, PRIMARY KEY (fork, kind, child_id))`, append-only. A child-new statement that is already mapped is not inserted again; a later child retraction of it retracts the mapped parent statement.

Nodes and blank nodes created in the child follow the same rule. Named IRIs need no mapping: they are values.

### B3. Applying in one parent transaction

Order: tag (B8), retractions of inherited and mapped statements, then insertions, then `derive` calls for derived statements, then embeddings. Retracting first frees `sys:one` and `sys:unique` slots the child freed, as revert does.

- **Retraction of a statement already retracted in the parent:** no-op, reported as `already_retracted`.
- **Insertion referencing a statement retracted in the parent (late arrival, D68):** insert, then retract with kind `Cascade` in the same transaction; the date guards allow it.
- **Valid time** is copied; transaction time is the merge transaction.

### B4. Cardinality and uniqueness (D67)

For each inserted `sys:one` value, the parent's overlapping live values of the same subject split into two groups: statements live at `fork_t` that the child also held (the child either retracted them, which B3 already applied, or kept them, in which case ordinary replacement is what the child would have done), and statements asserted in the parent after `fork_t` (concurrent).

- `KeepBoth`: concurrent values are not replaced; both stay live and are listed in `conflicts`. Inherited values are replaced as ordinary `sys:one` writes do.
- `PreferParent`: the child's value is inserted and immediately retracted with kind `Cardinality` (kept in history, not live), and the conflict is reported as resolved.
- `PreferChild`: concurrent parent values are retracted with kind `Cardinality`.

`sys:unique` clashes with a concurrent parent statement fail the apply with `MergeConflictUnresolved` under `KeepBoth`, and follow the preference otherwise.

### B5. Derivations (D70)

A child statement with support links is merged through `derive(content, remapped supports)`. If the parent returns `Existing(D)`, the child id is mapped to `D` and nothing is inserted. Supports retracted in the parent make the derivation a late arrival (B3).

### B6. Provenance (D69)

Tags and transaction metadata of the child are not merged. For every inserted or retracted statement the parent writes `merge_source(eid, fork, child_eid, child_t, child_instant, author, reason)`, an append-only bookkeeping table written in the merge transaction, with the child transaction's `sys:author` and `sys:reason` copied as text. The merge transaction itself gets `(<urn:tiramemsu:fork:UUID> sys:mergedBack tx:<t>)`, so the fork lists as merged. A statement the child holds through a rebase already has a `merge_source` row in the child; merge-back copies that row's original fork, transaction, instant, author and reason, so provenance names the first writer (`add-memory-rebase` R7).

### B7. Preview and policy (D71)

`preview_merge_back` is the apply inside a dry-run transaction, as `preview_revert` and `preview_bundle` are; failures go into the report. `clean` = no `conflicts`, no `failures`, no retraction of a parent statement (inherited or concurrent), and no cascade into a statement that is neither inherited-and-retracted-by-the-child nor child-new. `merge_back_if_clean` runs the preview and the apply under one writer lock so nothing can commit in between.

### B8. Tag before merge (D72)

Unless `tag_before: None`, the parent tags its previous transaction `merge-back/<label>/<n>` (n increments per fork). A `revert_to` that tag retracts the merged statements; their `merge_map` rows remain, so the next merge-back sees them as mapped and retracted in the parent and does not insert them again. To bring them back, the reviewer reverts the revert.

### B9. Sealed values (after `add-crypto-shredding`)

Inherited sealed values compare by stored ciphertext and need nothing. Child-new sealed values are decrypted with the child's key and re-sealed under the parent's key for the subject. A subject the child erased is erased in the parent only with `propagate_erasure: true`; otherwise the merge reports it and the reviewer decides.

## Risks / Trade-offs

- [Squash loses per-transaction structure] → `merge_source` keeps child transaction, instant, author and reason per statement; the child file stays until discarded.
- [Long merges hold the parent's writer] → the merge is one transaction by design (atomic review); benchmarked at 10⁴ and 10⁵ child changes; very large merges are a documented limit.
- [A child reads a parent that moved on] → `behind` in `fork_status`; concurrent values are conflicts, never silent replacements.
- [Ids of child-new statements differ between child and parent] → by design (squash); `merge_map` answers "which parent statement is child statement n".

## Migration Plan

`merge_map`, `merge_cursor` and `merge_source` are created empty by the fork format if both changes ship together, else by the next free format number (SQLite) and layout (redb). No graph row changes.

## Open Questions

- Should `KeepBoth` conflicts also be written as review items (statements) so a later reviewer can find them without the report?
- Should merge-back carry the child's tags with a prefix (`<label>/<name>`) instead of skipping them?
- Should `MergePolicy` allow a small number of parent retractions in a clean preview (for example corrections of `sys:one` values an agent was asked to fix), or must every retraction of a parent statement go to a reviewer as now?
