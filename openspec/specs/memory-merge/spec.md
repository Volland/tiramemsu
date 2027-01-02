# memory-merge Specification

## Purpose

TBD - created by archiving change add-memory-merge. Update Purpose after archive.

## Requirements

### Requirement: Origin registry
In files of the sync storage format, the table `origin(n, uuid, label, registered_t)` SHALL record every known origin by lineage UUID, and `meta.origin` SHALL hold the file's origin number, 0 until set. Merging a change set from an unknown UUID SHALL register it; a number already registered to another UUID SHALL fail the merge with `OriginConflict` and leave no trace. Origin numbers SHALL never be reused.

#### Scenario: Duplicate number
- **WHEN** files A and B both use origin number 2 with different UUIDs, and A merges a change set exported by B
- **THEN** the merge fails with `OriginConflict` naming number 2 and both UUIDs, and nothing is written

### Requirement: Peers take origin numbers from their parent
`Db::make_peer(&child)` SHALL assign the parent's fork the next free origin number, record the assignment in the parent as lineage history, and write in the child its number, the registry and its inherited ranges, so that local ids at or below the fork's high-water marks are canonically the parent's (or, through the parent's ranges, an ancestor's). `Db::set_origin(n)` (1 ≤ n ≤ 4 095) SHALL number a file without lineage once, before its first export.

#### Scenario: Shared history keeps one name
- **WHEN** parent P (origin 1) forks C after allocating statements 1–100, makes C a peer (origin 2), and C asserts statement 101
- **THEN** C exports statement 50 as `(1, 50)` and statement 101 as `(2, 101)`, and P merging C's change set inserts only `(2, 101)`

### Requirement: Peer assignment refusals
`make_peer` SHALL fail, writing nothing, with `UnknownFork` for a file that is not the parent's fork, `Unsupported` for a fork already merged back or made at a checkpoint, `ForkRebased` for a rebased fork, `OriginUnset` when the parent is a fork without a number, and `OriginsExhausted` when no number is free.

#### Scenario: Merged-back fork cannot become a peer
- **WHEN** a fork was merged back into its parent and `make_peer` is called for it
- **THEN** it fails with `Unsupported` and nothing is written

#### Scenario: Fork made at a checkpoint cannot become a peer
- **WHEN** a fork made with `at` an earlier tag is offered to `make_peer`
- **THEN** it fails with `Unsupported` and nothing is written

### Requirement: Canonical ids and foreign identity
Ids allocated by a file SHALL keep origin 0 on disk. Outside the file, a local id SHALL have the canonical form `(origin, counter)` of the inherited range covering it, else `(meta.origin, counter)`; exporting without a number fails with `OriginUnset`. On merge, an id whose canonical origin is the target's own SHALL map to origin 0 and every other origin SHALL be stored unchanged, so each statement, node or blank node has one canonical id everywhere. Unregistered origins SHALL be rejected on input.

#### Scenario: Statement keeps its id across files
- **WHEN** file A (origin 1) asserts statement 5 and file B (origin 2) merges A's change set, then file C (origin 3) merges B's change set
- **THEN** B and C both hold the statement with origin 1 and counter 5, and A still holds it as local statement 5

#### Scenario: Own statements come home
- **WHEN** B's change set contains statement `(1, 5)` and A (origin 1) merges it
- **THEN** A recognises it as its local statement 5 and inserts nothing

### Requirement: Skolem IRIs for foreign ids
A foreign id SHALL render and parse as `urn:tiramemsu:stmt:<origin>.<n>`, `urn:tiramemsu:node:<origin>.<n>`, `urn:tiramemsu:bnode:<origin>.<n>` or `urn:tiramemsu:tx:<origin>.<n>`. A local id SHALL keep the form without an origin, and `<self>.<n>` with the file's own number SHALL parse to the same local id. The decimal form with the origin folded into the number SHALL remain rejected.

#### Scenario: Cited IRIs keep working
- **WHEN** an agent stored `urn:tiramemsu:stmt:5` before the file joined a fleet as origin 1
- **THEN** after joining, `urn:tiramemsu:stmt:5` and `urn:tiramemsu:stmt:1.5` both resolve to that statement in SPARQL and Cypher

#### Scenario: Foreign statement in results
- **WHEN** a statement merged from origin 2 with counter 7 is returned by a SPARQL query
- **THEN** it is rendered as `urn:tiramemsu:stmt:2.7`

### Requirement: Merge is union with earliest retraction
`Tx::merge(&ChangeSet)` SHALL insert every statement whose canonical id is unknown, with its content and valid time, resolving references within the change set first so that cycles merge; SHALL leave a known statement with equal stored content unchanged; and SHALL fail with `MergeConflict`, writing nothing, when a known id arrives with different content. It SHALL retract every locally live statement reported retracted, with the reported kind, cascading local dependents, and leave a locally retracted statement retracted.

