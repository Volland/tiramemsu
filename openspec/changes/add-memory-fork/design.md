## Context

A tiramemsu memory is one SQLite or redb file with the same logical rows on both (`lat.md/backends.md#Same Logical Database`). Ids are `(origin << 48) | counter` and every file allocates only origin 0 (`lat.md/data-model.md#ObjectId#Origin Bits`). Checkpoints (`lat.md/checkpoints.md`) add tags, net diff and revert inside one file; D60 says a branch will be a forked file.

The `meta` table holds integer counters only (`crates/tm-core/src/storage/meta.rs`): `next_stmt`, `next_node`, `next_bnode`, `next_term`, `last_t`, `last_instant`, `multi_version`. redb has the same `meta` plus an `info` table holding `engine` and `layout`.

The MCP server opens one configured file and refuses every path argument (`lat.md/api.md#MCP Tools`). The SQLite host opens write transactions with `BEGIN IMMEDIATE` (`crates/tm-rusqlite/src/lib.rs`) and runs no WAL checkpoint of its own today.

This design was revised on 2026-12-04 after an architecture review for agent use (`lat.md/branching.md`, D81, D82). The first design gave an agent a `fork` tool and no way to read or write the fork it made; it also had a clone step that SQLite refuses. The revised decisions are marked *(revised)* and the new ones *(new)*.

## Goals / Non-Goals

**Goals:**
- A fork in milliseconds for large files where the file system can clone, and a correct full copy elsewhere.
- Every file knows who it is and where it came from, so merge-back can map ids without guessing.
- Lineage is history: forks show up in `asOf`, `diff` and audit.
- An agent can make a branch, work in it, and throw it away, through the same server and the same tools, without ever naming a path.
- Agent forks cannot fill the disk or stay forever.
- A branch can start from a checkpoint, and merging it back brings the branch's work, not the rewind.

**Non-Goals:**
- Merge (`add-memory-merge-back`, `add-memory-merge`), thin or in-file branches, partial forks.

## Decisions

### F1. Identity lives in a `lineage` table (D63) *(revised)*

One row per file role: `lineage(role TEXT PRIMARY KEY CHECK (role IN ('self', 'parent')), uuid TEXT NOT NULL, fork_t INTEGER, base_t INTEGER, hw_stmt INTEGER, hw_node INTEGER, hw_bnode INTEGER, created_instant INTEGER NOT NULL)`.

- `self`: the file's UUID (v4), created by the migration and rewritten once by `fork` in the clone.
- `parent`: present only in a fork. `fork_t` is the parent's `last_t` at the fork, and the `hw_*` columns are the parent's `next_*` counters minus one at that moment. `base_t` is the child transaction after which the fork's own work starts: `fork_t` for an ordinary fork, the revert transaction for a fork made at a checkpoint (F7).

On redb the same rows go into a `lineage` table keyed by role (layout 2). `convert` copies the rows unchanged, so a converted file keeps its identity.

*Alternatives:* UUID as two integer `meta` rows (no place for the parent record, and `meta` means counters); identity as a statement (a clone copies it verbatim, which is the problem being solved).

### F2. Fork lineage events are statements in the parent (D63)

After the clone is in place, the parent commits one ordinary transaction with engine-owned statements: `(tx:<t> sys:forkedTo <urn:tiramemsu:fork:UUID>)`, `(<fork> sys:forkLabel "label")`, `(<fork> sys:forkExpires dt)`, and for a fork made at a checkpoint `(<fork> sys:forkedAt tx:<r>)`. Later events add `(<fork> sys:mergedBack tx:<t>)` (written by merge-back) and `(<fork> sys:discarded true)`. A user write of these predicates fails with `ReservedNamespace`.

The fork IRI is an ordinary IRI, so these statements need no new id kind and are visible to SPARQL and Cypher. `forks()` is a read over them; `state` is derived: `discarded` if discarded, `expired` if past expiry, `merged` if merged back and no child transaction is newer than the last merge-back (known only with the child open), else `active`. `add-memory-merge-back` adds `pending` and `add-memory-rebase` adds `rebased`.

