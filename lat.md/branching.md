---
type: Decision
openspec: [memory-fork, memory-merge-back, memory-rebase, memory-merge]
---
# Branching

Decisions D61–D88 of the branch-and-merge reviews of 2026-12-03/04: file forks, squash merge-back, rebase and peer sync. Forks, merge-back and rebase (D61–D72, D75–D87) are built; peer sync and erasure remain proposed.

They restructure phase 2 of git-like memory into four OpenSpec changes, built in order: `add-memory-fork`, `add-memory-merge-back`, `add-memory-rebase` and `add-memory-merge` (now sync only). Phase 1 is [[checkpoints]].

D61–D74 come from the design review of 2026-12-03, D75–D77 from the public review of 2026-12-04, and D78–D88 from the architecture review for agent use of the same day, which also revised D64, D67, D69, D71 and D72 in place.

## A Branch Is A Forked File

D61 (accepted): a branch is a separate file forked from its parent. There are no heads inside one file, and D18 (no persistent branches inside a file) stays.

- motivated_by:: [[checkpoints#Agents Revert Only By Opt-In]] {weight: primary, since: "2026-12-03"}
- motivated_by:: [[constraints#Read Performance First]] {weight: secondary, note: "heads inside a file would add a visibility predicate to every scan"}

The market sells fork, checkpoint, rollback and diff; merge-back is rare (AWS Aurora PostgreSQL branching, 2026-12-02, has none). A reviewed merge-back is therefore the differentiator, and fleet sync is the later and smaller market.

## Two Merge Modes

D62 (accepted): merging comes in two modes. **Squash merge-back** brings a child's net change into its parent and mints parent ids; **sync** exchanges change sets between long-lived peers that keep one id per statement.

- motivated_by:: [[data-model#ObjectId#Origin Bits]] {weight: primary, since: "2026-12-03", note: "12 bits give 4 095 origins"}
- motivated_by:: [[branching#A Branch Is A Forked File]] {weight: secondary}

Most forks are sandboxes for one task. If every fork took an origin number for life, 4 095 numbers would run out in a busy deployment, and a number can never be reclaimed once its ids may exist elsewhere. Squash merge-back needs no origin number at all; only sync peers take one.

Rejected: sync for every fork (exhausts origins, and every child id then costs an 8-byte varint in the parent).

## Files Have An Identity And A Lineage

D63 (accepted): every file gets a UUID at migration, kept in a new `lineage` table; a fork gets a fresh UUID and records its parent's UUID, the parent's last transaction and the id high-water marks at the fork.

- motivated_by:: [[constraints#Same Logical Database]] {weight: primary, since: "2026-12-03", note: "the table exists in SQLite and redb alike"}

The parent records each fork as history: the engine-owned statement `(tx sys:forkedTo <urn:tiramemsu:fork:UUID>)` with the fork's label and expiry, and later `sys:mergedBack` and `sys:discarded`. Lineage events therefore appear in `asOf`, `diff` and audit like any statement.

A plain file copy keeps its source's UUID. Merge-back and sync refuse two files with the same UUID (`SameIdentity`) instead of producing false `MergeConflict`s from colliding counters. Turning an unmanaged copy into a fork is not supported.

## Fork Is A Copy-On-Write Clone

D64 (accepted, revised 2026-12-04): `Db::fork` makes the file durable, takes the writer lock, clones the file (`clonefile`, `FICLONE` reflink, or a full copy), gives the clone its identity, and commits the parent's lineage statement.

- motivated_by:: [[constraints#Single Writer]] {weight: primary, since: "2026-12-03"}
- motivated_by:: [[constraints#Crash Consistency]] {weight: secondary}

SQLite checkpoints its WAL (`TRUNCATE`) before taking the lock, because it refuses a checkpoint inside a transaction, then checks under the lock that the WAL is empty and starts again if a commit slipped in. redb makes pending commits durable. The clone gets its new identity under a temporary name and is renamed into place, so no file with the parent's UUID ever appears at the destination. A crash before the lineage commit leaves an orphan file that has no parent record, so it cannot be merged back.

Built in `crates/tiramemsu/src/fork.rs`: the writer mutex is held while the file is cloned; on SQLite the executor runs the `TRUNCATE` checkpoint outside a transaction, then `BEGIN IMMEDIATE`, and retries within `ForkOptions.timeout` until the `-wal` file is empty. A fork whose lineage commit fails removes its file again. `Db::forks`, `Db::fork_status` and `Db::discard_fork` read and write only the lineage statements; `discard_fork` with `delete_file` needs the file's path because the parent never records it.

On redb the fork closes the file around the clone ([[crates/tm-redb/src/store.rs#RedbStore#with_closed]]), because redb marks a file it has open for writing as needing repair and a clone of a live file would be repaired by a scan of the whole file on its first open. Readers and writers wait while it is closed.

Measured (2026-12-05, `bench/fork/README.md`, `tm-bench --example fork`): before `with_closed`, an idle SQLite fork took 9–25 ms from 10⁵ to 10⁷ statements (13.7 s under writes at 10⁷, writer wait 13.4 s) and a redb fork grew with the file (0.9 s at 10⁵, 13.1 s at 10⁶, 129 s at 10⁷) because of a repair scan on first open. With `with_closed` (re-measured at 10⁵ and 10⁶), idle redb clone forks dropped to 53 ms at 10⁵ (17× faster) and 1.07 s at 10⁶ (12× faster), and SQLite 10⁶ writer wait under writes dropped from 1.34 s to 3.8 ms. On macOS the `Full` mode appears to clone as well, so the benchmark has not yet measured a physical copy.

Rejected:

- **Thin branches** (parent at `t` plus a delta file): every read path and both engines would union two stores, which is what D18 avoids.
- **Replayed branches** (`db.with`): speculation is not a fork; it becomes a reviewable proposal in phase 3.
- **Partial forks in this change:** they need an id map from parent to child and come after merge-back.

## Squash Keeps Inherited Ids And Maps New Ones

D65 (accepted): in a child, ids at or below the fork's high-water marks are the parent's own ids. Merge-back applies changes to them by id, and gives every statement, node and blank node created in the child a fresh parent id.

- motivated_by:: [[checkpoints#Revert Retracts Then Restores]] {weight: primary, since: "2026-12-03", note: "references-first insertion with an eid map"}
- motivated_by:: [[constraints#Never Forget]] {weight: secondary}

The map from child id to parent id is kept in the parent's `merge_map`, so a second merge-back of the same child retracts or references what the first one brought, and is idempotent.

## Merge-Back Applies The Net Change

D66 (accepted): merge-back reads the child's net change since the last merge-back with the diff of [[checkpoints#Diff Reads Only The Changed Rows]], in content mode against inherited statements, so a revert in the child reads as no change.

- motivated_by:: [[checkpoints#Diff Reads Only The Changed Rows]] {weight: primary, since: "2026-12-03"}

Statements both created and retracted in the child are left out. Retractions keep their kind, and parent dependents of a retracted statement cascade as usual.

## Concurrent Cardinality Is Not Resolved Silently

D67 (accepted, revised 2026-12-04): merge-back inserts without `sys:one` replacement, so it retracts only what the child retracted. Overlapping values stay live and are reported as conflicts unless `prefer_parent` or `prefer_child` is set.

- motivated_by:: [[constraints#Never Forget]] {weight: primary, since: "2026-12-03"}

Without the rule the last merge would win without anyone seeing the other value. `sys:unique` cannot keep both, so a unique clash fails the apply unless a preference is given.

The first wording let an inserted value replace parent values the child had inherited. A child that replaced an inherited value has that retraction in its diff already, so the rule added nothing there. It did harm in one case: a rebase that kept both values ([[branching#Rebase Settles Conflicts In The Branch]]) and was merged back unresolved would have retracted the parent's value. Under `KeepBoth`, sibling forks now merge back to the same live content in any order.

## Late Arrivals Cascade

D68 (accepted): a merged statement that refers to a statement already retracted in the target is inserted and retracted with kind `Cascade` in the same transaction, and reported.

- motivated_by:: [[constraints#Grounded Memory]] {weight: primary, since: "2026-12-03"}

Refusing it would make sync diverge between peers that merged in different orders, and inserting it live would leave a live statement on a retracted base. Inserting it already retracted keeps the work in history, keeps memory grounded and converges.

## Bookkeeping Stays Home

D69 (accepted, revised 2026-12-04): tags are not merged, and child metadata is never written onto parent transactions. The parent keeps, per merged statement, the child's UUID, transaction and instant in the append-only `merge_source` table.

- motivated_by:: [[checkpoints#Bookkeeping Is Left Alone]] {weight: primary, since: "2026-12-03"}

Tag names are unique among live tags, so a child tag would collide with a parent tag of the same name. Child transaction ids mean nothing in the parent. Provenance stays answerable without a second transaction clock. How the metadata itself is kept and queried is [[branching#Provenance Is Queryable]].

## Derivations Are Deduplicated On Merge-Back

D70 (accepted): a child derivation is merged through `derive` with remapped supports, so a conclusion the parent already holds over the same support set is `Existing`, not a duplicate.

- motivated_by:: [[derived-beliefs#Idempotent Per Support Set]] {weight: primary, since: "2026-12-03"}

Sync cannot do this, because which copy survives would depend on merge order; there, both derivations stay and each falls with its own support.

## Merge-Back Is Policy-Gated

D71 (accepted, revised 2026-12-04): agents may fork, preview and request; a merge-back applies automatically only when its preview is clean under the parent's policy, else it waits for a reviewer. The MCP apply tool needs `--allow-merge`.

- motivated_by:: [[checkpoints#Agents Revert Only By Opt-In]] {weight: primary, since: "2026-12-03"}

A preview is clean when it has no conflicts, no failed checks, no cascade into parent statements, no parent layer lost and no retraction of a parent statement beyond the corrections the policy allows ([[branching#The Policy Is The Parent's]]). An agent sandbox that deletes the parent's facts always needs review. A merge that needs review is recorded ([[branching#A Merge Request Is Lineage]]) and approved by digest ([[branching#Approval Is Bound To A Digest]]).

## Merge-Back Tags The Parent First

D72 (accepted, revised 2026-12-04): every merge-back tags the parent's previous transaction (default `merge-back/<label>/<t>`, with the merge transaction's number), so `revert_to` can undo it.

- motivated_by:: [[checkpoints#A Tag Is A Statement On A Transaction]] {weight: primary, since: "2026-12-03"}

A reverted merge-back stays reverted: the next merge-back of the same child finds the mapped statements retracted and does not restore them. The transaction number keeps the tag name unique when a label is used again after a discard; a counter per fork did not. `revert_to` also undoes everything after the merge, so taking out one merge among several is [[branching#One Merge-Back Can Be Undone]].

## Sync Origins Come From The Parent

D73 (accepted, 2026-12-11): a peer takes its origin number from the file it forked from, which records it as lineage history (`sys:peerOrigin`); inherited ranges are `(kind, hi, origin)` rows, one per ancestor.

- motivated_by:: [[data-model#ObjectId#Origin Bits]] {weight: primary, since: "2026-12-03"}

A copied file would otherwise claim every pre-fork id as its own origin and duplicate the shared history at the first merge.

Implemented on both backends (SQLite format 9, redb layout 4, [[crates/tiramemsu/src/sync.rs]], [[crates/tm-core/src/sync.rs]]): `Db::make_peer` numbers a fork (a root takes 1 first), `Db::set_origin` numbers an unrelated file once, and a fork of a peer starts without a number or cursors. A merged-back fork, a rebased fork and a fork made at a checkpoint cannot become peers, and a peer is not merged back. The registry, ranges, `merged_from` and `sync_peer` tables are in [[storage#Format Versioning]].

## Peers Exchange Change Sets

A change set carries the changes of one peer's transactions in canonical ids, and a merge is the union of statements plus the earliest retraction of each, so peers converge whatever the order and repetition of merges.

`Db::export_changes` reads the event log ([[crates/tm-core/src/merge.rs]]): every statement of any origin asserted or retracted in the range, with everything it references, references first; tags, lineage and other bookkeeping, and sealed values stay home; the metadata statements of the origin transactions travel unless `metadata: false`; with a peer named, its own assertions are not sent back. With a graph filter only members of the named graphs travel: a closure that reaches a statement outside them is left out whole and listed in `ChangeSet.excluded` (the exporter's report, not on the wire), the same on SQLite and redb. The membership rows that place the exported statements travel with them, and a member retracted in the range keeps its retraction in the export. `Tx::merge` runs one algorithm, `merge_into` ([[crates/tm-core/src/merge.rs]]), through a host trait that the SQL engine ([[crates/tm-core/src/engine/merge.rs]]) and the storage-trait engine ([[crates/tm-store/src/engine/merge.rs]]) implement, so SQLite and redb files exchange change sets freely. It inserts unknown ids, leaves equal content alone, fails with `MergeConflict` on other content, retracts with the reported kind and cascades local layers, inserts a statement over a retracted referent and retracts it at once (late arrival), and records `merged_from`. `Db::preview_merge` is the same merge in a dry run, and `max_retracts_local` refuses a merge that retracts statements this file originated.

Across origins `sys:one` and `sys:unique` are not enforced: violations show in `View::conflicts` with `cross_origin: true`, and `View::with_origin_precedence` hides lower-ranked `sys:one` values on live views, so SPARQL, Cypher and the Rust API agree. SQL planning applies it as a predicate; the storage-trait scans (redb, and the native LFTJ and path regions on SQLite) apply it in `View::scan` through `PrecedenceFilter` ([[crates/tm-core/src/sync.rs]]). Datalog, ELPI and N3 reads do not apply it. Converting a peer between backends keeps its number, registry, ranges, `merged_from` rows and cursors.

## Rebase Re-Forks And Replays

D75 (accepted): rebase forks the parent at its present state and replays the old fork's net change into the new fork with the merge-back rules; it never pulls parent changes into the existing fork file.

- motivated_by:: [[branching#Squash Keeps Inherited Ids And Maps New Ones]] {weight: primary, since: "2026-12-04"}
- motivated_by:: [[branching#Merge-Back Applies The Net Change]] {weight: secondary, note: "one replay, two targets"}

Raised in the public review of 2026-12-04: a long-running fork drifts from its parent, and without rebase every disagreement surfaces at merge-back, in the parent. Re-forking keeps the one invariant the id scheme needs, that ids at or below a fork's marks are the parent's. An in-place pull would leave three kinds of ids above the marks and a map per pull. The old fork is untouched and listed as `rebased`; merging it back fails with `ForkRebased`.

## Rebase Settles Conflicts In The Branch

D76 (accepted): rebase applies the merge-back conflict policy to the new fork, so with `KeepBoth` both values stay live in the branch, where the agent or a reviewer resolves them with ordinary writes before merging back.

- motivated_by:: [[branching#Concurrent Cardinality Is Not Resolved Silently]] {weight: primary, since: "2026-12-04"}

Rebase writes no belief into the parent, only lineage, so agents may rebase with the permission they need to fork. Resolutions that retract parent facts still go to review at merge-back ([[branching#Merge-Back Is Policy-Gated]]).

## Rebase Renames What The Fork Created

D77 (accepted): statements, nodes and blank nodes the old fork created get new ids in the new fork, recorded in `rebase_map` and resolvable with `View::resolve_rebased`; inherited ids never change, and provenance keeps naming the first writer.

- motivated_by:: [[branching#Rebase Re-Forks And Replays]] {weight: primary, since: "2026-12-04"}

Like commit hashes in a git rebase, the fork's own ids are not stable across rebase. Keeping them would need holes in the counters and a second mark per kind.

## Approval Is Bound To A Digest

D78 (accepted): a merge-back preview carries a SHA-256 digest of the child range read and of every effect; an apply with `expect` fails with `PreviewStale` when what it would commit differs, so a reviewer approves exactly what they saw.

- motivated_by:: [[branching#Merge-Back Is Policy-Gated]] {weight: primary, since: "2026-12-04"}
- motivated_by:: [[checkpoints#Preview Is A Dry Run]] {weight: secondary, note: "a dry run is true only for the state it ran on"}

"Preview equals apply if nothing was written in between" is not a review guarantee: the agent can commit to the child after the reviewer looked, or another merge can change what this one cascades. The digest covers effects by child id and content, never minted parent ids, so a parent write that changes no effect leaves the approval valid and a busy parent does not make every approval stale. Merge-back reads the child in one snapshot and names the transaction it read.

Rejected: binding the approval to the parent's last transaction (every unrelated write would void it) and freezing the child at the request (an agent could not go on working).

## The Policy Is The Parent's

D79 (accepted): `MergePolicy` is a value of the host or the MCP server, never an agent's argument. It bounds what applies without review: a scope, a size, how far the parent moved, and a number of corrections.

- motivated_by:: [[branching#Merge-Back Is Policy-Gated]] {weight: primary, since: "2026-12-04"}
- motivated_by:: [[constraints#Never Forget]] {weight: secondary, note: "explicit retractions of parent facts always go to a reviewer"}

A correction is an inherited statement the child retracted by supersede or cardinality whose replacement arrives in the same merge. `max_corrections` (default 0) lets a consolidation agent correct a bounded number of facts unreviewed; any other retraction of a parent statement always needs review. The report lists every review reason with a count (`Conflict`, `RetractsParent`, `LayersLost`, `OutOfScope`, `TooLarge`, `Stale` and others), so an agent can act on it: merge in parts, or rebase. Through MCP the conflict policy is always `KeepBoth`.

`max_behind` is a proxy for staleness. The store does not record what a fork read, so it cannot prove that a fork reasoned over facts the parent has since dropped, unless they are support links.

## A Merge Request Is Lineage

D80 (accepted): a merge-back that needs review is recorded in the parent as lineage (`sys:mergeRequested` with the digest, the child transaction, a note and the reasons), and a refusal as `sys:mergeDeclined` with its reason.

- motivated_by:: [[branching#Files Have An Identity And A Lineage]] {weight: primary, since: "2026-12-04"}
- motivated_by:: [[branching#Approval Is Bound To A Digest]] {weight: secondary}

A report is a return value, and the agent that got it is gone when the reviewer arrives. With the request in the parent, `forks()` lists the fork as `pending`, the reviewer applies with the request's digest, and a refusal reaches the agent through `fork_status`. Conflicts need no record of their own: with `KeepBoth` both values are live, so [[query#Conflict Inspection]] finds them at any time.

## Agents Address Branches By Label

D81 (accepted): every MCP memory tool takes `branch`, a fork label or UUID, and then runs on that fork in the server's fork directory. Forks made through MCP are limited in number, expire, and are reclaimed after a grace period.

- motivated_by:: [[api#MCP Tools]] {weight: primary, since: "2026-12-04", note: "the server opened one file and refused every path"}
- motivated_by:: [[branching#A Branch Is A Forked File]] {weight: secondary}

The first design gave an agent a `fork` tool and no way to read or write the fork. A label is 1–64 characters of `[A-Za-z0-9._-]`, unique among live forks; it goes into a file name and a tag name, so the character set is a security rule. An agent may discard its fork (most sandboxes end that way), which deletes nothing; the server deletes discarded and expired files after `--fork-grace`.

Rejected: a session-wide current branch (two identical calls would write to different memories) and one server per branch (an agent cannot start servers).

The Claude Code plugin is the client that picks the label: its hook adds `branch` to each call from the checked-out git branch, so the choice stays per call ([[plugins#Routing By Hook Per Call From The Git Branch]]).

## A Fork Can Start From A Checkpoint

D82 (accepted): `fork` with `at` clones the present and reverts the clone to the checkpoint in its first transaction, the fork's base `base_t`. Merge-back and rebase read the fork's work from the base, so the rewind is never merged.

- motivated_by:: [[checkpoints#Revert Retracts Then Restores]] {weight: primary, since: "2026-12-04"}
- motivated_by:: [[branching#Squash Keeps Inherited Ids And Maps New Ones]] {weight: secondary, note: "marks stay those of the present"}

"Go back to before the plan went wrong and try again" is the branch agents ask for most. The earlier advice, fork and then `revert_to` in the child, made the revert part of the child's change: its merge-back would have retracted everything the parent learned since the tag. What the parent learned after the checkpoint is, for such a fork, concurrent.

Lineage statements are bookkeeping for `revert_to`, so a revert in the parent never forgets its forks.

## Shared Content Arrives Once

D83 (accepted): a child-new statement whose content is live in the parent is not inserted; its id is mapped to the parent's statement, it is reported as `existing`, and it still gets a provenance row.

- motivated_by:: [[time-model#Operations#Assert]] {weight: primary, since: "2026-12-04", note: "assert is idempotent over content and overlapping valid time"}

Several agents sent to learn about one thing find the same facts. The parent holds each once and records every source that found it.

## Provenance Is Queryable

D84 (accepted): the metadata of each child transaction that contributed to a merge is kept as statements on a source transaction IRI, and the virtual predicate `tm:mergedFrom` relates a merged statement to it.

- motivated_by:: [[branching#Bookkeeping Stays Home]] {weight: primary, since: "2026-12-04"}
- motivated_by:: [[query#Views and Scans#Virtual Predicates]] {weight: secondary, note: "read from a table at no join cost, like tm:txAdded"}

Two text columns for author and reason dropped everything else an agent puts on a transaction (session, model, tool call), and a table no query language reads cannot be used in a trust rule. Evidence in [[query#Conflict Inspection]] and recall lists the source authors; otherwise every merged fact would seem written by whoever ran the merge. `View::merge_source` follows supersede and restore links, so correcting a merged fact keeps its origin. Subjects under `urn:tiramemsu:fork:` are engine-owned.

Rejected: a layer statement per merged statement (doubles the rows of every merge).

## One Merge-Back Can Be Undone

D85 (accepted): `undo_merge_back` is the inverse of one merge transaction: it retracts what that merge inserted, with dependents, and restores what it retracted, as revert restores.

- motivated_by:: [[branching#Merge-Back Tags The Parent First]] {weight: primary, since: "2026-12-04"}
- motivated_by:: [[constraints#Grounded Memory]] {weight: secondary, note: "later work built on the undone statements falls with them"}

With several agents merging into one parent, `revert_to` the tag before the second of five merges would undo the last three too. Undoing every merge of one fork removes that fork's contribution, which is the response to an agent that was wrong or was fed poisoned input. The id map stays, so undone statements are not merged again.

## Merge-Back Can Be Partial

D86 (accepted): a merge-back with a graph or predicate filter applies whole closures only and leaves the cursor, so a later merge-back applies the rest and skips what is mapped.

- motivated_by:: [[branching#Merge-Back Applies The Net Change]] {weight: primary, since: "2026-12-04"}

A reviewer can accept the plain facts and leave the corrections for a second look, and an agent can split a merge the policy calls too large.

## Rebase Strands Nothing

D87 (accepted): on rebase the label moves to the new fork, the id map carries earlier rebases forward, a fork with unmerged forks of its own is refused, and late writes to the old fork are reported as stranded.

- motivated_by:: [[branching#Rebase Re-Forks And Replays]] {weight: primary, since: "2026-12-04"}
- motivated_by:: [[branching#Rebase Renames What The Fork Created]] {weight: secondary}

The new fork is a clone of the parent, so it inherits nothing of the old fork's own: `rebase_map` gets a fork column and is composed at each rebase, and a grandchild that names the old fork as parent cannot follow (`ForkHasForks`). A pending merge request of the old fork is cleared.

## Authorship Survives Sync

D88 (proposed): a change set carries the metadata statements of the origin transactions behind its statements, with the foreign transaction as subject, and a sync preview lists apart the retractions of statements the receiver originated.

- motivated_by:: [[branching#Provenance Is Queryable]] {weight: primary, since: "2026-12-04"}
- motivated_by:: [[branching#Bookkeeping Stays Home]] {weight: secondary, note: "tags and lineage still stay home"}

A foreign transaction is only a value, so no second clock appears, and `tm:mergedFrom` reads the same after a sync as after a merge-back. A 2P-set spreads a retraction to every peer and cannot take it back, so one confused peer can erase a fleet's facts; `max_retracts_local` refuses such a merge before it is applied. A fork made at a checkpoint cannot become a peer, because it would export its rewind.

## Erasure Crosses Forks

D74 (accepted, 2026-12-11): a fork holds copies of its parent's keys, so `erase_subject` lists the live forks that still hold the key (`TxReport::forks_holding_key`), and merge-back reports the child's erasures and carries them over on request.

- motivated_by:: [[time-model#Erasure]] {weight: primary, since: "2026-12-03"}

Sealed values compare by stored ciphertext, so an erased copy and an intact copy of the same statement are equal content, not a conflict. Merge-back re-seals child values under the parent's key. A host that knows the fork directory (`tm erase --with-forks`) erases in every fork it can open and reports the rest. The report and `tm erase` are in [[crates/tiramemsu/src/fork.rs]] and [[crates/tiramemsu-cli/src/fork.rs]]; the command fails, naming them, when a fork that holds the key could not be erased. Merge-back decrypts a child-new sealed value with the child's key and seals it again under the parent's (`ReadStore::unseal`, `TxHandle::seal_for`), leaves out one the child already erased, and reports the subjects the child erased in `erased_in_child`; with `propagate_erasure` (`tm merge-back --propagate-erasure`, never through MCP) it destroys their keys in the parent too.