#### Scenario: Order does not matter
- **WHEN** three files exchange change sets in two different orders until each has merged the others
- **THEN** every file holds the same set of (canonical id, content, retracted) triples in both orders

#### Scenario: Remote retraction cascades local layers
- **WHEN** A holds B's statement `(2, 5)` with a local layer `(stmt:2.5 v:note "x")`, and B's change set reports `(2, 5)` retracted with kind `explicit`
- **THEN** after the merge `(2, 5)` is retracted with kind `explicit` and the local note with kind `cascade`, both in the merge transaction

#### Scenario: Content mismatch
- **WHEN** a change set contains id `(2, 5)` with a different object than the local copy
- **THEN** the merge fails with `MergeConflict` naming the id and nothing is written

### Requirement: Merge keeps memory grounded and origins apart
A merged statement whose referent is retracted locally SHALL be inserted and retracted with kind `cascade` in the merge transaction. A merge SHALL NOT apply `sys:one` replacement or `sys:unique` checks against other origins' statements. Merged statements SHALL get the merge transaction as `t_add`, with origin transaction and instant in `merged_from`; foreign transaction ids SHALL occur only as values.

#### Scenario: Late arrival on a retracted base
- **WHEN** C first merges B's retraction of `(2, 5)` and then A's layer `(stmt:2.5 v:note "x")`, while D merges them in the other order
- **THEN** C and D both hold the layer, retracted with kind `cascade`

#### Scenario: Origin time kept
- **WHEN** B's statement `(2, 5)` was asserted in B's transaction 41 at instant T and A merges it in its transaction 90
- **THEN** in A its `t_add` is 90 and `merged_from` records origin 2, origin transaction 41 and instant T

### Requirement: Incremental change sets
`Db::export_changes(since_t, filter)` SHALL return a `tiramemsu-changeset/1` change set with the source's UUID and origin, the local range `(since_t, last_t]`, and, references first, every statement of any origin asserted in that range, except tags and lineage statements, with canonical id, content, valid time and origin time, and every retraction with its kind. A filter SHALL drop only whole closures. `sync_peer` SHALL record per peer the last received and sent local transaction.

#### Scenario: Only new changes are sent
- **WHEN** A exported to B up to its transaction 50 and then commits transactions 51 and 52
- **THEN** `export_changes(50)` contains exactly the events of transactions 51 and 52

#### Scenario: Filter keeps closures
- **WHEN** a change set is exported with a graph filter and a selected statement references one outside the graph
- **THEN** the referenced statement is included too

### Requirement: A peer is not sent its own assertions
With a peer named, a change set SHALL leave out assertions whose canonical origin is that peer and SHALL keep retractions of that peer's statements.

#### Scenario: A peer is not sent its own statements
- **WHEN** A holds statement `(2, 5)` merged from B, retracts it, and exports changes for peer B
- **THEN** the change set holds the retraction of `(2, 5)` and no assertion of it

### Requirement: Merge preview
`Db::preview_merge(&ChangeSet)` SHALL run the merge as a dry run and report inserts, retractions, local cascades, late arrivals, check failures, origins that would be registered and burned ids, committing nothing. Applying SHALL be a separate transaction that revalidates, and a commit-time check failure SHALL fail the whole merge without advancing the cursor.

#### Scenario: Preview matches apply
- **WHEN** `preview_merge(cs)` is called and then `merge(cs)` is applied with no write in between
- **THEN** the merge inserts and retracts exactly what the preview reported, and the preview committed no row

#### Scenario: Constraint refuses a merge
- **WHEN** A has a Datalog `error` constraint that B's change set violates
- **THEN** `preview_merge` reports the failure, `merge` fails with it, nothing is written and A's received cursor for B does not move

### Requirement: Retractions of local statements are shown and bounded
A merge preview SHALL list apart the retractions of statements this file originated, with their cascades. A merge with more of them than `max_retracts_local` SHALL fail with `MergeRefused`, writing nothing and leaving the cursor in place.

#### Scenario: A peer retracts this file's statements
- **WHEN** B's change set retracts three statements that A originated, and A merges it with `max_retracts_local = 0`
- **THEN** the preview lists the three under `retracts_local`, the merge fails with `MergeRefused`, and nothing is written

### Requirement: Cross-origin cardinality as read policies
Local writes SHALL enforce `sys:one` and `sys:unique` against live statements of all origins. Violations created by merges SHALL be reported by `View::conflicts` with a `cross_origin` filter and each statement's origin. A view option `origin_precedence` SHALL, for `sys:one` predicates, hide every value whose origin ranks below another overlapping value's origin for the same subject, on every query surface.

#### Scenario: Conflict after merge
- **WHEN** `v:age` is `sys:one`, A holds `(v:alice v:age 30)` and merges B's `(v:alice v:age 31)` with overlapping valid time
- **THEN** both statements stay live, and `View::conflicts` with `cross_origin: true` lists them with origins A and B

