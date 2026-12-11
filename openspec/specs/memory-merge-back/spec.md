# memory-merge-back Specification

## Purpose

TBD - created by archiving change add-memory-merge-back. Update Purpose after archive.

## Requirements

### Requirement: Merge-back applies the child's net change
`Tx::merge_back(&child, opts)` SHALL apply, in one parent transaction, the child's net change since the last merge-back of that child, or since the fork's base transaction: statements added and still live in the child are inserted, and statements retracted in the child are retracted with the child's kind. Statements added and retracted within the range SHALL be left out, and a child restore equal in content to an inherited statement it retracted SHALL cancel with it. A file that is not the parent's fork SHALL fail with `UnknownFork`.

#### Scenario: Child work arrives
- **WHEN** a child forked at 40 asserts `(v:alice v:likes v:tea)` and is merged back
- **THEN** the parent holds that statement live with the merge transaction as `t_add`

#### Scenario: Child revert merges as nothing
- **WHEN** a child retracts an inherited statement and then reverts to its fork transaction
- **THEN** a preview of its merge-back reports no insertion and no retraction

#### Scenario: Not this parent's fork
- **WHEN** a file forked from another parent is offered for merge-back
- **THEN** it fails with `UnknownFork` and nothing is written

### Requirement: Merge-back reads one snapshot of the child
Merge-back SHALL read the child in one snapshot, up to its last transaction or `opts.through`, SHALL NOT block a writer in the child, and SHALL name the transaction it read in its report. The fork's cursor SHALL advance to that transaction.

#### Scenario: Child keeps writing during the merge
- **WHEN** a merge-back reads the child at its transaction 44 and the child commits transaction 45 before the merge commits
- **THEN** the merge applies the change up to 44, reports `through = 44`, and `fork_status` then reports `ahead = 1`

### Requirement: A fork's own lineage is not merged
Merge-back SHALL leave out the child's lineage statements: its records of its own forks, merge requests and rebases.

#### Scenario: A fork's own forks stay its own
- **WHEN** a child that forked a grandchild is merged back
- **THEN** the parent gains no `sys:forkedTo` statement for the grandchild

### Requirement: Inherited ids are kept and new ids are mapped
Ids at or below the fork's high-water marks SHALL be treated as the parent's ids. Statements, nodes and blank nodes the child created SHALL receive fresh parent ids, inserted references-first with references remapped, and the mapping SHALL be recorded so that a later merge-back of the same child neither inserts a mapped statement again nor fails to find it.

#### Scenario: Layer on an inherited statement
- **WHEN** the child adds `(stmt:12 v:note "checked")` on inherited statement 12
- **THEN** after merge-back the parent's new note refers to its own statement 12

#### Scenario: Second merge-back is incremental
- **WHEN** a child is merged back, then retracts a statement it created before the first merge-back, and is merged back again
- **THEN** the second merge-back retracts the mapped parent statement and inserts nothing

### Requirement: Child ids resolve in the parent
`View::resolve_merged(fork, iri)` SHALL map a child's skolem IRI to the mapped parent statement, node or blank node. For a fork that was rebased, it SHALL also resolve the ids of every earlier fork in its rebase history, given that fork's UUID.

#### Scenario: Citation from the fork
- **WHEN** an agent cited the child's statement `urn:tiramemsu:stmt:105` and the child is merged back
- **THEN** `resolve_merged` on the parent returns the parent statement with the same content

#### Scenario: Citation from before a rebase
- **WHEN** an agent cited a statement in a fork, the fork was rebased, and the new fork was merged back
- **THEN** `resolve_merged` on the parent, given the first fork's UUID, returns the parent statement with the same content

### Requirement: Content the parent already holds is not duplicated
A child-new statement whose subject, predicate and object are live in the parent with an overlapping valid interval SHALL NOT be inserted. Its child id SHALL be mapped to the existing parent statement, it SHALL be reported as `existing`, and it SHALL get a provenance row.

#### Scenario: Two agents find the same fact
- **WHEN** forks A and B of the same parent each assert `(v:alice v:worksAt v:acme)` and are merged back one after the other
- **THEN** the parent holds one live statement with that content, the second report lists it as `existing`, and its merge sources name both forks

### Requirement: Merge-back never replaces a parent value by cardinality
Merge-back SHALL insert without cardinality replacement: the only parent statements it retracts are those the child retracted, their dependents, and those a `PreferChild` policy names. A live parent value of a `sys:one` predicate that overlaps an inserted value for the same subject SHALL be a conflict. With `KeepBoth` (the default) both values SHALL stay live and be reported.

