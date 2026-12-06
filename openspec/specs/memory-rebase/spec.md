# memory-rebase Specification

## Purpose

Rebases a forked memory onto its parent's present state by cloning the parent and replaying the old fork's net change under the merge-back rules, keeping conflicts in the branch, mapping old citations across any number of rebases, and preserving original author provenance.

## Requirements

### Requirement: Rebase re-forks and replays
`Db::rebase(&old_fork, dst, opts)` SHALL fork the parent at its present transaction and replay into the new fork the old fork's net change since its base transaction or last merge-back, read in one snapshot of the old fork, under the merge-back rules for inherited ids, re-minted new ids, net change, existing content, late arrivals, lost layers and derivations. The old fork file SHALL NOT be written. A file that is not the parent's fork SHALL fail with `UnknownFork`.

#### Scenario: Fork catches up
- **WHEN** a fork made at transaction 40 asserted `(v:alice v:likes v:tea)`, the parent asserted `(v:bob v:likes v:coffee)` at 45, and the fork is rebased
- **THEN** the new fork holds both statements live, and its parent record has `fork_t` equal to the parent's last transaction

#### Scenario: Already merged work is not replayed
- **WHEN** a fork was merged back once and then rebased
- **THEN** statements from the first merge-back are inherited by the new fork and are not inserted again

#### Scenario: A fork made at a checkpoint is brought forward
- **WHEN** a fork made with `at` a tag at transaction 20 asserted one statement and is rebased while the parent is at transaction 45
- **THEN** the new fork holds the parent's state at 45 plus that statement, and nothing the parent learned between 20 and 45 is retracted in it

### Requirement: Conflicts land in the branch
Rebase SHALL use the merge-back conflict policy, applied to the new fork: with `KeepBoth` (the default), a fork value and a parent value of a `sys:one` predicate asserted after the old fork SHALL both stay live in the new fork and be reported, and `View::conflicts` on the new fork SHALL list them until one is retracted. A `sys:unique` clash under `KeepBoth` SHALL fail the rebase with `MergeConflictUnresolved` naming the clashing statements, delete the new file and record nothing in the parent.

#### Scenario: Concurrent value kept in the branch
- **WHEN** the fork changed Alice's age from 30 to 31 and the parent changed it to 32, and the fork is rebased
- **THEN** the new fork holds 31 and 32 live, the report lists one conflict, and the parent's live values are unchanged

#### Scenario: Resolved in the branch
- **WHEN** the agent then asserts Alice's age 31 again in the new fork as a `sys:one` write that retracts 32
- **THEN** `View::conflicts` on the new fork no longer lists Alice's age, and a merge-back preview lists the retraction of the parent's 32 for review

### Requirement: New ids are mapped and resolvable
Statements, nodes and blank nodes the old fork created SHALL receive new ids in the new fork, recorded in `rebase_map` with the old fork's UUID and returned in the report. Inherited ids SHALL be unchanged. `View::resolve_rebased(fork, iri)` SHALL map a skolem IRI of a statement, node or blank node created in that fork to its id in the current fork, for the fork just rebased and for every fork rebased before it.

#### Scenario: Old citation still found
- **WHEN** an agent cited the old fork's statement `urn:tiramemsu:stmt:105` and the fork is rebased
- **THEN** `resolve_rebased` on the new fork returns the statement with the same content

#### Scenario: Citation survives two rebases
- **WHEN** a fork is rebased, the new fork is rebased again, and an agent resolves a citation it made in the first fork
- **THEN** `resolve_rebased` on the third fork, given the first fork's UUID, returns the statement with the same content

#### Scenario: Inherited ids unchanged
- **WHEN** the old fork annotated inherited statement 12 and is rebased
- **THEN** the annotation in the new fork refers to statement 12

### Requirement: Lineage records the rebase
On success the parent SHALL record the new fork with `sys:forkedTo` and `(<new> sys:rebasedFrom <old>)` in one transaction, together with the old fork's transaction that was replayed. The new fork SHALL take the old fork's label and expiry. `forks()` SHALL list the old fork as `rebased` while the new fork is not discarded, and merge-back of a rebased fork SHALL fail with `ForkRebased`. A merge request pending for the old fork SHALL be cleared.

#### Scenario: Old fork cannot be merged twice
- **WHEN** a fork is rebased and its old file is offered for merge-back
- **THEN** it fails with `ForkRebased` and nothing is written

#### Scenario: Undo a rebase
- **WHEN** the new fork is discarded
- **THEN** `forks()` lists the old fork as `active` again, and it can be merged back

#### Scenario: The label follows the work
- **WHEN** a fork labelled `plan-a` is rebased
- **THEN** `forks()` lists the new fork with the label `plan-a`, and an MCP tool called with `branch: "plan-a"` runs on the new fork

### Requirement: Rebase strands nothing silently
Rebase SHALL fail with `ForkHasForks`, writing nothing and leaving no file, while the old fork has a fork of its own that is neither merged back, discarded nor rebased. `fork_status` of a rebased fork SHALL report as `stranded` the transactions it committed after the transaction that was replayed.

#### Scenario: Grandchild in the way
- **WHEN** a fork that has an active fork of its own is rebased
- **THEN** the rebase fails with `ForkHasForks` naming the grandchild, and no new file remains

#### Scenario: Late write to the old fork
- **WHEN** a writer commits one transaction to the old fork after it was rebased
- **THEN** `fork_status` of the old fork reports `stranded = 1`

### Requirement: Provenance survives rebase
Every replayed statement SHALL get a provenance row naming the transaction that first wrote it (fork UUID, transaction and instant), the metadata of that transaction SHALL be held on its source transaction IRI, and a later merge-back SHALL carry that original provenance into the parent.

#### Scenario: Author after rebase and merge-back
- **WHEN** `v:agent7` asserted a statement in the old fork, the fork was rebased, and the new fork was merged back
- **THEN** the parent's provenance for that statement names the old fork, its original transaction and `v:agent7`

### Requirement: Rebase preview writes nothing
`preview_rebase` SHALL report inserts, retractions, cascades, conflicts, check failures and skipped tags, and SHALL leave no file and no parent statement behind.

#### Scenario: Preview leaves no trace
- **WHEN** `preview_rebase` runs
- **THEN** the parent's last transaction and fork list are unchanged and no new file remains

### Requirement: Agents rebase with fork permission
The MCP tools `preview_rebase` and `rebase` SHALL be available wherever `fork` is, SHALL take the branch by label or UUID, SHALL place the new fork in the fork directory, and SHALL be refused in read-only mode. A rebased fork SHALL NOT count toward the server's fork limit, and its file SHALL be pruned after the grace period like a discarded fork's. Reports SHALL be bounded as merge-back reports are.

#### Scenario: Read-only server
- **WHEN** the MCP server runs with `--read-only` and an agent calls `rebase`
- **THEN** the call is refused and no file is created

#### Scenario: Rebase at the fork limit
- **WHEN** the server's fork limit is reached and an agent rebases one of its forks
- **THEN** the rebase succeeds and the number of forks counted against the limit is unchanged