#### Scenario: Read-time precedence
- **WHEN** the same data is read through a view with `origin_precedence = [B, A]`
- **THEN** `v:alice v:age ?a` returns only 31, in SPARQL, Cypher and the Rust API

#### Scenario: Local write resolves and syncs
- **WHEN** A then asserts `(v:alice v:age 32)` locally and B later merges A's change set
- **THEN** both earlier values are retracted in A by cardinality replacement, and in B after the merge

### Requirement: Authorship survives sync
A change set SHALL carry the metadata statements of every origin transaction that asserted or retracted a statement in it, unless exported with `metadata: false`. The receiver SHALL store them with the foreign transaction as subject and SHALL write no row in its `tx` table for it. `tm:mergedFrom` SHALL relate a merged statement to its origin transaction, and evidence listing a statement's authors and sources SHALL include its origin transaction's.

#### Scenario: Which peer's agent wrote this
- **WHEN** B's transaction 41, with `sys:author v:agent7`, asserted `(2, 5)`, and A merges B's change set
- **THEN** in A the pattern `?r tm:mergedFrom ?t . ?t sys:author ?a` binds `urn:tiramemsu:tx:2.41` and `v:agent7` for that statement

#### Scenario: Metadata withheld
- **WHEN** B exports with `metadata: false` and A merges the change set
- **THEN** A holds `(2, 5)` and no statement about `urn:tiramemsu:tx:2.41`

### Requirement: Bookkeeping and derivations in sync
Change sets SHALL NOT carry tags or lineage statements. Equal derivations made independently by two origins SHALL both be kept, each falling with its own support.

#### Scenario: Tags stay local
- **WHEN** peers A and B both hold a live tag `baseline` and exchange change sets
- **THEN** both merges succeed and each peer's `baseline` is unchanged

#### Scenario: Independent derivations
- **WHEN** A and B each derive `(v:alice v:risk "high")` from the same supports, then sync
- **THEN** both peers hold two derived statements, and retracting one support retracts both

### Requirement: Peer sync on both backends
Peer sync (origin numbers, change sets, merge and the origin read policy) SHALL be available on both backends, SQLite and redb, with the same results: two files of different backends that exchange change sets SHALL converge to the same (canonical id, content, retracted) set as two files of one backend. Converting a peer between backends SHALL keep its origin number, registry, inherited ranges, `merged_from` rows and sync cursors.

#### Scenario: A fleet mixes backends
- **WHEN** a SQLite parent makes a redb fork a peer, both write, and they exchange change sets in both directions
- **THEN** both files hold the same set of (canonical id, content, retracted) triples, and a second exchange changes nothing

#### Scenario: Converting a peer keeps its identity
- **WHEN** a peer SQLite file is converted to redb and back
- **THEN** its origin number, registry, ranges, `merged_from` rows and cursors are unchanged

#### Scenario: Origin precedence on redb
- **WHEN** the same `sys:one` data is read through a view with `origin_precedence` on a redb file
- **THEN** SPARQL, Cypher and the Rust API return only the highest-ranked value, as on SQLite

### Requirement: Filtered export by graph
`export_changes` with a graph filter SHALL return the range `(since_t, last_t]` and exactly the statements and retractions of that range that are members of the named graphs, none of any other graph and none of the default graph. A closure that contains a statement outside the named graphs SHALL be excluded whole, and its ids SHALL be reported in `ChangeSet.excluded`, which is not part of the wire form. It SHALL behave the same on SQLite and redb.

#### Scenario: Owner-custody graph excluded
- **WHEN** a file holds graphs G1 and G2 and default-graph statements, and changes are exported for G1
- **THEN** the export contains the changes of G1 in the range and no statement of G2 or of the default graph

#### Scenario: Closure spanning two graphs
- **WHEN** a statement of G1 references a statement of G2 and changes are exported for G1
- **THEN** the whole closure is excluded, its ids are in `excluded`, and no statement of G2 is in the export

#### Scenario: Incremental cursor
- **WHEN** changes for G1 are exported from `since_t` and G1 changed twice in the range while G2 changed in between
- **THEN** the export covers `(since_t, last_t]` and contains exactly the two G1 events

### Requirement: Filtered export carries graph membership
A graph-filtered export SHALL carry the `sys:inGraph` rows that place each exported statement in a named graph of the set, so a receiver that merges it holds the statements in those graphs. A statement retracted together with its membership SHALL still belong to the graph for its retraction, and a statement whose membership was retracted on its own SHALL NOT.

#### Scenario: Membership travels
- **WHEN** a statement in G1 is exported for G1 and merged into a peer
- **THEN** the change set carries its membership row and the peer exports the statement for G1

#### Scenario: Retraction of a member travels
- **WHEN** a member of G1 is retracted within the range
- **THEN** the export for G1 carries the retraction

#### Scenario: Statement that left the graph
- **WHEN** a statement is moved from G1 to G2 within the range
- **THEN** the export for G1 does not carry it