#### Scenario: Both changed the same value
- **WHEN** `v:age` is `sys:one`, the fork changed Alice's age from 30 to 31 and the parent from 30 to 32
- **THEN** merge-back with `KeepBoth` leaves 31 and 32 live, 30 retracted, and reports one conflict

#### Scenario: Unresolved rebase conflict is not a silent win
- **WHEN** a rebased fork still holds Alice's age live as both 31 (its own) and 32 (inherited from the parent), and is merged back with `KeepBoth`
- **THEN** the parent keeps 32 live, gains 31 live, and the report lists one conflict

#### Scenario: Sibling forks in either order
- **WHEN** forks A and B of the same parent are merged back with `KeepBoth` as A then B, and in a copy of the parent as B then A
- **THEN** both parents hold the same live content

### Requirement: A preference resolves conflicts explicitly
With `PreferParent`, the child's conflicting value SHALL be inserted and retracted with kind `Cardinality` in the merge transaction, so it is kept only in history. With `PreferChild`, the parent's overlapping values SHALL be retracted with kind `Cardinality`. A `sys:unique` clash SHALL fail with `MergeConflictUnresolved` under `KeepBoth`, naming the clashing statements, and SHALL follow the preference otherwise.

#### Scenario: Prefer the child
- **WHEN** the fork changed Alice's age to 31, the parent to 32, and merge-back runs with `PreferChild`
- **THEN** 31 is live, and 32 is retracted with kind `Cardinality`

#### Scenario: Unique clash names its statements
- **WHEN** `v:email` is `sys:unique`, the fork gave Bob the address the parent gave Alice after the fork, and merge-back runs with `KeepBoth`
- **THEN** it fails with `MergeConflictUnresolved` naming both statements, and nothing is written

### Requirement: Corrections on both sides are reported
When the child superseded an inherited statement that the parent retracted after the fork, the merge SHALL insert the child's replacement and SHALL list a conflict of kind `DivergentCorrection` naming the inherited statement, the child's replacement and the parent's replacement if the parent superseded.

#### Scenario: Two corrections of one fact
- **WHEN** the child supersedes inherited `(v:alice v:name "Alcie")` with `"Alice"` and the parent supersedes it with `"Alicia"` after the fork
- **THEN** after merge-back both replacements are live and the report lists one `DivergentCorrection` conflict

### Requirement: Late arrivals are kept but not live
A merged statement with a referent that is live in the child but not live in the parent after the merge's retractions SHALL be inserted and retracted with kind `Cascade` in the merge transaction, and reported as cascaded. A statement whose referent is retracted in the child as well SHALL be inserted live.

#### Scenario: Note on a fact the parent dropped
- **WHEN** the child notes inherited statement 12 and the parent retracted 12 after the fork
- **THEN** after merge-back the note exists in the parent's history, is not live, and is listed in `cascaded`

#### Scenario: Supersede link survives
- **WHEN** the child supersedes inherited statement 12 into its statement 105 and is merged back
- **THEN** the parent holds the replacement live with a live `sys:supersedes` link to its retracted statement 12

### Requirement: Parent layers lost to a child retraction are reported
Parent statements asserted after the fork that depend on an inherited statement the child retracted SHALL be retracted with kind `Cascade` and SHALL be listed in `layers_lost`, apart from other cascades.

#### Scenario: Confirmation on a fact the child corrected
- **WHEN** the child supersedes inherited statement 12, and the parent added `(stmt:12 v:confidence 0.9)` after the fork
- **THEN** after merge-back the confidence layer is retracted with kind `Cascade` and listed in `layers_lost`

### Requirement: Derivations are reused
A derived child statement SHALL be merged through `derive` with remapped supports, so that a parent derivation of the same content over the same live support set is reused and mapped instead of duplicated. With `derived: Skip`, statements with support links, their links and their dependents SHALL be left out and counted as skipped.

#### Scenario: Same conclusion on both sides
- **WHEN** parent and child each derived `(v:alice v:risk "high")` from the same supports after the fork
- **THEN** merge-back maps the child's derivation to the parent's and inserts nothing

#### Scenario: Derivations left to the parent
- **WHEN** the child asserted a fact and derived a conclusion from it, and is merged back with `derived: Skip`
- **THEN** the parent gains the fact and not the conclusion, and the report counts one skipped derivation

