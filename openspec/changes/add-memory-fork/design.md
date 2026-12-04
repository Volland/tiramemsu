## Context

A tiramemsu memory is one SQLite or redb file with the same logical rows on both (`lat.md/backends.md#Same Logical Database`). Ids are `(origin << 48) | counter` and every file allocates only origin 0 (`lat.md/data-model.md#ObjectId#Origin Bits`). Checkpoints (`lat.md/checkpoints.md`) add tags, net diff and revert inside one file; D60 says a branch will be a forked file.

The `meta` table holds integer counters only (`crates/tm-core/src/storage/meta.rs`): `next_stmt`, `next_node`, `next_bnode`, `next_term`, `last_t`, `last_instant`, `multi_version`. redb has the same `meta` plus an `info` table holding `engine` and `layout`.

## Goals / Non-Goals

**Goals:**
- A fork in milliseconds for large files where the file system can clone, and a correct full copy elsewhere.
- Every file knows who it is and where it came from, so merge-back can map ids without guessing.
- Lineage is history: forks show up in `asOf`, `diff` and audit.

**Non-Goals:**
- Merge (`add-memory-merge-back`, `add-memory-merge`), thin or in-file branches, partial forks.

## Decisions

### F1. Identity lives in a `lineage` table (D63)

One row per file role: `lineage(role TEXT PRIMARY KEY CHECK (role IN ('self', 'parent')), uuid TEXT NOT NULL, fork_t INTEGER, hw_stmt INTEGER, hw_node INTEGER, hw_bnode INTEGER, created_instant INTEGER NOT NULL)`.

- `self`: the file's UUID (v4), created by the migration and rewritten once by `fork` in the clone.
- `parent`: present only in a fork. `fork_t` is the parent's `last_t` at the fork, and the `hw_*` columns are the parent's `next_*` counters minus one at that moment.

On redb the same rows go into a `lineage` table keyed by role (layout 2). `convert` copies the rows unchanged, so a converted file keeps its identity.

*Alternatives:* UUID as two integer `meta` rows (no place for the parent record, and `meta` means counters); identity as a statement (a clone copies it verbatim, which is the problem being solved).

### F2. Fork lineage events are statements in the parent (D63)

After the clone is in place, the parent commits one ordinary transaction with engine-owned statements: `(tx:<t> sys:forkedTo <urn:tiramemsu:fork:UUID>)`, `(<fork> sys:forkLabel "label")`, `(<fork> sys:forkExpires dt)`. Later events add `(<fork> sys:mergedBack tx:<t>)` (written by merge-back) and `(<fork> sys:discarded true)`. A user write of these predicates fails with `ReservedNamespace`.

The fork IRI is an ordinary IRI, so these statements need no new id kind and are visible to SPARQL and Cypher. `forks()` is a read over them; `state` is derived: `discarded` if discarded, `expired` if past expiry, `merged` if merged back and no child transaction is newer than the last merge-back (known only with the child open), else `active`.

*Alternatives:* a mutable fork table in the parent (no history, no `asOf`).

### F3. Fork protocol (D64)

1. Take the writer lock (no transaction may commit during steps 2–3).
2. Make the file durable: SQLite `PRAGMA wal_checkpoint(TRUNCATE)`; redb `Db::sync`.
3. Clone: `clonefile(2)` on macOS, `ioctl(FICLONE)` on Linux, else a full copy (`std::fs::copy`, then `fsync`). `copy: Clone` fails with `ForkFailed { reason: "clone unsupported" }` instead of falling back.
4. Open the clone, write its `self` row with a fresh UUID and its `parent` row, commit, close.
5. Release the lock, then commit the parent's lineage transaction.

A crash between 4 and 5 leaves a child the parent does not list; merge-back refuses it with `UnknownFork`, and `tm forks --orphans <dir>` reports it. A crash before 4 leaves a file with the parent's UUID, which every merge refuses with `SameIdentity`.

The clone holds the writer lock only for durability plus the clone itself; full copies of large files hold it for the copy time, which `ForkInfo.copy_method` and the benchmark report.

### F4. Ahead and behind

The child's transaction numbers continue from `fork_t`, so its own transactions are those above `fork_t`. With both files open, `ahead` counts the child's transactions above `fork_t` and above the last merge-back cursor (0 until `add-memory-merge-back`), and `behind` counts the parent's transactions above `fork_t` that are not lineage transactions. Both are counts over the `tx` tables; no statement is read.

### F5. MCP placement

The MCP `fork` tool never takes a destination path. Forks go to `--fork-dir` (default: a `forks/` directory beside the database), named `<label>-<uuid8>.tm`. The tool is refused in read-only mode. Discard and delete are CLI-only.

### F6. Erasure (D74, after `add-crypto-shredding`)

A fork copies `seal_key` rows, so destroying a key in the parent does not destroy the fork's copy. `erase_subject` returns `EraseReport.forks_holding_key`: the parent's forks that are not discarded and whose `sys:forkedTo` transaction is before the destroying transaction. The store cannot erase files it does not hold open; the operator erases in each fork or discards it.

## Risks / Trade-offs

- [Full copy holds the writer lock] → measured in the benchmark; documented; `copy: Clone` lets callers refuse slow forks.
- [Forked files multiply disk use as they diverge] → expiry, `forks` listing and `discard_fork(delete_file)`.
- [Format bump] → older builds refuse migrated files, as with every bump; the migration writes one row.
- [Keys in forks] → reported by `erase_subject`; the docs state that erasure must be repeated in forks.

## Migration Plan

SQLite: format N creates `lineage` with the `self` row. redb: layout 2 creates the `lineage` table with the `self` row and sets `info.layout = 2`. Both run on open, inside the open transaction, and touch no graph row.

## Open Questions

- Should `discard_fork(delete_file)` refuse a fork that has unmerged transactions unless `force` is set?
- Should a child be able to pull the parent's newer transactions (rebase) before merge-back, or is "fork again" enough until sync exists?
