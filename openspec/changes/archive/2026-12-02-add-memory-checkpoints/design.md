# Design: memory checkpoints

## Context

See proposal.md for the motivation. The relevant parts of the current state:

- **Transactions and events.** Every transaction is a row of `tx` with a gap-free `t`. The `event` view (`crates/tm-core/src/read.rs#events_since`, and `crates/tm-store/src/read.rs#events_since` for the storage trait) lists every assert and every retract with its `RetKind`.
- **Point-in-time views.** `asOf(t)` is exact for every `t`.
- **Immutable rows.** A stored row changes only once, when `t_ret` and `ret_kind` are set from NULL. SQLite triggers enforce this ([[storage#Invariant Triggers]]).
- **Transaction metadata.** It is written with `Tx::meta` on the current transaction. Its predicates are allowed only with a transaction subject (`vocab::SYS_TX_METADATA` in `crates/tm-core/src/engine/reserved.rs`).
- **Engine-owned predicates.** `sys:inGraph` and `sys:derivedFrom` are rejected for user writes and written only by the engine.
- **Idempotent assert.** Asserting content that is already live returns the live eid.
- **Bundle import as a model.** It already writes a set of statements references-first, remapping local ids to eids and restoring derived statements through `derive` (`crates/tm-core/src/engine/bundle.rs#import_bundle`).
- **Dry runs.** `Tx::speculate` and `dry_run` run a transaction without committing it and burn the ids they allocated.

## Goals / Non-Goals

**Goals:**

- Diff and revert built only from the event log and `asOf` scans: no new table, no format bump.
- One implementation over the SQL path and the storage-trait path, with equal results.
- Revert cost proportional to the size of the diff, not of the database.

**Non-Goals:**

- Partial revert by subject or graph.
- Branches inside a file.
- Undo by deleting rows.
- Tag syntax inside query languages.

## Decisions

### C1: A tag is an engine-owned statement on a transaction

`Tx::tag(name, at)` writes `(tx:<at> sys:tag "name")`, a statement whose subject is a transaction, in the current transaction.

- `sys:tag` joins the engine-owned list next to `sys:inGraph`: a user write is `ReservedNamespace`.
- Uniqueness among live tags is checked by the engine, not through `sys:unique`. A user-declared schema on a reserved predicate would be odd, and the check needs a specific error, `TagExists`.
- Untag retracts the statement.

**Alternatives rejected:**

- A `tag` table. It needs a format bump and gets no history: `asOf` could not answer "which tags existed then".
- Tags as transaction metadata on the tagging transaction only. That would not allow tagging an earlier transaction, which `tag_before` needs.

Edges:

- motivated_by:: [[time-model#Never Forget]]
- motivated_by:: [[time-model#Event Log]]

### C2: Diff is a set difference of two `asOf` scans, narrowed by the event log

The statements that can differ between `a < b` are exactly those with an event in `(a, b]`, so diff reads `events_since(a)` up to `b` and classifies each eid:

- asserted in range and live at `b` → `added`;
- live at `a` and retracted in range → `removed`;
- both asserted and retracted in range → transient.

Content comes from one lookup of the touched eids. Supersede pairs come from `sys:supersedes` statements asserted in range. Content mode groups both lists by `(s, p, o, valid_from, valid_to)` and cancels equal groups.

- **Cost:** proportional to the events after `a` (read through the `log_add` and `log_ret` indexes, then filtered to `b`), not to the database size. From a tag to `now`, that is exactly the change.
- **Order:** `a > b` swaps the inputs and the output lists.

**Alternatives rejected:**

- Comparing two full `asOf` scans. It costs O(database) on every call.
- A materialized diff table. It is derived state with invalidation and adds no information.

Edges:

- motivated_by:: [[time-model#Event Log]]

### C3: Revert is retract-then-restore in one transaction, never a row rewrite

`Tx::revert_to(r)` works as follows.

1. Compute the statement-mode diff from `r` to `now` (C2).
2. Retract every `added` statement that is still live, as `Explicit`, before anything is asserted, so unique and cardinality-one checks see the past values free.
   - Retracting a root cascades its dependents. They are part of `added` anyway, or they were live at `r` and are then restored.
3. Restore every `removed` statement, references first, as bundle import does:
   - a fresh eid, the original content and the original valid time;
   - subject and object references to other restored statements remapped through a map from old eid to new eid;
   - derived statements through `Tx::derive` with remapped supports;
   - graph memberships through `add_to_graph`.
4. Write `(new sys:restoredFrom old)` for each restored statement, and `(tx sys:revertedTo tx:<r>)` as metadata.
5. Leave `sys:tag` statements out of both lists, so a revert never moves tags.
6. If `tag_before` is set, write `(tx:<t-1> sys:tag name)`.

Commit-time checks (schema, Datalog and ELPI `error` constraints) run as for any transaction, so a failure rolls the whole revert back.

**The restored eid is new** because `t_ret` can be set only once. Bringing the old row back would violate [[time-model#Never Forget]] and the invariant triggers.

**Alternatives rejected:**

- Clearing `t_ret`. It breaks never-forget, and `asOf` of past transactions would change.
- Restoring without `restoredFrom` links. The audit question "where did this fact come from" would then need content matching across history.

Edges:

- motivated_by:: [[time-model#Never Forget]]
- motivated_by:: [[data-model#Fact Bundles]]

### C4: Erased content is skipped, not restored

When content has been erased (once `add-crypto-shredding` lands), a statement whose terms can no longer be decoded is skipped and listed in `RevertReport.erased`. Restored statements that reference it are skipped too, transitively, and also listed. Commit-time constraints decide whether the incomplete result is acceptable.

Until `add-crypto-shredding` lands, the list is always empty, and the requirement is checked by a test that uses a sealed-term stub behind a cfg.

Edges:

- motivated_by:: [[time-model#Erasure]]

### C4b: Bookkeeping is left alone (implementation finding)

Revert neither retracts nor restores bookkeeping:

- statements about transactions (tags, transaction metadata);
- `sys:restoredFrom` links;
- transitively, statements standing on those.

Tags must survive the revert they guard. Transaction metadata describes history, not belief. The property test with random reverts found that a user layer on a restored-from link could not otherwise be restored, because its base is never restored. Annotations of history therefore count as history. Diff leaves bookkeeping out by default.

### C5: Preview reuses speculation

`Db::preview_revert(r)` runs `revert_to` in a dry-run transaction (the speculation mechanism) with commit-time checks, and returns its report. A write or constraint failure is returned inside the preview instead of as an error. Ids are burned as in speculation.

Edges:

- motivated_by:: [[time-model#Speculative Transactions]]

### C6: Agents get checkpoint and diff by default, revert only by opt-in

- `checkpoint` is cheap and reversible, and `diff` is a read, so both are on by default.
- `revert` can retract a great deal at once, so the server lists it only under `--allow-revert`, as merging is an operator action in `add-memory-merge`.
- Read-only mode refuses both writes.

Edges:

- motivated_by:: [[api#MCP Tools]]

### C7: Branches are forked files, not heads

This change adds no head pointer. A later change will create a branch as a copy of the file under a new origin and merge it back with `add-memory-merge`. D18 stays in force.

Edges:

- motivated_by:: [[time-model#Speculative Transactions]]

## Constraints

- **Never Forget** ([[time-model#Never Forget]]): no row is deleted, and `t_ret` is set once. It binds C3 and C4.
- **Single writer:** a revert holds the write lock for its whole transaction. Large reverts are bounded by query budgets on the diff phase.
- **Backend parity** ([[backends#Same Logical Database]]): every result must be equal on SQLite and redb.

## Risks / Trade-offs

- **Large reverts write many rows.** Each restored statement adds a `restoredFrom` row. → Preview shows the counts first; budgets apply.
- **Restored statements need new embeddings.** → They are listed by `unembedded`, and hosts that embed on write must re-embed.
- **Saved answers and materialized beliefs may go stale.** → The existing event-driven invalidation sees the retracts and asserts like any transaction.
- **Content-mode equality ignores layers' eids.** → Documented: a content-equal state is the goal of revert, not eid equality.

## Migration Plan

None. The new predicates live in the reserved namespace, and older files open unchanged. Rolling back the feature leaves inert `sys:tag`, `sys:restoredFrom` and `sys:revertedTo` statements, which older readers show as ordinary metadata.