Lineage statements are bookkeeping in the sense of D57: `revert_to` neither retracts nor restores them, and `diff` leaves them out unless `include_bookkeeping` is set. Only the `sys:forkedTo` statement has a transaction as its subject; the others are about the fork IRI, so without this rule a revert of the parent to an earlier tag would retract the labels, expiries and discards recorded since, and the parent would forget its forks.

*Alternatives:* a mutable fork table in the parent (no history, no `asOf`).

### F3. Fork protocol (D64) *(revised)*

The first design took the writer lock and then checkpointed the WAL. SQLite refuses a checkpoint on a connection that has a transaction open (`SQLITE_LOCKED`), and a `TRUNCATE` checkpoint that meets a reader on an older snapshot stops early. Cloning the main file while frames remain in the `-wal` file would give a fork that silently misses the newest transactions. The protocol is therefore:

1. **Checkpoint, outside any transaction.** SQLite: `PRAGMA wal_checkpoint(TRUNCATE)`; if it reports busy, wait and retry within `ForkOptions.timeout`. redb: nothing.
2. **Take the writer lock.** SQLite: `BEGIN IMMEDIATE`. redb: begin a write transaction.
3. **Check that the file alone is the whole state.** SQLite: the `-wal` file is empty; if a commit slipped in between 1 and 2, release the lock and start again. While the lock is held with an empty WAL, no connection can add a frame and a checkpoint has nothing to move, so the main file does not change. redb: every commit so far is durable (commit a durable empty transaction first if the durability mode deferred any).
4. **Clone** the main file: `clonefile(2)` on macOS, `ioctl(FICLONE)` on Linux, else a full copy (`std::fs::copy`, then `fsync`). `copy: Clone` fails with `ForkFailed { reason: "clone unsupported" }` instead of falling back. The clone is written to a temporary name beside `dst`.
5. **Release the lock** (roll the empty transaction back).
6. Open the clone, write its `self` row with a fresh UUID and its `parent` row, apply the revert of F7 if asked, commit, close, rename to `dst`.
7. Commit the parent's lineage transaction.

A crash between 6 and 7 leaves a child the parent does not list; merge-back refuses it with `UnknownFork`, and `tm forks --orphans <dir>` reports it. A crash before the rename leaves only a temporary file, which the next fork into that directory removes. The first design could leave a file at `dst` that still had the parent's UUID.

The writer lock is held only for steps 2–5; full copies of large files hold it for the copy time, which `ForkInfo.copy_method` and the benchmark report. A redb clone is taken from an open database, so its first open may run redb's recovery; the benchmark measures that open on both backends, and the fork is reported as ready only after it.

### F4. Ahead and behind

The child's transaction numbers continue from `fork_t`, so its own transactions are those above `base_t`. With both files open, `ahead` counts the child's transactions above `base_t` and above the last merge-back cursor (0 until `add-memory-merge-back`), and `behind` counts the parent's transactions above `fork_t` that are not lineage transactions. Both are counts over the `tx` tables; no statement is read.

### F5. Agents work in branches through the server (D81) *(revised)*

The first design let an agent create a fork and then gave it no way in: the server opens one file and refuses paths. An agent would need a second server, started by someone else, for every branch.

- **Placement.** The MCP `fork` tool never takes a destination path. Forks go to `--fork-dir` (default: a `forks/` directory beside the database), named `<label>-<uuid8>.tm`.
- **Address.** Every memory tool gains an optional argument `branch`: a fork label or UUID. Without it the tool works on the configured database. With it the server opens that fork from the fork directory (and keeps it open) and runs the tool there. A branch is never a path: a value that is not the label or UUID of a live fork of the configured database is `UnknownFork`. The response echoes the branch next to the view, so an agent always sees which memory it read or wrote.
- **Labels.** A label is 1–64 characters of `[A-Za-z0-9._-]`, does not start with a dot, and is unique among the parent's forks that are neither discarded nor rebased (`InvalidArgument`, `LabelInUse`). The label goes into a file name and a tag name, so the character set is a security rule, not a style rule. The library accepts a fork without a label; MCP requires one.
- **Limits.** `--max-forks` (default 16) bounds the forks that are neither discarded nor merged; one more fails with `ForkLimit`. `--fork-ttl` (default 7 days) is the expiry of every fork made through MCP; an agent may ask for less, never for more.
- **Throwing a branch away.** `discard_fork` is an MCP tool: most sandboxes end this way, and an agent that cannot clean up runs into the limit. Through MCP it records `sys:discarded` and closes the file; it never deletes. The server deletes the files of discarded and expired forks after `--fork-grace` (default 24 hours), at start and before each `fork`, so a discard can still be undone by an operator within the grace period.
- **What stays with the operator.** Deleting a file at once, discarding a fork with unmerged work without the grace period, and forks outside the fork directory are CLI-only.

