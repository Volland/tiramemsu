## Context

`add-memory-fork` gives a fork a parent record with `fork_t` and high-water marks (`hw_stmt`, `hw_node`, `hw_bnode`). In the fork, ids at or below the marks are the parent's ids, and ids above them are new. `add-memory-merge-back` reads a fork's net change (B1), keeps inherited ids and re-mints new ones (B2), applies them in one transaction with late arrivals cascaded (B3), keeps concurrent `sys:one` values unless told otherwise (B4), and reuses derivations (B5).

After a fork, the parent's new statements get ids above the old marks, which collide with the fork's new ids. Any design that brings parent changes into a fork has to deal with two sets of ids above the old marks.

## Goals / Non-Goals

**Goals:**
- A fork can catch up with its parent, and disagreements surface in the branch, not in the parent.
- No new identity rules: after a rebase, the fork is an ordinary fork with ordinary high-water marks.
- Reuse the merge-back replay instead of a second merge algorithm.
- Undoable: the old fork survives the rebase.

**Non-Goals:**
- In-place rebase, rebasing peers, interactive rebase.

## Decisions

### R1. Rebase is re-fork plus replay, not an in-place pull (D75)

`rebase(old, dst)` forks the parent at its present transaction `T`, then replays the old fork's net change into the new fork. Because the new fork is an ordinary fork of the parent at `T`, its high-water marks are the parent's at `T`: everything the parent knows is inherited, and only replayed statements are new.

*Alternative rejected — in-place pull:* bring the parent's post-fork statements into the existing fork file, re-minting their ids there. The fork would then hold three kinds of ids above its marks (its own, pulled-from-parent, and their mappings), and every later merge-back would have to tell pulled statements (which must map back to their parent ids) from fork-new ones. Each pull would add another map, and a fork that pulled twice would carry two. Re-forking keeps the invariant that matters: *ids at or below the marks are the parent's*.

### R2. Replay is the merge-back replay with a different target

The merge-back code becomes one function, `replay(source, base, target, opts)`:

- `source`: the old fork; `base`: its parent record (marks, `fork_t`) and the parent's `merge_map` and `merge_cursor` for it; `target`: the parent for merge-back, the new fork for rebase.
- The change read from `source` starts at the merge-back cursor if the old fork was merged back before, else at `fork_t`. Statements already merged back are in the parent, so they are inherited by the new fork and are not replayed.
- An inherited id (≤ old marks) is the same id in the target, since the new fork copies the parent.
- An id the old fork created that the parent's `merge_map` already maps (merged back earlier) resolves to its parent id, which the new fork inherits.
- Any other id the old fork created is re-minted in the target and recorded in the target's map: `merge_map` in the parent, `rebase_map` in the new fork.
- "Concurrent" statements are those the target holds that the old fork never saw: parent statements asserted after the old fork's `fork_t`. For rebase, these are exactly the new fork's statements with `t_add` in `(old fork_t, T]`.

### R3. Conflicts land in the branch (D76)

Rebase uses the merge-back conflict policy, with `KeepBoth` as the default. Both values stay live in the **new fork**, and `RebaseReport.conflicts` lists them. The agent or a reviewer then resolves each one with an ordinary write in the fork, for example asserting the right `sys:one` value, which retracts the other through normal cardinality replacement. Because those statements are now inherited, the later merge-back sees only ordinary retractions of parent statements and goes to review under D71. This is the intended behaviour: changing the parent's facts always needs a reviewer, but the disagreement is settled where the work was done.

A `sys:unique` clash fails the rebase under `KeepBoth`, as in merge-back. Nothing is written to the parent, and the new fork file is deleted.

### R4. New statements get new ids (D77)

Statements, nodes and blank nodes the old fork created get new ids in the new fork, just as a git rebase gives commits new hashes. Inherited ids do not change. The new fork keeps `rebase_map(kind, old_id, new_id)`, append-only. `View::resolve_rebased(iri)` maps an old fork's skolem IRI to the new id, so an agent holding citations from before the rebase can translate them. The report returns the map.

*Alternative rejected:* keeping old ids by reserving the old fork's id range in the new fork. This would need holes in the counters and a second mark per kind, which is the in-place complexity of R1 again.

### R5. Lineage and the old fork

In one transaction, the parent records the new fork (`sys:forkedTo`, label, expiry carried over) and `(<new> sys:rebasedFrom <old>)`. `forks()` lists the old fork as `rebased`, and merge-back of the old file fails with `ForkRebased`, which stops the same work from being merged twice. The old file is untouched. Discarding the new fork while keeping the old one restores the old fork to `active`: `sys:discarded` on the new fork retracts the `rebased` state, because the state is derived from live lineage statements.

### R6. Protocol and locking

1. Fork the parent (`add-memory-fork` F3; the parent's writer lock is held only for durability and the clone).
2. Open the old fork read-only and the new fork read-write. Replay into the new fork in one transaction. The parent is not locked during replay.
3. On success, commit the parent's lineage transaction (`sys:forkedTo` and `sys:rebasedFrom`). On failure, delete the new file and record nothing.

`preview_rebase` runs steps 1–2 into a temporary file inside a dry-run transaction, then deletes the file. On file systems that can clone, the copy costs almost nothing. With a full copy, the preview costs a copy of the parent, and the report says so (`copy_method`).

### R7. Provenance

Every replayed statement gets a row in the new fork's `merge_source` (old fork UUID, old statement, transaction, instant, author, reason). The first rebase therefore does not lose who wrote what. A later merge-back copies these origin details into the parent's `merge_source` instead of naming the new fork's own transactions, so provenance points at the transaction that first wrote the statement, across any number of rebases.

## Risks / Trade-offs

- [Child-new ids change] → `rebase_map`, `resolve_rebased`, and the report. Documented as the cost of keeping the id invariant.
- [Tags in the fork are not carried] → listed in `skipped_tags`. A fork's tags name the old file's transactions, which do not exist in the new file. The old fork keeps them until discarded.
- [Rebase of a large fork holds the new fork's writer for the replay] → only the new file is locked; the parent keeps working.
- [Repeated rebases accumulate files] → the old fork is `rebased`, so `forks()` shows it, and `discard_fork` removes it.

## Migration Plan

`rebase_map` is created empty with the merge-back tables if both changes ship together, else by the next format (SQLite) and layout (redb). No graph row changes.

## Open Questions

- Should rebase optionally re-create the old fork's live tags on the rebase transaction, with a prefix (`rebased/<name>`), so a fork keeps its named moments as "before the rebase"?
- Should `rebase` delete the old fork automatically once the new fork is merged back, or always leave that to `discard_fork`?
