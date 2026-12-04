## Context

`add-memory-fork` gives a fork a parent record with `fork_t` and high-water marks (`hw_stmt`, `hw_node`, `hw_bnode`). In the fork, ids at or below the marks are the parent's ids, and ids above them are new. `add-memory-merge-back` reads a fork's net change (B1), keeps inherited ids and re-mints new ones (B2), applies them in one transaction with late arrivals cascaded (B3), keeps concurrent `sys:one` values unless told otherwise (B4), and reuses derivations (B5).

After a fork, the parent's new statements get ids above the old marks, which collide with the fork's new ids. Any design that brings parent changes into a fork has to deal with two sets of ids above the old marks.

This design was revised on 2026-12-04 after an architecture review for agent use (`lat.md/branching.md`, D87). The re-fork design stands. The review found five places where it lost something: ids after a second rebase, forks of the old fork, writes to the old fork after the rebase, the branch name an agent holds, and a conflict left unresolved in the branch. The revised decisions are marked *(revised)* and the new one *(new)*.

## Goals / Non-Goals

**Goals:**
- A fork can catch up with its parent, and disagreements surface in the branch, not in the parent.
- No new identity rules: after a rebase, the fork is an ordinary fork with ordinary high-water marks.
- Reuse the merge-back replay instead of a second merge algorithm.
- Undoable: the old fork survives the rebase.
- An agent keeps its branch name and can translate every citation it made, across any number of rebases.
- Nothing is lost without a report: not a write that arrives late in the old fork, and not a fork of the old fork.

**Non-Goals:**
- In-place rebase, rebasing peers, interactive rebase.

## Decisions

### R1. Rebase is re-fork plus replay, not an in-place pull (D75)

`rebase(old, dst)` forks the parent at its present transaction `T`, then replays the old fork's net change into the new fork. Because the new fork is an ordinary fork of the parent at `T`, its high-water marks are the parent's at `T`: everything the parent knows is inherited, and only replayed statements are new.

*Alternative rejected — in-place pull:* bring the parent's post-fork statements into the existing fork file, re-minting their ids there. The fork would then hold three kinds of ids above its marks (its own, pulled-from-parent, and their mappings), and every later merge-back would have to tell pulled statements (which must map back to their parent ids) from fork-new ones. Each pull would add another map, and a fork that pulled twice would carry two. Re-forking keeps the invariant that matters: *ids at or below the marks are the parent's*.

### R2. Replay is the merge-back replay with a different target

The merge-back code becomes one function, `replay(source, base, target, opts)`:

- `source`: the old fork; `base`: its parent record (marks, `fork_t`, `base_t`) and the parent's `merge_map` and `merge_cursor` for it; `target`: the parent for merge-back, the new fork for rebase.
- The old fork is read in one snapshot, up to its last transaction `old_t`. The change starts at the merge-back cursor if the old fork was merged back before, else at `base_t`. Statements already merged back are in the parent, so they are inherited by the new fork and are not replayed.
- A fork made at a checkpoint (`add-memory-fork` F7) is replayed from its base like any other. The new fork stands on the parent's present, not on the checkpoint: rebasing such a fork is how its work is brought forward.
- An inherited id (≤ old marks) is the same id in the target, since the new fork copies the parent.
- An id the old fork created that the parent's `merge_map` already maps (merged back earlier) resolves to its parent id, which the new fork inherits.
- Any other id the old fork created is re-minted in the target and recorded in the target's map: `merge_map` in the parent, `rebase_map` in the new fork.
- "Concurrent" statements are those the target holds that the old fork never saw: parent statements asserted after the old fork's `fork_t`. For rebase, these are exactly the new fork's statements with `t_add` in `(old fork_t, T]`.
- The replay inserts without cardinality replacement (`add-memory-merge-back` B4), reports `existing`, `layers_lost` and `DivergentCorrection` as merge-back does (B2, B3), and takes the same `derived` option (B5).

### R3. Conflicts land in the branch (D76)

Rebase uses the merge-back conflict policy, with `KeepBoth` as the default. Both values stay live in the **new fork**, and `RebaseReport.conflicts` lists them. The agent or a reviewer then resolves each one with an ordinary write in the fork, for example asserting the right `sys:one` value, which retracts the other through normal cardinality replacement. Because those statements are now inherited, the later merge-back sees only ordinary retractions of parent statements and goes to review under D71. This is the intended behaviour: changing the parent's facts always needs a reviewer, but the disagreement is settled where the work was done.

A conflict that nobody resolves stays a conflict. `View::conflicts` on the new fork lists it at any time, so an agent does not need the report to find it again. If the fork is merged back with both values still live, merge-back does not replace the parent's value: it inserts the fork's value beside it and reports the conflict (`add-memory-merge-back` B4). The first design would have let the fork's value win there without a word.

A `sys:unique` clash fails the rebase under `KeepBoth` with `MergeConflictUnresolved`, which names the clashing statements. Nothing is written to the parent, and the new fork file is deleted. The agent retracts or changes its value in the old fork, or chooses a preference, and rebases again; `preview_rebase` shows the clash first.

### R4. New statements get new ids (D77)

Statements, nodes and blank nodes the old fork created get new ids in the new fork, just as a git rebase gives commits new hashes. Inherited ids do not change. The new fork keeps `rebase_map(fork, kind, old_id, new_id)`, append-only, where `fork` is the UUID of the fork the old id belongs to. `View::resolve_rebased(fork, iri)` maps a skolem IRI of that fork to the new id, so an agent holding citations from before the rebase can translate them. The report returns the map.

