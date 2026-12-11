# memory-fork Specification

## Purpose

Gives every memory file an identity and makes copy-on-write forks of it: a fork is a full database with its own UUID and a parent record, optionally started from a checkpoint, listed by its parent through lineage statements with label, expiry and state, and discarded when it is no longer needed.

## Requirements

### Requirement: Every file has an identity
Files of the fork storage format SHALL hold a `lineage` table with a `self` row carrying the file's UUID, created by the migration that introduces the format and never changed afterwards except once, by `fork`, in the new copy. The migration SHALL read and write no graph row. `Db::identity()` SHALL return the UUID and, in a fork, the parent record. Both backends SHALL hold the same rows, and conversion between backends SHALL keep them.

#### Scenario: Migration creates an identity
- **WHEN** a file of the previous format is opened by a build with the fork format
- **THEN** it has a `self` lineage row with a fresh UUID, and its `triple`, `term` and `tx` rows are unchanged

#### Scenario: Conversion keeps identity
- **WHEN** a forked SQLite file is converted to redb
- **THEN** the redb file has the same `self` UUID and the same parent record

### Requirement: Fork creates a copy with a new identity
`Db::fork(dst, opts)` SHALL produce a file at `dst` holding exactly the parent's committed state at its last transaction, with a fresh `self` UUID and a `parent` row recording the parent's UUID, that transaction as `fork_t`, the base transaction `base_t`, and the highest allocated `STMT`, `NODE` and `BNODE` counters. The copy SHALL hold every earlier commit and no later one. A file SHALL appear at `dst` only with its new identity.

#### Scenario: Fork holds the parent's state
- **WHEN** a parent with last transaction 40 is forked
- **THEN** the fork's view at its transaction 40 equals the parent's, and its parent record has `fork_t = 40` and `base_t = 40`

#### Scenario: Fork and parent diverge independently
- **WHEN** the parent and the fork each commit a transaction after the fork
- **THEN** neither sees the other's statements

#### Scenario: Fork under a write load
- **WHEN** a parent on SQLite is forked while another connection commits transactions and a third holds a read snapshot
- **THEN** the fork either fails with `ForkFailed` leaving no file, or holds every transaction up to its `fork_t` and none after

#### Scenario: Interrupted fork leaves no impostor
- **WHEN** a fork is interrupted before the copy has its new identity
- **THEN** no file exists at `dst`

### Requirement: Fork clones where it can
`copy: Auto` SHALL clone the file where the file system supports it and fall back to a full copy; `copy: Clone` SHALL fail with `ForkFailed` instead of copying, leaving no file at `dst` and no record in the parent.

#### Scenario: Clone refused where unsupported
- **WHEN** `fork` runs with `copy: Clone` on a file system without cloning
- **THEN** it fails with `ForkFailed`, no file exists at `dst`, and the parent records nothing

### Requirement: A fork can start from a checkpoint
With `ForkOptions.at` naming a tag or transaction `r` at or before the parent's last transaction, the fork SHALL show the parent's state as of `r`: its first transaction SHALL revert the clone to `r`, and `base_t` SHALL be that transaction. Its high-water marks SHALL be the parent's at the fork, not at `r`. The fork's own work, as read by `fork_status`, merge-back and rebase, SHALL be the transactions after `base_t`.

#### Scenario: Branch from a tag
- **WHEN** the parent tagged `before-plan` at transaction 20, asserted `(v:bob v:likes v:coffee)` at 30, and is forked at 40 with `at: before-plan`
- **THEN** the fork's now view equals the parent's view as of 20 and does not hold Bob's statement

#### Scenario: The rewind is not the fork's work
- **WHEN** that fork commits one transaction of its own
- **THEN** `fork_status` reports `ahead = 1`

### Requirement: The parent records forks as history
After a successful fork the parent SHALL commit a transaction with the engine-owned statements `(tx sys:forkedTo <urn:tiramemsu:fork:UUID>)` and, when given, the fork's label (`sys:forkLabel`), expiry (`sys:forkExpires`) and checkpoint (`sys:forkedAt`). Discarding SHALL add `sys:discarded`. A user write of any lineage predicate SHALL fail with `ReservedNamespace`. Lineage statements SHALL be bookkeeping: `revert_to` SHALL neither retract nor restore them.

#### Scenario: Fork visible in history
- **WHEN** a fork labelled `plan-a` is created in the parent's transaction 41
- **THEN** a SPARQL query for `?t sys:forkedTo ?f` returns it, and the view as of transaction 40 does not

#### Scenario: Users cannot forge lineage
- **WHEN** a transaction asserts `(tx:5 sys:forkedTo <urn:tiramemsu:fork:x>)`
- **THEN** it fails with `ReservedNamespace` and nothing is written

#### Scenario: Revert does not forget forks
- **WHEN** the parent is reverted to a tag older than a fork's creation
- **THEN** `forks()` still lists the fork with its label and state

### Requirement: Fork labels are safe names
A label SHALL be 1 to 64 characters of letters, digits, `.`, `_` and `-`, SHALL NOT start with a dot, and SHALL be unique among the parent's forks that are neither discarded nor rebased. Another label SHALL fail with `InvalidArgument`, and a label in use with `LabelInUse`, writing nothing and creating no file.

