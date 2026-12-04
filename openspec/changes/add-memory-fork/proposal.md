# Memory fork: copy-on-write branches with lineage

Phase 2a of git-like memory, after `add-memory-checkpoints` (released in 0.13.0). It is followed by `add-memory-merge-back` (2b) and the sync rewrite of `add-memory-merge` (2c). The decisions are D61–D64 and D74 in `lat.md/branching.md`.

## Why

Agents need a sandbox: try a plan, an import or a risky reasoning run against a full copy of memory, then keep the result or throw it away. Checkpoints give "go back"; they do not give "try this beside the original while the original keeps working".

The market research of 2026-12-01 shows that fork is what ships: LangGraph forks from any checkpoint, E2B forks sandboxes, Neon sells branches as agent checkpoints, and AWS Aurora PostgreSQL added branching on 2026-12-02. None of these memory or database products merge a branch back; that is `add-memory-merge-back`.

A tiramemsu memory is one file (SQLite or redb), so a branch is a second file (D61). D18 stays: there are no heads inside one file.

Two things are missing for a safe fork:

- **Identity.** Today a copied file is indistinguishable from its source. Two copies allocate the same next ids for different statements, so any later merge sees false conflicts.
- **Lineage.** Nothing records which files were forked from which, when, or what became of them.

## What Changes

- **File identity and lineage (storage format bump, the next free number; redb layout 2).** A `lineage` table holds the file's own UUID (created by the migration), and, in a fork, the parent's UUID, the parent transaction it was forked at, and the high-water marks of the `STMT`, `NODE` and `BNODE` counters at the fork. No graph row is read or written by the migration.
- **`Db::fork(dst, ForkOptions)`.** Takes the writer lock, makes the file durable (SQLite WAL checkpoint `TRUNCATE`; redb sync), clones it with `clonefile` or `FICLONE`, falls back to a full copy, gives the clone a fresh UUID and its fork record, then commits in the parent the engine-owned statement `(tx sys:forkedTo <urn:tiramemsu:fork:UUID>)` with label and expiry. Returns a `ForkInfo` with the path, UUID, fork transaction and copy method.
  - Options: `label`, `expires` (an instant or a duration), `copy: Auto | Clone | Full`.
  - The fork opens like any file, on the same backend as its parent.
- **Fork listing.** `Db::forks()` lists the parent's forks from lineage statements, with label, path hint, fork transaction, expiry and state (`active`, `expired`, `merged`, `discarded`). Given an open child, `Db::fork_status(child)` adds `ahead` (child transactions since the fork or last merge-back) and `behind` (parent transactions since the fork).
- **Discard.** `Db::discard_fork(uuid, delete_file)` records `sys:discarded` in the parent and optionally deletes the file. Expiry is advisory: an expired fork is listed as such and its merge-back needs `allow_expired`.
- **Identity checks.** Opening two files with the same UUID for merge-back or sync fails with `SameIdentity`, which turns an unmanaged `cp` into a clear error. `Db::identity()` returns the UUID and the fork record.
- **Erasure (when `add-crypto-shredding` is present).** `erase_subject` reports the live forks of this file that were forked before the subject's key was destroyed, so the operator can erase or discard them.
- **Surfaces.**
  - JSON bridge: reads `identity`, `forks`, `forkStatus`; ops `fork`, `discardFork` (run outside a transaction, like `compact`).
  - Node and Python wrappers.
  - `tm fork <db> <dst> [--label] [--expires]`, `tm forks <db>`, `tm discard-fork`.
  - MCP: `fork` (write; refused in read-only mode; the destination is placed in the server's fork directory, never a caller-chosen path) and `forks` (read).
- **Not breaking** for files that never fork, apart from the format bump: older builds refuse migrated files with `FormatVersion`.

## Capabilities

### New Capabilities

- `memory-fork`: file identity, lineage, copy-on-write fork, fork listing and status, discard and expiry, identity checks.

### Modified Capabilities

None. The lineage table and its migration are requirements of `memory-fork`, so the format-1 schema requirement of `storage-format` stays as it is, as it did for formats 2–5.

## Impact

- **`crates/tm-core`:** `src/storage/` (migration creating `lineage` with the file's UUID row), `src/vocab.rs` and `src/engine/reserved.rs` (engine-owned `sys:forkedTo`, `sys:forkLabel`, `sys:forkExpires`, `sys:mergedBack`, `sys:discarded`), `src/error.rs` (`SameIdentity`, `ForkFailed`).
- **`crates/tm-redb`:** layout 2 with a `lineage` table; layout-1 files migrate on open.
- **`crates/tm-store`:** lineage reads and the fork record write on the backend-neutral handle; `copy.rs` (conversion keeps the UUID and the fork record).
- **Facade (`crates/tiramemsu`):** new `src/fork.rs` (`Db::fork`, `forks`, `fork_status`, `discard_fork`, `identity`), platform clone with full-copy fallback.
- **CLI, MCP, bindings:** `crates/tiramemsu-cli`, `crates/tiramemsu-mcp` (`--fork-dir`, tools `fork` and `forks`), `bindings/json`, Node, Python.
- **Docs:** `lat.md/branching.md`, `lat.md/storage.md#Format Versioning` and `#redb Layout`, `lat.md/time-model.md#Checkpoints` (forks beside checkpoints), `lat.md/api.md`.

## Non-goals

- Merging back (`add-memory-merge-back`) and peer sync (`add-memory-merge`).
- Thin branches (a parent view plus a delta file) and branches inside one file (D18).
- Partial forks (a subset of graphs or a neighbourhood): they need an id map from parent to child and come after merge-back.
- Adopting an unmanaged copy as a fork.
- Forking the past: a fork starts from the parent's last transaction. Forking at a tag is `fork` followed by `revert_to` in the child.
- Forks on the WebAssembly host (no file cloning there).