`fork`, `discard_fork` and writes to a branch are refused in read-only mode.

*Alternatives:* one server per branch (the agent cannot start servers); a session-wide "current branch" switch (two tool calls that look the same would write to different memories; an explicit argument per call is auditable and safe to run in parallel).

### F6. Erasure (D74, after `add-crypto-shredding`) *(revised)*

A fork copies `seal_key` rows, so destroying a key in the parent does not destroy the fork's copy. `erase_subject` returns `EraseReport.forks_holding_key`: the parent's forks that are not discarded and whose `sys:forkedTo` transaction is before the destroying transaction. The store cannot erase files it does not hold open, but a host that knows the fork directory can: `tm erase --with-forks <dir>` and the MCP server erase the subject in every listed fork they can open and report the forks they could not. Agent forks multiply quickly, so "the operator repeats the erasure by hand" does not scale.

### F7. A fork can start from a checkpoint (D82) *(new)*

"Go back to the point before the plan went wrong and try another way, while the main memory keeps running" is the most common branch an agent asks for. The first design said: fork, then `revert_to` the tag in the child. That works until the fork is merged back. The revert is then part of the child's change, so the merge-back would retract in the parent everything the parent learned since the tag.

`ForkOptions.at` names a tag or transaction `r ≤ fork_t`. The fork is cloned at the present as always, so its high-water marks are the present ones and the id invariant is untouched. Before the clone is renamed into place, its first transaction is `revert_to(r)`, and the parent record's `base_t` is that transaction. The fork then shows the parent as of `r`, and its own work starts at `base_t`.

Merge-back and rebase read the net change from `base_t` (`add-memory-merge-back` B1), so the rewind never travels. What the parent learned after `r` is, for this fork, what the parent wrote "concurrently": merge-back does not retract it, and a value that disagrees with it is a conflict.

*Alternative:* cloning an older state of the file. Neither backend keeps one; `asOf` is a view over the present file.

## Risks / Trade-offs

- [Full copy holds the writer lock] → measured in the benchmark; documented; `copy: Clone` lets callers refuse slow forks.
- [Forked files multiply disk use as they diverge] → `--max-forks`, a default expiry, pruning after a grace period, the `forks` listing and `discard_fork(delete_file)`.
- [A busy database never has an empty WAL at step 3] → bounded retries within `ForkOptions.timeout`, then `ForkFailed { reason: "busy" }`; the benchmark includes a fork under a write load.
- [The server holds several files open] → at most `--max-forks` plus one; idle forks are closed after a timeout and reopened on use.
- [Format bump] → older builds refuse migrated files, as with every bump; the migration writes one row.
- [Keys in forks] → reported by `erase_subject`; erased in the fork directory by the server and `tm erase --with-forks`.
- [A fork at a checkpoint pays for a revert] → it costs the events since the checkpoint, not the size of the file (D55), and it runs in the clone, outside the parent's writer lock.

## Migration Plan

SQLite: format N creates `lineage` with the `self` row. redb: layout 2 creates the `lineage` table with the `self` row and sets `info.layout = 2`. Both run on open, inside the open transaction, and touch no graph row.

## Open Questions

- Should the MCP server also offer a session default (`--branch <label>` at start) for hosts that give each sub-agent its own server process?
- Rebase (bringing the parent's newer state into a fork) is settled in `add-memory-rebase`: re-fork and replay, not an in-place pull.

Settled by the review: `discard_fork(delete_file)` refuses a fork with unmerged transactions unless `force` is set (`ForkHasUnmergedWork`); when the child cannot be opened to check, deletion also needs `force`.