### Requirement: Bookkeeping stays and provenance is recorded
Merge-back SHALL NOT merge tags of the child, and SHALL NOT write the child's transaction metadata onto parent transactions. For each inserted, existing or retracted statement it SHALL record the merge transaction, the fork, the child statement, the child transaction and its instant. The parent SHALL record `sys:mergedBack` on the fork with the merge transaction. A statement that reached the child through a rebase SHALL keep the provenance of its first writer.

#### Scenario: Where did this come from
- **WHEN** a statement was merged from child transaction 44 authored by `v:agent7`
- **THEN** `View::merge_source` names the fork, child transaction 44 and its instant

#### Scenario: Tags stay in the child
- **WHEN** both parent and child have a live tag `baseline` and the child is merged back
- **THEN** the merge succeeds, the parent's `baseline` is unchanged, and the report counts one skipped tag

#### Scenario: Provenance survives a correction
- **WHEN** a merged statement is later superseded in the parent
- **THEN** `View::merge_source` of the new statement returns the provenance of the statement it replaced

### Requirement: Provenance is queryable
For each child transaction that contributed to a merge-back, the parent SHALL hold the transaction's metadata statements (`sys:author`, `sys:source`, `sys:reason` and user predicates) on the source transaction IRI `<urn:tiramemsu:fork:UUID/tx/N>`, written once. The virtual predicate `tm:mergedFrom` SHALL relate a merged statement to its source transaction IRI on every query surface. Evidence that lists a statement's authors and sources SHALL include those of its source transactions.

#### Scenario: Which agent learned this
- **WHEN** a statement was merged from a child transaction with `sys:author v:agent7` and `v:session "s-12"`
- **THEN** the SPARQL pattern `?r tm:mergedFrom ?t . ?t sys:author ?a . ?t v:session ?s` binds `v:agent7` and `"s-12"` for it

#### Scenario: Evidence names the agent, not the reviewer
- **WHEN** a reviewer `v:rev1` merges a fork whose transactions were authored by `v:agent7`, and the merged value is part of a conflict
- **THEN** `View::conflicts` lists `v:agent7` among the authors of that value

### Requirement: Provenance cannot be forged
A user write with a subject under `urn:tiramemsu:fork:` SHALL fail with `ReservedNamespace`.

#### Scenario: Forged source transaction
- **WHEN** a transaction asserts `(<urn:tiramemsu:fork:x/tx/1> sys:author v:human)`
- **THEN** it fails with `ReservedNamespace` and nothing is written

### Requirement: Merge-back is undoable
Unless disabled, merge-back SHALL tag the parent's previous transaction before applying, with a name that contains the fork's label (or the start of its UUID) and the merge transaction number. After `revert_to` that tag, a later merge-back of the same child SHALL NOT re-insert the reverted statements.

#### Scenario: Revert a merge-back
- **WHEN** a merge-back is reverted to its automatic tag and the unchanged child is merged back again
- **THEN** the second merge-back inserts nothing

#### Scenario: Reused label
- **WHEN** a fork labelled `plan-a` is merged back and discarded, and a second fork labelled `plan-a` is merged back
- **THEN** both merge-backs succeed and their automatic tags have different names

### Requirement: One merge-back can be undone
`Tx::undo_merge_back(fork, merge_t)` SHALL, in one transaction, retract every still-live statement that merge transaction inserted, cascading its dependents, and restore every statement that merge transaction retracted, with a fresh eid and a `sys:restoredFrom` link. A statement whose referent is no longer live, or which a constraint refuses, SHALL NOT be restored and SHALL be reported.

#### Scenario: Take out one agent's merge
- **WHEN** forks A, B and C are merged back in that order and the merge-back of B is undone
- **THEN** B's statements are not live, and the statements of A and C that do not depend on them are unchanged

#### Scenario: Work built on the undone merge falls
- **WHEN** a later transaction annotated a statement that B's merge-back inserted, and that merge-back is undone
- **THEN** the annotation is retracted with kind `Cascade` and listed in the report

### Requirement: An undone merge-back stays undone
An undo SHALL record `sys:mergeUndone` on the fork with the merge transaction. A later merge-back of the same child SHALL NOT re-insert the undone statements. `preview_undo_merge_back` SHALL report the effects of the undo and commit nothing.

#### Scenario: Merged again after an undo
- **WHEN** a merge-back is undone and the unchanged child is merged back again
- **THEN** the second merge-back inserts nothing