#### Scenario: Path in a label
- **WHEN** `fork` is called with the label `../../etc/x`
- **THEN** it fails with `InvalidArgument` and no file is created

#### Scenario: Label reused after discard
- **WHEN** a fork labelled `plan-a` is discarded and a new fork is labelled `plan-a`
- **THEN** the second fork is created, and `forks()` lists both with different UUIDs

### Requirement: Forks are listed with their state
`Db::forks()` SHALL list the parent's forks with UUID, label, fork transaction, checkpoint if any, expiry and state: `discarded` if discarded, else `expired` if past expiry, else `merged` if merged back with no newer child transaction known, else `active`. `Db::fork_status(child)` SHALL report `ahead` (child transactions after the base transaction and after the last merge-back) and `behind` (parent transactions after the fork, excluding lineage transactions).

#### Scenario: Ahead and behind
- **WHEN** after a fork at 40 the child commits 3 transactions and the parent 2
- **THEN** `fork_status` reports `ahead = 3` and `behind = 2`

#### Scenario: Expired fork
- **WHEN** a fork's expiry has passed and it was never discarded
- **THEN** `forks()` lists it as `expired`

### Requirement: Discard protects unmerged work
`Db::discard_fork(uuid, opts)` SHALL record `sys:discarded` in the parent. With `delete_file` it SHALL also delete the file, and SHALL fail with `ForkHasUnmergedWork`, writing nothing, when the fork has transactions that were not merged back or cannot be opened to check, unless `force` is set.

#### Scenario: Unmerged work is kept
- **WHEN** a fork with `ahead = 2` is discarded with `delete_file` and without `force`
- **THEN** the call fails with `ForkHasUnmergedWork`, the file exists, and the fork is still `active`

### Requirement: Same identity is refused
Any operation that combines two files (merge-back, rebase, sync) SHALL fail with `SameIdentity` naming the UUID when both files have the same `self` UUID, and SHALL write nothing.

#### Scenario: Plain file copy
- **WHEN** a file is copied with `cp` and the copy is offered for merge-back into the original
- **THEN** the operation fails with `SameIdentity`

### Requirement: Agents fork only into the fork directory
The MCP `fork` tool SHALL create forks only inside the server's fork directory, with a generated file name, SHALL require a label, and SHALL be refused in read-only mode. The MCP `forks` tool SHALL be a read.

#### Scenario: Read-only server
- **WHEN** the MCP server runs with `--read-only` and an agent calls `fork`
- **THEN** the call is refused and no file is created

### Requirement: Agents work in a branch through the server
Every MCP memory tool SHALL accept an optional argument `branch`, a fork label or UUID, and SHALL then run on that fork, opened by the server from its fork directory; without it the tool SHALL run on the configured database. A value that does not name a live fork of the configured database SHALL fail with `UnknownFork`, and a path SHALL never be accepted. Every response SHALL name the branch it ran on. Write tools on a branch SHALL be refused in read-only mode.

#### Scenario: Write in the branch, not in the parent
- **WHEN** an agent forks `plan-a` and calls `assert` with `branch: "plan-a"`
- **THEN** the statement is live in the fork, absent from the configured database, and the response names `plan-a`

#### Scenario: Two branches side by side
- **WHEN** an agent queries the same pattern with `branch: "plan-a"` and with `branch: "plan-b"`
- **THEN** each response holds only its fork's statements

#### Scenario: Branch is not a path
- **WHEN** a tool is called with `branch: "/tmp/other.tm"`
- **THEN** the call fails with `UnknownFork` and no file is opened

### Requirement: Agent forks are bounded and reclaimed
The MCP server SHALL refuse a fork with `ForkLimit` when the forks that are neither discarded nor merged number `--max-forks` (default 16). Every fork made through MCP SHALL expire after `--fork-ttl` (default 7 days) or sooner if the agent asks. The MCP tool `discard_fork` SHALL record the discard and close the file without deleting it. The server SHALL delete the files of forks that have been discarded or expired for longer than `--fork-grace` (default 24 hours), and no other file.

#### Scenario: Limit reached
- **WHEN** 16 forks are active and an agent calls `fork`
- **THEN** the call fails with `ForkLimit` and no file is created

#### Scenario: Agent throws a sandbox away
- **WHEN** an agent calls `discard_fork` for its fork
- **THEN** `forks()` lists it as `discarded`, a later `fork` succeeds within the limit, and the file still exists until the grace period ends

#### Scenario: Expiry cannot be extended by the agent
- **WHEN** the server runs with `--fork-ttl 7d` and an agent asks for a fork that expires in 30 days
- **THEN** the fork expires in 7 days

### Requirement: Erasure reports forks holding a key
`erase_subject` SHALL report every fork of the file that is not discarded and was forked before the transaction that destroys the key, since the fork still holds a copy of that key. A host given the fork directory SHALL erase the subject in every such fork it can open and SHALL report those it could not.

#### Scenario: Fork made before erasure
- **WHEN** a parent forks, then erases subject S
- **THEN** the erase report lists the fork as holding S's key

#### Scenario: Erasure reaches the fork directory
- **WHEN** `tm erase --with-forks <dir>` erases subject S and one of the two forks holding S's key cannot be opened
- **THEN** S's key is destroyed in the parent and the other fork, and the report names the fork that still holds it
