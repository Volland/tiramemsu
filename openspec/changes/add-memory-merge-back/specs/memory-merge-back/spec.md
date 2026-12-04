## ADDED Requirements

### Requirement: Merge-back applies the child's net change
`Tx::merge_back(&child, opts)` SHALL apply, in one parent transaction, the child's net change since the last merge-back of that child, or since the fork: statements added and still live in the child are inserted, and statements retracted in the child are retracted with the child's kind. Statements added and retracted within the range SHALL be left out, and a child restore equal in content to an inherited statement it retracted SHALL cancel with it. A file that is not the parent's fork SHALL fail with `UnknownFork`.

#### Scenario: Child work arrives
- **WHEN** a child forked at 40 asserts `(v:alice v:likes v:tea)` and is merged back
- **THEN** the parent holds that statement live with the merge transaction as `t_add`

#### Scenario: Child revert merges as nothing
- **WHEN** a child retracts an inherited statement and then reverts to its fork transaction
- **THEN** a preview of its merge-back reports no insertion and no retraction

#### Scenario: Not this parent's fork
- **WHEN** a file forked from another parent is offered for merge-back
- **THEN** it fails with `UnknownFork` and nothing is written

### Requirement: Inherited ids are kept and new ids are mapped
Ids at or below the fork's high-water marks SHALL be treated as the parent's ids. Statements, nodes and blank nodes the child created SHALL receive fresh parent ids, inserted references-first with references remapped, and the mapping SHALL be recorded so that a later merge-back of the same child neither inserts a mapped statement again nor fails to find it.

#### Scenario: Layer on an inherited statement
- **WHEN** the child adds `(stmt:12 v:note "checked")` on inherited statement 12
- **THEN** after merge-back the parent's new note refers to its own statement 12

#### Scenario: Second merge-back is incremental
- **WHEN** a child is merged back, then retracts a statement it created before the first merge-back, and is merged back again
- **THEN** the second merge-back retracts the mapped parent statement and inserts nothing

### Requirement: Concurrent values are never replaced silently
For `sys:one` predicates, merge-back SHALL NOT retract a parent value asserted after the fork unless `on_conflict` is `PreferChild`. With `KeepBoth` (the default) both values SHALL stay live and be reported as conflicts; with `PreferParent` the child's value SHALL be kept only in history. A `sys:unique` clash with a concurrent parent statement SHALL fail with `MergeConflictUnresolved` under `KeepBoth`.

#### Scenario: Both changed the same value
- **WHEN** `v:age` is `sys:one`, the fork changed Alice's age from 30 to 31 and the parent from 30 to 32
- **THEN** merge-back with `KeepBoth` leaves 31 and 32 live, 30 retracted, and reports one conflict

#### Scenario: Prefer the child
- **WHEN** the same merge-back runs with `PreferChild`
- **THEN** 31 is live, and 32 is retracted with kind `Cardinality`

### Requirement: Late arrivals are kept but not live
A merged statement that refers to a statement already retracted in the parent SHALL be inserted and retracted with kind `Cascade` in the merge transaction, and reported as cascaded.

#### Scenario: Note on a fact the parent dropped
- **WHEN** the child notes inherited statement 12 and the parent retracted 12 after the fork
- **THEN** after merge-back the note exists in the parent's history, is not live, and is listed in `cascaded`

### Requirement: Derivations are reused
A derived child statement SHALL be merged through `derive` with remapped supports, so that a parent derivation of the same content over the same live support set is reused and mapped instead of duplicated.

#### Scenario: Same conclusion on both sides
- **WHEN** parent and child each derived `(v:alice v:risk "high")` from the same supports after the fork
- **THEN** merge-back maps the child's derivation to the parent's and inserts nothing

### Requirement: Bookkeeping stays and provenance is recorded
Merge-back SHALL NOT merge tags or transaction metadata of the child. For each inserted or retracted statement it SHALL record the fork, the child statement, the child transaction and instant, and the child transaction's author and reason. The parent SHALL record `sys:mergedBack` on the fork with the merge transaction.

#### Scenario: Where did this come from
- **WHEN** a statement was merged from child transaction 44 authored by `v:agent7`
- **THEN** its merge source names the fork, child transaction 44, its instant and `v:agent7`

#### Scenario: Tags stay in the child
- **WHEN** both parent and child have a live tag `baseline` and the child is merged back
- **THEN** the merge succeeds, the parent's `baseline` is unchanged, and the report counts one skipped tag

### Requirement: Merge-back is undoable
Unless disabled, merge-back SHALL tag the parent's previous transaction before applying. After `revert_to` that tag, a later merge-back of the same child SHALL NOT re-insert the reverted statements.

#### Scenario: Revert a merge-back
- **WHEN** a merge-back is reverted to its automatic tag and the unchanged child is merged back again
- **THEN** the second merge-back inserts nothing

### Requirement: Preview equals apply and defines clean
`preview_merge_back` SHALL run the merge-back as a dry run and report insertions, retractions, cascades, conflicts, check failures, skipped bookkeeping and `clean`, committing nothing. `clean` SHALL be true only when there are no conflicts, no failures, no retraction of a parent statement and no cascade into one. `merge_back_if_clean` SHALL apply only a clean preview, with no commit between preview and apply.

#### Scenario: Preview matches apply
- **WHEN** a preview is followed by an apply with no parent write in between
- **THEN** the apply inserts, retracts and cascades exactly what the preview reported

#### Scenario: Deleting parent facts needs review
- **WHEN** the child retracted an inherited statement
- **THEN** the preview is not clean, and `merge_back_if_clean` returns it with `needs_review` and writes nothing

### Requirement: Agents apply merges only by opt-in
The MCP tool `preview_merge_back` SHALL be a read. The MCP tool `merge_back` SHALL be listed only when the server runs with `--allow-merge`, SHALL apply only clean previews, and SHALL be refused in read-only mode.

#### Scenario: Default server
- **WHEN** the MCP server runs without `--allow-merge`
- **THEN** `merge_back` is not listed and `preview_merge_back` is