#### Scenario: Undo preview
- **WHEN** `preview_undo_merge_back` runs
- **THEN** the parent's last transaction is unchanged, and a following undo retracts and restores exactly what the preview listed

### Requirement: Preview equals apply
`preview_merge_back` SHALL run the merge-back as a dry run and report insertions, existing matches, retractions, cascades, lost layers, conflicts, check failures, skipped bookkeeping, the child transaction read, the review reasons, `clean` and a digest, committing nothing.

#### Scenario: Preview matches apply
- **WHEN** a preview is followed by an apply with no parent or child write in between
- **THEN** the apply inserts, retracts and cascades exactly what the preview reported

### Requirement: Approval is bound to what was reviewed
The preview's digest SHALL cover the fork, the range of child transactions read, the options that change the outcome and every effect of the merge, without minted parent ids. `merge_back` with `expect` SHALL fail with `PreviewStale`, writing nothing, when the digest of what it is about to commit differs. A preview that is not clean under the policy SHALL be applied only with `expect`.

#### Scenario: Child changed after review
- **WHEN** a reviewer previews a merge-back, the child then commits another assertion, and the reviewer applies with the preview's digest
- **THEN** the apply fails with `PreviewStale` and nothing is written

#### Scenario: Unrelated parent write
- **WHEN** between preview and apply the parent commits a statement that changes no effect of the merge
- **THEN** the apply with the preview's digest succeeds

#### Scenario: Parent write that changes the outcome
- **WHEN** between preview and apply the parent retracts a statement that a merged statement refers to
- **THEN** the apply with the preview's digest fails with `PreviewStale`

### Requirement: Only a clean preview applies without review
`merge_back_if_clean` SHALL apply only a preview that is clean under the given `MergePolicy`, with no commit between preview and apply, and SHALL otherwise write nothing and return the report with `needs_review`. The report SHALL list every reason for review with a count.

#### Scenario: Deleting parent facts needs review
- **WHEN** the child explicitly retracted an inherited statement
- **THEN** the preview is not clean, lists `RetractsParent`, and `merge_back_if_clean` writes nothing

### Requirement: The policy defines clean
A preview SHALL be clean only when it has no conflict, no check failure, no cascade into a parent statement, no lost layer, no change outside the policy's `scope`, no more changes than `max_changes`, a parent no further ahead than `max_behind`, and no retraction of a parent statement other than corrections within `max_corrections`. Retracting a statement that an earlier merge-back of the same fork brought SHALL NOT count as retracting a parent statement.

#### Scenario: Out of scope
- **WHEN** the policy's scope is graph `v:notes` and the child asserted one statement outside it
- **THEN** the preview lists `OutOfScope` with count 1 and is not clean

#### Scenario: Retracting its own earlier work
- **WHEN** a child retracts a statement that an earlier merge-back of the same child brought, and nothing in the parent depends on it
- **THEN** the preview is clean

#### Scenario: Parent moved too far
- **WHEN** the policy has `max_behind = 100` and the parent committed 150 transactions since the fork
- **THEN** the preview lists `Stale` and is not clean

### Requirement: Corrections are bounded and deletions are reviewed
A correction SHALL be an inherited statement the child retracted with kind `Supersede` or `Cardinality` whose replacement arrives in the same merge. A policy SHALL allow at most `max_corrections` of them without review, 0 by default. Any other retraction of a parent statement SHALL need review under every policy.

#### Scenario: Corrections within the budget
- **WHEN** the policy has `max_corrections = 5` and the child superseded three inherited statements with no parent layer on them
- **THEN** the preview is clean and `merge_back_if_clean` applies it

#### Scenario: Deletion under a generous policy
- **WHEN** the policy has `max_corrections = 100` and the child explicitly retracted one inherited statement
- **THEN** the preview is not clean

### Requirement: A merge request waits for a reviewer
`Db::request_merge_back(&child, note)` SHALL record in the parent, as lineage and without writing any belief, a request with the preview's digest, the child transaction read, the note and the review reasons; a newer request for the same fork SHALL replace it. `forks()` SHALL list such a fork as `pending`, and `Db::merge_requests()` SHALL list pending requests. A merge-back of the fork SHALL clear the request.

#### Scenario: Agent leaves, reviewer finds the request
- **WHEN** an agent requests a merge-back that needs review and its session ends
- **THEN** `merge_requests()` on the parent lists the fork with its digest and review reasons

#### Scenario: Reviewer approves exactly the request
- **WHEN** the reviewer applies with `expect` set to the request's digest and neither file changed
- **THEN** the merge commits and `forks()` lists the fork as `merged`

