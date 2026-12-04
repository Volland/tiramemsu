# Memory rebase: move a fork onto its parent's present

Phase 2b′ of git-like memory, after `add-memory-merge-back`, whose replay it reuses. The decisions are D75–D77 and D87 in `lat.md/branching.md`. Raised in the review of the branch-and-merge design (2026-12-04): the design had no way for a long-running fork to catch up with its parent.

Revised the same day after an architecture review for agent use: the id map now reaches across several rebases, the branch label moves to the new fork, forks of the old fork and late writes to it are no longer lost silently, and an unresolved conflict stays a conflict at merge-back.

## Why

A fork that lives for days drifts. The parent keeps learning, and the fork keeps reasoning over a picture of the world that is getting older. Without rebase there are two bad options:

- **Merge back late.** Every disagreement surfaces at once, in the parent, as merge-back conflicts a reviewer must settle there. The agent that made the changes never saw the parent's newer facts while it worked.
- **Fork again by hand.** The agent loses its work, or copies it over statement by statement.

Rebase is the third option, as in git: replay the fork's work onto the parent's present state. Disagreements surface **in the branch**, where the agent or a reviewer can fix them with ordinary writes, and the later merge-back only has to deal with what changed after the rebase.

## What Changes

- **`Db::rebase(&old_fork, dst, opts)`**, called on the parent:
  1. forks the parent now (`add-memory-fork`), giving a new file with fresh high-water marks and the old fork's label;
  2. replays the old fork's net change since its fork (or since its last merge-back) into the new fork, with the rules of merge-back (`add-memory-merge-back` B1–B5): inherited ids by id, fork-new ids re-minted and mapped, net change only, late arrivals inserted and cascaded, derivations reused;
  3. records in the parent `(<new fork> sys:rebasedFrom <old fork>)`; the old fork is listed as `rebased` and can no longer be merged back (`ForkRebased`).
- **Conflicts land in the branch.** The parent's statements asserted after the old fork are the "concurrent" side. `on_conflict` works as in merge-back; the default `KeepBoth` leaves both values live **in the new fork**, so the agent or a reviewer resolves them there before merging back.
- **Preview.** `Db::preview_rebase(&old_fork)` replays into a temporary fork and discards it, reporting inserts, retractions, cascades, conflicts and failures. Nothing is written to the parent.
- **Id map.** The new fork keeps `rebase_map(fork, kind, old_id, new_id)` for the statements, nodes and blank nodes the old fork created, and carries the old fork's own map forward, so ids from every earlier rebase still resolve. `RebaseReport` returns it, and the new fork resolves an earlier fork's skolem IRIs through it with `View::resolve_rebased`. Ids the old fork inherited do not change.
- **The branch keeps its name.** The new fork takes the old fork's label, so an agent that addresses its branch by label reaches the new file.
- **Nothing is stranded silently.** Rebase fails with `ForkHasForks` while the old fork has unmerged forks of its own; transactions committed in the old fork after the rebase are reported as `stranded`; a pending merge request of the old fork is cleared.
- **Bookkeeping.** As with merge-back, tags and transaction metadata do not move. The new fork records `merge_source`-style provenance (old fork UUID, old transaction and instant, author, reason) for every replayed statement, so "who wrote this and when" survives the rebase. `RebaseReport.skipped_tags` lists the old fork's tags.
- **The old file stays.** Rebase writes nothing to the old fork. It is kept until discarded, so a bad rebase is undone by discarding the new fork and keeping the old one.
- **Surfaces.**
  - JSON bridge: read `previewRebase`; op `rebase` (outside a transaction, like `fork`).
  - Node and Python wrappers.
  - `tm rebase <parent> <fork> [--dry-run] [--prefer parent|child]`.
  - MCP `preview_rebase` and `rebase`, addressed by branch label: rebase writes only a new fork in the fork directory and lineage statements, never parent beliefs, so it needs the same permission as `fork`, not `--allow-merge`. Refused in read-only mode. A rebased fork does not count toward the fork limit and is pruned after the grace period.

## Capabilities

### New Capabilities

- `memory-rebase`: rebase by re-fork and replay, conflicts in the branch, preview, id map, lineage and refusal to merge back a rebased fork.

### Modified Capabilities

None. The `rebased` state and `ForkRebased` refusal are requirements of `memory-rebase`.

## Impact

- **`crates/tm-core`:** `src/merge_back.rs` split into a replay function `replay(source, base, target, opts)` used by merge-back (target = parent) and rebase (target = new fork); `src/storage/` (`rebase_map`); `src/error.rs` (`ForkRebased`, `ForkHasForks`).
- **`crates/tm-store`, `crates/tm-redb`:** `rebase_map` in the same format and layout as the merge-back tables; conversion copies it.
- **Facade (`crates/tiramemsu`):** `src/fork.rs` (`rebase`, `preview_rebase`, `View::resolve_rebased`).
- **CLI, MCP, bindings:** `tm rebase`; MCP tools; `bindings/json`, Node, Python.
- **Docs:** `lat.md/branching.md`, the site article `branches-and-merge.html`.

## Non-goals

- **Rebasing in place** (pulling the parent's changes into the existing fork file). See design R1.
- Rebasing onto anything but the fork's own parent, or onto an older parent state. To rebase onto a tag, fork at now and revert in the fork.
- Rebasing sync peers. They exchange changes with `add-memory-merge` instead.
- Interactive rebase (choosing, reordering or squashing individual child transactions). Rebase replays the net change, so there is nothing to reorder.