The new fork is a clone of the parent, not of the old fork, so it does not inherit the old fork's own `rebase_map`. A second rebase therefore copies the rows of the old fork's map into the new one, composed with the new ids: after any number of rebases one lookup in the current fork resolves an id from any earlier one. The first design kept a map without the fork column, which could answer only for the fork just before. After merge-back the parent resolves the same ids through `merge_map` (`add-memory-merge-back` B2).

*Alternative rejected:* keeping old ids by reserving the old fork's id range in the new fork. This would need holes in the counters and a second mark per kind, which is the in-place complexity of R1 again.

### R5. Lineage and the old fork

In one transaction, the parent records the new fork (`sys:forkedTo`, label, expiry carried over) and `(<new> sys:rebasedFrom <old>)` with the old fork's transaction `old_t`. `forks()` lists the old fork as `rebased`, and merge-back of the old file fails with `ForkRebased`, which stops the same work from being merged twice. The old file is untouched. Discarding the new fork while keeping the old one restores the old fork to `active`: `sys:discarded` on the new fork retracts the `rebased` state, because the state is derived from live lineage statements.

- **The label moves.** A rebased fork no longer holds its label (`add-memory-fork` F5), so the new fork takes it, and an agent that addresses its branch as `plan-a` reaches the new file on its next call. This is what keeps a rebase from stranding an agent on the old file.
- **Late writes are counted.** A writer that still holds the old file open can commit after `old_t`. Those transactions are in no fork that can be merged. `fork_status` of a rebased fork reports them as `stranded`, and rebasing the new fork does not pick them up; the operator discards the new fork and rebases the old one again.
- **Forks of the old fork.** A fork of the old fork names the old fork's UUID as its parent and cannot be merged into the new one. Rebase fails with `ForkHasForks`, writing nothing, while the old fork has a fork that is neither merged back, discarded nor rebased. Merge the grandchild into the old fork first, or discard it.
- **A pending merge request is void.** A request recorded for the old fork (`add-memory-merge-back` B10) names a digest of work that will now be merged from another file. The rebase transaction clears it; the agent asks again from the new fork.

### R6. Protocol and locking

1. Fork the parent (`add-memory-fork` F3; the parent's writer lock is held only for durability and the clone).
2. Open a read snapshot of the old fork and the new fork read-write. Replay into the new fork in one transaction. The parent is not locked during replay, and a writer in the old fork is not blocked.
3. On success, commit the parent's lineage transaction (`sys:forkedTo` and `sys:rebasedFrom`). On failure, delete the new file and record nothing.

`preview_rebase` runs steps 1–2 into a temporary file inside a dry-run transaction, then deletes the file. On file systems that can clone, the copy costs almost nothing. With a full copy, the preview costs a copy of the parent, and the report says so (`copy_method`).

### R7. Provenance

Every replayed statement gets a row in the new fork's `merge_source` (old fork UUID, old statement, transaction, instant), and the metadata of each old transaction that contributed is written onto its source transaction IRI, as in merge-back (`add-memory-merge-back` B6). The first rebase therefore does not lose who wrote what, and `tm:mergedFrom` answers it in the branch as it does in the parent. A later merge-back copies these origin details into the parent's `merge_source` instead of naming the new fork's own transactions, so provenance points at the transaction that first wrote the statement, across any number of rebases.

### R8. Rebase for agents *(new)*

Rebase needs the permission to fork and no more (D76), so an agent can rebase on its own when a merge-back preview says `Stale` or shows conflicts.

- The MCP tools take the branch label, never a path, and the response names the new fork's UUID.
- A rebased fork does not count toward `--max-forks`, and the server prunes its file after `--fork-grace` like a discarded fork's. Until then the rebase can be undone by discarding the new fork.
- Reports are bounded as merge-back reports are (`add-memory-merge-back` B13).
- `fork_status` reports `behind`, so an agent can check whether a rebase is worth doing before it previews one.

## Risks / Trade-offs

- [Child-new ids change] → `rebase_map`, `resolve_rebased`, and the report. Documented as the cost of keeping the id invariant.
- [Tags in the fork are not carried] → listed in `skipped_tags`. A fork's tags name the old file's transactions, which do not exist in the new file. The old fork keeps them until discarded.
- [Rebase of a large fork holds the new fork's writer for the replay] → only the new file is locked; the parent keeps working.
- [Repeated rebases accumulate files] → the old fork is `rebased`, so `forks()` shows it; `discard_fork` removes it, and the MCP server prunes it after the grace period.
- [A writer keeps the old file open] → the label moves, so MCP callers follow; library callers see `stranded` in `fork_status` and `ForkRebased` at merge-back.
- [A fork with forks of its own cannot be rebased] → `ForkHasForks` names them; merge or discard them first.

## Migration Plan

`rebase_map` is created empty with the merge-back tables if both changes ship together, else by the next format (SQLite) and layout (redb). No graph row changes.

## Open Questions

- Should rebase optionally re-create the old fork's live tags on the rebase transaction, with a prefix (`rebased/<name>`), so a fork keeps its named moments as "before the rebase"?

Settled by the review: the library never deletes the old fork; the MCP server prunes it after the grace period (R8).
