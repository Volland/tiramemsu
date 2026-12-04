---
type: Decision
openspec: [memory-checkpoints]
---
# Checkpoints

Decisions D54–D60 of the OpenSpec change `add-memory-checkpoints` (2026-12-01): named moments, the net diff between two moments, and revert as a compensating transaction.

They are C1–C7 of the change's `design.md`. The behaviour is described in [[time-model#Checkpoints]]. The code is in `crates/tm-core/src/checkpoint.rs` (shared by both engines) and `crates/tiramemsu/src/checkpoint.rs` (the facade).

## A Tag Is A Statement On A Transaction

D54 (design C1): `Tx::tag(name, at)` writes the engine-owned statement `(tx:<at> sys:tag "name")`, so tags are history: `asOf(t)` shows the tags that existed then.

- motivated_by:: [[constraints#Never Forget]] {weight: primary, since: "2026-12-01"}
- motivated_by:: [[time-model#Event Log]] {weight: secondary}

Names are unique among live tags (`TagExists`), so a name can be reused after `untag`. A name may not read as a transaction number or `now`, which keeps references unambiguous. `sys:tag`, `sys:restoredFrom` and `sys:revertedTo` are engine-owned: a user write of any of them is `ReservedNamespace`.

Rejected:

- A `tag` table: it needs a format bump and has no history.
- A tag only as metadata of the tagging transaction: it could not name an earlier transaction, which `tag_before` needs.

## Diff Reads Only The Changed Rows

D55 (design C2): the net diff between `asOf(a)` and `asOf(b)` is read from `added_since(a)` and `retracted_since(a)` (the `log_add` and `log_ret` indexes), filtered to `b`, so it costs the events after `a` rather than the size of the database.

- motivated_by:: [[time-model#Event Log]] {weight: primary, since: "2026-12-01"}

A row asserted in the range and still live at `b` is added. A row live at `a` and retracted in the range is removed. A row both asserted and retracted in the range is transient. A reversed range swaps the lists.

Content mode cancels removed and added rows with equal `(s, p, o, valid)`. It compares statement references through the `sys:restoredFrom` chain, so a revert shows as no change.

Rejected:

- Comparing two full `asOf` scans: O(database) per call.
- A materialized diff table: derived state that adds no information.

## Revert Retracts Then Restores

D56 (design C3): `revert_to(r)` retracts what is live now but not at `r`, then re-asserts what was live at `r` but not now, each with a fresh eid, its original content and valid time, and a `sys:restoredFrom` link.

References among restored statements are remapped to their new eids.

- motivated_by:: [[constraints#Never Forget]] {weight: primary, since: "2026-12-01"}
- motivated_by:: [[data-model#Fact Bundles]] {weight: secondary, note: "references-first restore with an eid map"}

The original rows keep their `t_ret`, so `asOf` of every earlier transaction is unchanged. Retracting first lets unique and cardinality-one checks see the past values free.

Restoring in ascending eid order is references-first, because a statement is always younger than the statements it references. The reverting transaction records `(tx sys:revertedTo tx:<r>)`. Commit-time schema, Datalog and ELPI checks run on it like on any transaction.

Rejected:

- Clearing `t_ret`: it breaks never-forget and the invariant triggers.
- Restoring without links: the audit question "where did this fact come from" would then need content matching across history.

## Bookkeeping Is Left Alone

D57 (implementation finding, 2026-12-01): revert neither retracts nor restores bookkeeping. Bookkeeping is statements about transactions (tags, transaction metadata), `sys:restoredFrom` links, and, transitively, statements that stand on those.

- motivated_by:: [[checkpoints#A Tag Is A Statement On A Transaction]] {weight: primary, since: "2026-12-01"}

Tags must survive the revert they guard. Transaction metadata describes history, not belief.

The property test `revert_equals_the_past` found that a user layer on a restored-from link could otherwise not be restored, because its base is never restored. Annotations of history therefore count as history. Diff leaves bookkeeping out unless `include_bookkeeping` is set.

## Erased Content Stays Erased

D58 (design C4): a statement whose content was erased is not restored, and neither is anything that references it. Such statements are listed in `RevertReport.erased`, and commit-time constraints decide whether the incomplete result may commit.

- motivated_by:: [[time-model#Erasure]] {weight: primary, since: "2026-12-01"}

Until `add-crypto-shredding` lands nothing can be erased, so the list is always empty, and the code marks its `implements` edge for this requirement `{confidence: partial}`.

## Preview Is A Dry Run

D59 (design C5): `Db::preview_revert` runs the revert in a dry-run transaction with every check of a real one. A write or constraint failure is the preview's `failure`, not an error, and allocated ids are burned.

- motivated_by:: [[time-model#Speculative Transactions]] {weight: primary, since: "2026-12-01"}

## Agents Revert Only By Opt-In

D60 (design C6, C7): the MCP tools `checkpoint` and `diff` are on by default; `revert` is listed only under `--allow-revert`. A branch will be a forked file, not a head in one file; [[branching]] describes forks, merge-back and sync.

- motivated_by:: [[api#MCP Tools]] {weight: primary, since: "2026-12-01"}
- motivated_by:: [[time-model#Speculative Transactions]] {weight: secondary, note: "D18: no persistent branches inside a file"}

D18 (no persistent branches inside a file) stays. A checkpoint is cheap and reversible, and a diff only reads, but a revert can retract a great deal at once. The flag also gives `revert` the MCP `destructiveHint`, and read-only mode refuses it even with the flag.