### Requirement: A refusal reaches the agent
`Db::decline_merge_back(fork, reason)` SHALL record the refusal with its reason as lineage, SHALL clear the pending request, and SHALL leave the fork able to request again. `fork_status` of the child SHALL report the refusal and its reason.

#### Scenario: Declined with a reason
- **WHEN** the reviewer declines with reason `"age conflicts with HR record"`
- **THEN** `fork_status` of the child reports the request as declined with that reason, and the fork can request again

### Requirement: Partial merge-back
With `opts.filter` (graphs, predicates), merge-back SHALL apply only the selected part of the child's change, including every child-new statement a selected statement refers to, and SHALL NOT advance the fork's cursor. A later merge-back SHALL apply the remainder and SHALL NOT insert again what was merged.

#### Scenario: Facts now, the rest later
- **WHEN** a child asserted statements in graphs `v:facts` and `v:drafts`, is merged back with a filter on `v:facts`, and then merged back without a filter
- **THEN** the first merge inserts only the `v:facts` statements, and the second inserts only the `v:drafts` statements

### Requirement: Agents apply merges only by opt-in
The MCP tools `preview_merge_back` and `merge_requests` SHALL be reads. `request_merge_back` SHALL be available wherever `fork` is. The MCP tool `merge_back` SHALL be listed only when the server runs with `--allow-merge`, SHALL record a request instead of merging when the preview is not clean, and SHALL be refused in read-only mode. `undo_merge_back` SHALL be listed only with `--allow-revert`.

#### Scenario: Default server
- **WHEN** the MCP server runs without `--allow-merge`
- **THEN** `merge_back` is not listed, and `preview_merge_back` and `request_merge_back` are

#### Scenario: Not clean becomes a request
- **WHEN** an agent calls `merge_back` and the preview has a conflict
- **THEN** nothing is merged, the response has `needs_review` with the review reasons, and the fork is listed as `pending`

### Requirement: Agents cannot choose the policy
The MCP tool `merge_back` SHALL apply only previews that are clean under the server's configured policy, with the conflict policy `KeepBoth`. No MCP tool SHALL accept a policy, a conflict preference, `allow_expired` or a digest override as an argument.

#### Scenario: Policy as an argument
- **WHEN** an agent calls `merge_back` with an argument `onConflict` or `policy`
- **THEN** the call fails with a structured invalid-arguments error and nothing is written

### Requirement: Agent-facing reports are bounded
Through MCP, every list in a merge-back, undo or request report SHALL be cut to `limit` entries (default 50) and SHALL carry its exact total, and the report SHALL add counts per predicate and per graph. The digest SHALL cover the whole change.

#### Scenario: Large merge
- **WHEN** an agent previews a merge-back of 20 000 insertions with the default limit
- **THEN** the response lists 50 insertions, reports the total 20 000, and its digest equals the digest of the full preview

### Requirement: Sealed values are re-sealed
Merge-back SHALL carry a child-new sealed value to the parent by decrypting it with the child's key and sealing it again under the parent's key for the same data subject; no plaintext SHALL enter the parent's dictionary. Inherited sealed values SHALL compare by stored ciphertext and need no conversion. A child-new value whose key the child already destroyed SHALL be left out and counted.

#### Scenario: Child-new sealed value
- **WHEN** a fork asserts a sealed value for a subject the parent has no key for and merges back
- **THEN** the parent reads the value, finds it by constant equality, holds a key of its own for the subject, and its file contains no plaintext of the value

#### Scenario: Value erased in the child first
- **WHEN** the fork asserts a sealed value, erases the subject, and merges back
- **THEN** no statement is inserted for it and the report counts it as left out

### Requirement: Erasure is propagated only on request
A merge-back SHALL report the data subjects the child erased since the fork whose key the parent still holds. It SHALL destroy their keys in the parent only when `propagate_erasure` is set, and the digest SHALL differ between the two so a reviewer approves the erasure explicitly. No MCP tool SHALL accept `propagate_erasure`.

#### Scenario: Reported but not propagated
- **WHEN** a fork erases a subject and merges back without `propagate_erasure`
- **THEN** the report lists the subject, the parent still reads the values, and the preview digest differs from the one with `propagate_erasure`

#### Scenario: Propagated on request
- **WHEN** the same merge runs with `propagate_erasure`
- **THEN** the subject's values read as `sys:Erased` in the parent and other subjects are unchanged
