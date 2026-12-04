---
type: Decision
openspec: [memory-fork, memory-merge-back, memory-rebase, memory-merge]
---
# Branching

Decisions D61–D77 of the branch-and-merge review of 2026-12-03 and its public review of 2026-12-04: forks of files, squash merge-back into the parent, rebase onto the parent's present, and sync between peers later. All are proposed; none is built.

They restructure phase 2 of git-like memory into four OpenSpec changes, built in order: `add-memory-fork`, `add-memory-merge-back`, `add-memory-rebase` and `add-memory-merge` (now sync only). Phase 1 is [[checkpoints]].

## A Branch Is A Forked File

D61 (proposed): a branch is a separate file forked from its parent. There are no heads inside one file, and D18 (no persistent branches inside a file) stays.

- motivated_by:: [[checkpoints#Agents Revert Only By Opt-In]] {weight: primary, since: "2026-12-03"}
- motivated_by:: [[constraints#Read Performance First]] {weight: secondary, note: "heads inside a file would add a visibility predicate to every scan"}

The market sells fork, checkpoint, rollback and diff; merge-back is rare (AWS Aurora PostgreSQL branching, 2026-12-02, has none). A reviewed merge-back is therefore the differentiator, and fleet sync is the later and smaller market.

## Two Merge Modes

D62 (proposed): merging comes in two modes. **Squash merge-back** brings a child's net change into its parent and mints parent ids; **sync** exchanges change sets between long-lived peers that keep one id per statement.

- motivated_by:: [[data-model#ObjectId#Origin Bits]] {weight: primary, since: "2026-12-03", note: "12 bits give 4 095 origins"}
- motivated_by:: [[branching#A Branch Is A Forked File]] {weight: secondary}

Most forks are sandboxes for one task. If every fork took an origin number for life, 4 095 numbers would run out in a busy deployment, and a number can never be reclaimed once its ids may exist elsewhere. Squash merge-back needs no origin number at all; only sync peers take one.

Rejected: sync for every fork (exhausts origins, and every child id then costs an 8-byte varint in the parent).

## Files Have An Identity And A Lineage

D63 (proposed): every file gets a UUID at migration, kept in a new `lineage` table; a fork gets a fresh UUID and records its parent's UUID, the parent's last transaction and the id high-water marks at the fork.

- motivated_by:: [[constraints#Same Logical Database]] {weight: primary, since: "2026-12-03", note: "the table exists in SQLite and redb alike"}

The parent records each fork as history: the engine-owned statement `(tx sys:forkedTo <urn:tiramemsu:fork:UUID>)` with the fork's label and expiry, and later `sys:mergedBack` and `sys:discarded`. Lineage events therefore appear in `asOf`, `diff` and audit like any statement.

A plain file copy keeps its source's UUID. Merge-back and sync refuse two files with the same UUID (`SameIdentity`) instead of producing false `MergeConflict`s from colliding counters. Turning an unmanaged copy into a fork is not supported.

## Fork Is A Copy-On-Write Clone

D64 (proposed): `Db::fork` takes the writer lock, makes the file durable, clones it with `clonefile` (macOS) or `FICLONE` reflink (Linux), falls back to a full copy, then rewrites the clone's identity and commits the parent's lineage statement.

- motivated_by:: [[constraints#Single Writer]] {weight: primary, since: "2026-12-03"}
- motivated_by:: [[constraints#Crash Consistency]] {weight: secondary}

SQLite checkpoints its WAL (`TRUNCATE`) before the clone; redb syncs pending non-durable commits. A crash before the lineage commit leaves an orphan file that has no parent record, so it cannot be merged back.

Rejected:

- **Thin branches** (parent at `t` plus a delta file): every read path and both engines would union two stores, which is what D18 avoids.
- **Replayed branches** (`db.with`): speculation is not a fork; it becomes a reviewable proposal in phase 3.
- **Partial forks in this change:** they need an id map from parent to child and come after merge-back.

## Squash Keeps Inherited Ids And Maps New Ones

D65 (proposed): in a child, ids at or below the fork's high-water marks are the parent's own ids. Merge-back applies changes to them by id, and gives every statement, node and blank node created in the child a fresh parent id.

- motivated_by:: [[checkpoints#Revert Retracts Then Restores]] {weight: primary, since: "2026-12-03", note: "references-first insertion with an eid map"}
- motivated_by:: [[constraints#Never Forget]] {weight: secondary}

The map from child id to parent id is kept in the parent's `merge_map`, so a second merge-back of the same child retracts or references what the first one brought, and is idempotent.

## Merge-Back Applies The Net Change

D66 (proposed): merge-back reads the child's net change since the last merge-back with the diff of [[checkpoints#Diff Reads Only The Changed Rows]], in content mode against inherited statements, so a revert in the child reads as no change.

- motivated_by:: [[checkpoints#Diff Reads Only The Changed Rows]] {weight: primary, since: "2026-12-03"}

Statements both created and retracted in the child are left out. Retractions keep their kind, and parent dependents of a retracted statement cascade as usual.

## Concurrent Cardinality Is Not Resolved Silently

D67 (proposed): merge-back never lets `sys:one` replacement retract a parent statement asserted after the fork. By default both values stay live and are reported as conflicts; `prefer_parent` or `prefer_child` resolves them explicitly.

- motivated_by:: [[constraints#Never Forget]] {weight: primary, since: "2026-12-03"}

Without the rule the last merge would win without anyone seeing the other value. `sys:unique` cannot keep both, so a unique clash fails the apply unless a preference is given.

## Late Arrivals Cascade

D68 (proposed): a merged statement that refers to a statement already retracted in the target is inserted and retracted with kind `Cascade` in the same transaction, and reported.

- motivated_by:: [[constraints#Grounded Memory]] {weight: primary, since: "2026-12-03"}

Refusing it would make sync diverge between peers that merged in different orders, and inserting it live would leave a live statement on a retracted base. Inserting it already retracted keeps the work in history, keeps memory grounded and converges.

## Bookkeeping Stays Home

D69 (proposed): tags and transaction metadata are not merged. The parent keeps, per merged statement, the child's UUID, transaction, instant and authoring metadata in the append-only `merge_source` table.

- motivated_by:: [[checkpoints#Bookkeeping Is Left Alone]] {weight: primary, since: "2026-12-03"}

Tag names are unique among live tags, so a child tag would collide with a parent tag of the same name. Child transaction ids mean nothing in the parent. Provenance stays answerable without a second transaction clock.

## Derivations Are Deduplicated On Merge-Back

D70 (proposed): a child derivation is merged through `derive` with remapped supports, so a conclusion the parent already holds over the same support set is `Existing`, not a duplicate.

- motivated_by:: [[derived-beliefs#Idempotent Per Support Set]] {weight: primary, since: "2026-12-03"}

Sync cannot do this, because which copy survives would depend on merge order; there, both derivations stay and each falls with its own support.

## Merge-Back Is Policy-Gated

D71 (proposed): agents may fork and preview; a merge-back applies automatically only when its preview is clean, and otherwise waits for a reviewer. The MCP tool that applies merges needs the server flag `--allow-merge`.

- motivated_by:: [[checkpoints#Agents Revert Only By Opt-In]] {weight: primary, since: "2026-12-03"}

A preview is clean when it has no conflicts, no failed checks, no cascade into parent statements and no retraction of a parent statement. An agent sandbox that deletes the parent's facts always needs review.

## Merge-Back Tags The Parent First

D72 (proposed): every merge-back tags the parent's previous transaction (default `merge-back/<label>/<n>`), so `revert_to` can undo it.

- motivated_by:: [[checkpoints#A Tag Is A Statement On A Transaction]] {weight: primary, since: "2026-12-03"}

A reverted merge-back stays reverted: the next merge-back of the same child finds the mapped statements retracted and does not restore them.

## Sync Origins Come From The Parent

D73 (proposed): a sync peer takes its origin number from the file it forked from, which records the assignment as lineage history; a fork's inherited ranges become a list of `(counter range, origin)` entries, one per ancestor.

- motivated_by:: [[data-model#ObjectId#Origin Bits]] {weight: primary, since: "2026-12-03"}

A copied file would otherwise claim every pre-fork id as its own origin and duplicate the shared history at the first merge.

## Rebase Re-Forks And Replays

D75 (proposed): rebase forks the parent at its present state and replays the old fork's net change into the new fork with the merge-back rules; it never pulls parent changes into the existing fork file.

- motivated_by:: [[branching#Squash Keeps Inherited Ids And Maps New Ones]] {weight: primary, since: "2026-12-04"}
- motivated_by:: [[branching#Merge-Back Applies The Net Change]] {weight: secondary, note: "one replay, two targets"}

Raised in the public review of 2026-12-04: a long-running fork drifts from its parent, and without rebase every disagreement surfaces at merge-back, in the parent. Re-forking keeps the one invariant the id scheme needs, that ids at or below a fork's marks are the parent's. An in-place pull would leave three kinds of ids above the marks and a map per pull. The old fork is untouched and listed as `rebased`; merging it back fails with `ForkRebased`.

## Rebase Settles Conflicts In The Branch

D76 (proposed): rebase applies the merge-back conflict policy to the new fork, so with `KeepBoth` both values stay live in the branch, where the agent or a reviewer resolves them with ordinary writes before merging back.

- motivated_by:: [[branching#Concurrent Cardinality Is Not Resolved Silently]] {weight: primary, since: "2026-12-04"}

Rebase writes no belief into the parent, only lineage, so agents may rebase with the permission they need to fork. Resolutions that retract parent facts still go to review at merge-back ([[branching#Merge-Back Is Policy-Gated]]).

## Rebase Renames What The Fork Created

D77 (proposed): statements, nodes and blank nodes the old fork created get new ids in the new fork, recorded in `rebase_map` and resolvable with `View::resolve_rebased`; inherited ids never change, and provenance keeps naming the first writer.

- motivated_by:: [[branching#Rebase Re-Forks And Replays]] {weight: primary, since: "2026-12-04"}

Like commit hashes in a git rebase, the fork's own ids are not stable across rebase. Keeping them would need holes in the counters and a second mark per kind.

## Erasure Crosses Forks

D74 (proposed): once `add-crypto-shredding` lands, a fork holds copies of its parent's keys, so `erase_subject` lists the live forks that still hold the subject's key, and merge-back carries erasures in both directions.

- motivated_by:: [[time-model#Erasure]] {weight: primary, since: "2026-12-03"}

Sealed values compare by stored ciphertext, so an erased copy and an intact copy of the same statement are equal content, not a conflict. Merge-back re-seals child values under the parent's key.
