## ADDED Requirements

### Requirement: Rebase re-forks and replays
`Db::rebase(&old_fork, dst, opts)` SHALL fork the parent at its present transaction and replay into the new fork the old fork's net change since its fork or last merge-back, under the merge-back rules for inherited ids, re-minted new ids, net change, late arrivals and derivations. The old fork file SHALL NOT be written. A file that is not the parent's fork SHALL fail with `UnknownFork`.

#### Scenario: Fork catches up
- **WHEN** a fork made at transaction 40 asserted `(v:alice v:likes v:tea)`, the parent asserted `(v:bob v:likes v:coffee)` at 45, and the fork is rebased
- **THEN** the new fork holds both statements live, and its parent record has `fork_t` equal to the parent's last transaction

#### Scenario: Already merged work is not replayed
- **WHEN** a fork was merged back once and then rebased
- **THEN** statements from the first merge-back are inherited by the new fork and are not inserted again

### Requirement: Conflicts land in the branch
Rebase SHALL use the merge-back conflict policy, applied to the new fork: with `KeepBoth` (the default), a fork value and a parent value of a `sys:one` predicate asserted after the old fork SHALL both stay live in the new fork and be reported. A `sys:unique` clash under `KeepBoth` SHALL fail the rebase, delete the new file and record nothing in the parent.

#### Scenario: Concurrent value kept in the branch
- **WHEN** the fork changed Alice's age from 30 to 31 and the parent changed it to 32, and the fork is rebased
- **THEN** the new fork holds 31 and 32 live, the report lists one conflict, and the parent's live values are unchanged

### Requirement: New ids are mapped and resolvable
Statements, nodes and blank nodes the old fork created SHALL receive new ids in the new fork, recorded in `rebase_map` and returned in the report. Inherited ids SHALL be unchanged. `View::resolve_rebased` SHALL map a skolem IRI of the old fork's created statement to its new id.

#### Scenario: Old citation still found
- **WHEN** an agent cited the old fork's statement `urn:tiramemsu:stmt:105` and the fork is rebased
- **THEN** `resolve_rebased` on the new fork returns the statement with the same content

#### Scenario: Inherited ids unchanged
- **WHEN** the old fork annotated inherited statement 12 and is rebased
- **THEN** the annotation in the new fork refers to statement 12

### Requirement: Lineage records the rebase
On success the parent SHALL record the new fork with `sys:forkedTo` and `(<new> sys:rebasedFrom <old>)` in one transaction. `forks()` SHALL list the old fork as `rebased` while the new fork is not discarded, and merge-back of a rebased fork SHALL fail with `ForkRebased`.

#### Scenario: Old fork cannot be merged twice
- **WHEN** a fork is rebased and its old file is offered for merge-back
- **THEN** it fails with `ForkRebased` and nothing is written

#### Scenario: Undo a rebase
- **WHEN** the new fork is discarded
- **THEN** `forks()` lists the old fork as `active` again, and it can be merged back

### Requirement: Provenance survives rebase
Every replayed statement SHALL get a provenance row naming the transaction that first wrote it (fork UUID, transaction, instant, author and reason), and a later merge-back SHALL carry that original provenance into the parent.

#### Scenario: Author after rebase and merge-back
- **WHEN** `v:agent7` asserted a statement in the old fork, the fork was rebased, and the new fork was merged back
- **THEN** the parent's provenance for that statement names the old fork, its original transaction and `v:agent7`

### Requirement: Rebase preview writes nothing
`preview_rebase` SHALL report inserts, retractions, cascades, conflicts, check failures and skipped tags, and SHALL leave no file and no parent statement behind.

#### Scenario: Preview leaves no trace
- **WHEN** `preview_rebase` runs
- **THEN** the parent's last transaction and fork list are unchanged and no new file remains

### Requirement: Agents rebase with fork permission
The MCP tools `preview_rebase` and `rebase` SHALL be available wherever `fork` is, SHALL place the new fork in the fork directory, and SHALL be refused in read-only mode.

#### Scenario: Read-only server
- **WHEN** the MCP server runs with `--read-only` and an agent calls `rebase`
- **THEN** the call is refused and no file is created
