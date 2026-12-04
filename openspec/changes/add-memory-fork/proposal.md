# Memory fork: copy-on-write branches with lineage

Phase 2a of git-like memory, after `add-memory-checkpoints` (released in 0.13.0). It is followed by `add-memory-merge-back` (2b), `add-memory-rebase` and the sync rewrite of `add-memory-merge` (2c). The decisions are D61–D64, D74, D81 and D82 in `lat.md/branching.md`.

Revised on 2026-12-04 after an architecture review for agent use. The review kept the forked-file design and changed four things: the clone step now works on a live SQLite file, a branch can start from a checkpoint without poisoning its merge-back, an agent can work in its branch through the MCP server, and agent forks are bounded and reclaimed.

## Why

Agents need a sandbox: try a plan, an import or a risky reasoning run against a full copy of memory, then keep the result or throw it away. Checkpoints give "go back"; they do not give "try this beside the original while the original keeps working".

The market research of 2026-12-01 shows that fork is what ships: LangGraph forks from any checkpoint, E2B forks sandboxes, Neon sells branches as agent checkpoints, and AWS Aurora PostgreSQL added branching on 2026-12-02. None of these memory or database products merge a branch back; that is `add-memory-merge-back`.

A tiramemsu memory is one file (SQLite or redb), so a branch is a second file (D61). D18 stays: there are no heads inside one file.

Two things are missing for a safe fork:

- **Identity.** Today a copied file is indistinguishable from its source. Two copies allocate the same next ids for different statements, so any later merge sees false conflicts.
- **Lineage.** Nothing records which files were forked from which, when, or what became of them.

Three more are missing for a fork an agent can use:

- **A way in.** The MCP server opens one file and refuses paths, so an agent that forks cannot read or write its fork.
- **A start in the past.** "Go back to before the plan went wrong and try again" is the branch agents ask for most, and LangGraph's fork-from-checkpoint is the model they know.
- **An end.** Most sandboxes are thrown away. Without limits, expiry and clean-up, a looping agent fills the disk.

## What Changes

- **File identity and lineage (storage format bump, the next free number; redb layout 2).** A `lineage` table holds the file's own UUID (created by the migration), and, in a fork, the parent's UUID, the parent transaction it was forked at, the base transaction after which the fork's own work starts, and the high-water marks of the `STMT`, `NODE` and `BNODE` counters at the fork. No graph row is read or written by the migration.
- **`Db::fork(dst, ForkOptions)`.** Checkpoints the WAL, takes the writer lock, checks that the file alone holds the whole committed state, clones it with `clonefile` or `FICLONE` (falling back to a full copy), gives the clone a fresh UUID and its fork record under a temporary name, renames it into place, then commits in the parent the engine-owned statement `(tx sys:forkedTo <urn:tiramemsu:fork:UUID>)` with label and expiry. Returns a `ForkInfo` with the path, UUID, fork transaction and copy method.
  - Options: `label`, `expires` (an instant or a duration), `copy: Auto | Clone | Full`, `at` (a tag or transaction), `timeout`.
  - The fork opens like any file, on the same backend as its parent.
