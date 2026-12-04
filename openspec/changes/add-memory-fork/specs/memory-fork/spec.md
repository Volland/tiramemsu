## ADDED Requirements

### Requirement: Every file has an identity
Files of the fork storage format SHALL hold a `lineage` table with a `self` row carrying the file's UUID, created by the migration that introduces the format and never changed afterwards except once, by `fork`, in the new copy. The migration SHALL read and write no graph row. `Db::identity()` SHALL return the UUID and, in a fork, the parent record. Both backends SHALL hold the same rows, and conversion between backends SHALL keep them.

#### Scenario: Migration creates an identity
- **WHEN** a file of the previous format is opened by a build with the fork format
- **THEN** it has a `self` lineage row with a fresh UUID, and its `triple`, `term` and `tx` rows are unchanged

#### Scenario: Conversion keeps identity
- **WHEN** a forked SQLite file is converted to redb
- **THEN** the redb file has the same `self` UUID and the same parent record

### Requirement: Fork creates a copy with a new identity
`Db::fork(dst, opts)` SHALL produce a file at `dst` holding exactly the parent's committed state at its last transaction, with a fresh `self` UUID and a `parent` row recording the parent's UUID, that transaction as `fork_t`, and the highest allocated `STMT`, `NODE` and `BNODE` counters as high-water marks. No transaction SHALL commit in the parent between the durability step and the copy.

#### Scenario: Fork holds the parent's state
- **WHEN** a parent with last transaction 40 is forked
- **THEN** the fork's view at its transaction 40 equals the parent's, and its parent record has `fork_t = 40`

#### Scenario: Fork and parent diverge independently
- **WHEN** the parent and the fork each commit a transaction after the fork
- **THEN** neither sees the other's statements

### Requirement: Fork clones where it can
`copy: Auto` SHALL clone the file where the file system supports it and fall back to a full copy; `copy: Clone` SHALL fail with `ForkFailed` instead of copying, leaving no file at `dst` and no record in the parent.

#### Scenario: Clone refused where unsupported
- **WHEN** `fork` runs with `copy: Clone` on a file system without cloning
- **THEN** it fails with `ForkFailed`, no file exists at `dst`, and the parent records nothing

### Requirement: The parent records forks as history
After a successful fork the parent SHALL commit a transaction with the engine-owned statements `(tx sys:forkedTo <urn:tiramemsu:fork:UUID>)` and, when given, the fork's label (`sys:forkLabel`) and expiry (`sys:forkExpires`). Discarding SHALL add `sys:discarded`. A user write of any lineage predicate SHALL fail with `ReservedNamespace`.

#### Scenario: Fork visible in history
- **WHEN** a fork labelled `plan-a` is created in the parent's transaction 41
- **THEN** a SPARQL query for `?t sys:forkedTo ?f` returns it, and the view as of transaction 40 does not

#### Scenario: Users cannot forge lineage
- **WHEN** a transaction asserts `(tx:5 sys:forkedTo <urn:tiramemsu:fork:x>)`
- **THEN** it fails with `ReservedNamespace` and nothing is written

### Requirement: Forks are listed with their state
`Db::forks()` SHALL list the parent's forks with UUID, label, fork transaction, expiry and state: `discarded` if discarded, else `expired` if past expiry, else `merged` if merged back with no newer child transaction known, else `active`. `Db::fork_status(child)` SHALL report `ahead` (child transactions after the fork and after the last merge-back) and `behind` (parent transactions after the fork, excluding lineage transactions).

#### Scenario: Ahead and behind
- **WHEN** after a fork at 40 the child commits 3 transactions and the parent 2
- **THEN** `fork_status` reports `ahead = 3` and `behind = 2`

#### Scenario: Expired fork
- **WHEN** a fork's expiry has passed and it was never discarded
- **THEN** `forks()` lists it as `expired`

### Requirement: Same identity is refused
Any operation that combines two files (merge-back, sync) SHALL fail with `SameIdentity` naming the UUID when both files have the same `self` UUID, and SHALL write nothing.

#### Scenario: Plain file copy
- **WHEN** a file is copied with `cp` and the copy is offered for merge-back into the original
- **THEN** the operation fails with `SameIdentity`

### Requirement: Agents fork only into the fork directory
The MCP `fork` tool SHALL create forks only inside the server's fork directory, with a generated file name, and SHALL be refused in read-only mode. The MCP `forks` tool SHALL be a read.

#### Scenario: Read-only server
- **WHEN** the MCP server runs with `--read-only` and an agent calls `fork`
- **THEN** the call is refused and no file is created

### Requirement: Erasure reports forks holding a key
When sealing is present, `erase_subject` SHALL report every fork of the file that is not discarded and was forked before the transaction that destroys the key, since the fork still holds a copy of that key.

#### Scenario: Fork made before erasure
- **WHEN** a parent forks, then erases subject S
- **THEN** the erase report lists the fork as holding S's key