- **Fork at a checkpoint (D82).** With `at`, the fork is cloned at the present and reverted to the checkpoint in its first transaction, which becomes its base. Merge-back and rebase read the fork's work from the base, so the rewind is never merged.
- **Labels.** 1–64 characters of `[A-Za-z0-9._-]`, unique among the parent's live forks; a label is the name an agent uses for its branch.
- **Fork listing.** `Db::forks()` lists the parent's forks from lineage statements, with label, path hint, fork transaction, checkpoint, expiry and state (`active`, `expired`, `merged`, `discarded`). Given an open child, `Db::fork_status(child)` adds `ahead` (child transactions since the base or last merge-back) and `behind` (parent transactions since the fork).
- **Discard.** `Db::discard_fork(uuid, opts)` records `sys:discarded` in the parent and optionally deletes the file; deleting a fork with unmerged work needs `force`. Expiry is advisory in the library: an expired fork is listed as such and its merge-back needs `allow_expired`.
- **Lineage is bookkeeping.** `revert_to` in the parent leaves lineage statements alone, so a revert never forgets a fork.
- **Identity checks.** Opening two files with the same UUID for merge-back, rebase or sync fails with `SameIdentity`, which turns an unmanaged `cp` into a clear error. `Db::identity()` returns the UUID and the fork record.
- **Erasure (when `add-crypto-shredding` is present).** `erase_subject` reports the live forks of this file that were forked before the subject's key was destroyed; `tm erase --with-forks` and the MCP server erase in every fork of the fork directory they can open.
- **Surfaces.**
  - JSON bridge: reads `identity`, `forks`, `forkStatus`; ops `fork`, `discardFork` (run outside a transaction, like `compact`).
  - Node and Python wrappers.
  - `tm fork <db> <dst> [--label] [--expires] [--at]`, `tm forks <db> [--orphans <dir>]`, `tm discard-fork [--delete] [--force]`, `tm prune-forks <db> <dir>`.
  - MCP (D81): `fork` (requires a label; the file is placed in `--fork-dir`, never at a caller-chosen path), `forks` (read), `discard_fork` (records the discard, deletes nothing); every memory tool takes `branch`, a label or UUID, and then runs on that fork; `--max-forks` (16), `--fork-ttl` (7 days) and `--fork-grace` (24 hours) bound and reclaim agent forks.
- **Not breaking** for files that never fork, apart from the format bump: older builds refuse migrated files with `FormatVersion`. MCP tools without `branch` behave as before.

## Capabilities

### New Capabilities

- `memory-fork`: file identity, lineage, copy-on-write fork, fork at a checkpoint, labels, fork listing and status, discard and expiry, identity checks, branch addressing and fork limits for agents.

### Modified Capabilities

- `mcp-memory-adapter`: "Explicit local configuration" lets the adapter open forks of its configured database in its fork directory, selected by `branch` and never by path.

The lineage table and its migration are requirements of `memory-fork`, so the format-1 schema requirement of `storage-format` stays as it is, as it did for formats 2–5.

## Impact

- **`crates/tm-core`:** `src/storage/` (migration creating `lineage` with the file's UUID row), `src/vocab.rs` and `src/engine/reserved.rs` (engine-owned `sys:forkedTo`, `sys:forkLabel`, `sys:forkExpires`, `sys:forkedAt`, `sys:mergedBack`, `sys:discarded`), `src/checkpoint.rs` (lineage statements as bookkeeping), `src/error.rs` (`SameIdentity`, `ForkFailed`, `UnknownFork`, `LabelInUse`, `ForkHasUnmergedWork`).
- **`crates/tm-rusqlite`:** a WAL checkpoint and a WAL-empty check for the fork protocol.
- **`crates/tm-redb`:** layout 2 with a `lineage` table; layout-1 files migrate on open.
- **`crates/tm-store`:** lineage reads and the fork record write on the backend-neutral handle; `copy.rs` (conversion keeps the UUID and the fork record).
- **Facade (`crates/tiramemsu`):** new `src/fork.rs` (`Db::fork`, `forks`, `fork_status`, `discard_fork`, `identity`), platform clone with full-copy fallback.
- **CLI, MCP, bindings:** `crates/tiramemsu-cli`; `crates/tiramemsu-mcp` (`--fork-dir`, `--max-forks`, `--fork-ttl`, `--fork-grace`, tools `fork`, `forks`, `discard_fork`, the `branch` argument and a set of open forks, `ForkLimit`); `bindings/json`, Node, Python.
- **Docs:** `lat.md/branching.md`, `lat.md/storage.md#Format Versioning` and `#redb Layout`, `lat.md/time-model.md#Checkpoints` (forks beside checkpoints), `lat.md/api.md`.

## Non-goals

- Merging back (`add-memory-merge-back`), rebase (`add-memory-rebase`) and peer sync (`add-memory-merge`).
- Thin branches (a parent view plus a delta file) and branches inside one file (D18).
- Partial forks (a subset of graphs or a neighbourhood): they need an id map from parent to child and come after merge-back.
- Adopting an unmanaged copy as a fork.
- Cloning an older state of the file. A fork at a checkpoint is a clone of the present that reverts itself.
- Multi-user authorization: every agent on one MCP server can use every branch of that server.
- Forks on the WebAssembly host (no file cloning there).
