## Context

`add-memory-fork` gives each fork a `parent` lineage row: the parent's UUID, `fork_t`, `base_t`, and the high-water marks `hw_stmt`, `hw_node`, `hw_bnode`. Below the marks, the child's ids are the parent's ids, because the child is a copy. Above them, the child and the parent allocate independently, so equal numbers name different things. `base_t` is the child transaction after which the fork's own work starts: `fork_t` for an ordinary fork, and the fork's revert transaction for a fork made at a checkpoint (`add-memory-fork` F7).

`add-memory-checkpoints` already has the two building blocks: a net diff read from the event indexes, with a content mode that sees through `sys:restoredFrom` chains (`lat.md/checkpoints.md#Diff Reads Only The Changed Rows`), and a references-first restore with an eid map (`#Revert Retracts Then Restores`). Merge-back is a diff read from the child and a restore-like write into the parent.

Terms are file-local dictionary ids, so values travel by content, never by term id.

This design was revised on 2026-12-04 after an architecture review for agent use (`lat.md/branching.md`, D78–D86). The review looked at how agents use branches in practice: many short sandboxes merged into one parent, a reviewer who is not present when the agent finishes, consolidation agents whose work is mostly corrections, and one agent whose contribution later has to be removed. The revised decisions are marked *(revised)* and the new ones *(new)*.

## Goals / Non-Goals

**Goals:**
- No origin number per fork; no rewritten row; the parent stays one gap-free history.
- A preview that is exactly what the apply does, and an apply that refuses to do anything the reviewer did not see.
- Repeated merge-backs of a long-lived child are incremental and idempotent.
- Nothing in the parent is replaced silently.
- Several forks of the same parent can be merged back in any order with the same live result.
- An agent can ask for a merge, learn why it needs review, and come back later; a reviewer can find the request without the agent's report.
- "Who learned this, and when" stays answerable in a query after the merge.
- One merge-back can be taken out again without undoing what came after it.

**Non-Goals:**
- Stable ids across files (sync), merging non-parents. Rebase is `add-memory-rebase`; it reuses B1–B5, so they are written as a replay into a target (the parent here).
- Entity resolution: two forks that each created a node for the same real thing bring two nodes. Named IRIs are values and need no resolution.

## Decisions

### B1. Reading the child's net change *(revised)*

Merge-back reads the child in one read snapshot. Let `c1` be the child's last transaction in that snapshot, or `opts.through` if given, and let `c0` be the cursor in the parent's `merge_cursor` row for the fork UUID, or `base_t` at the first merge-back. A writer may keep working in the child during the merge; its later transactions are simply not read.

The change is the child's diff from `c0` to `c1`, in statement mode, transient statements excluded, bookkeeping excluded. Bookkeeping is what checkpoints already leave out (tags, transaction metadata, `sys:restoredFrom` links and what stands on them) plus lineage statements: the child's records of its own forks and merge requests. The change splits into:

- **Inherited retractions:** removed statements with eid ≤ `hw_stmt`, or mapped in `merge_map`.
- **New statements:** added statements with eid > `hw_stmt` that are not in `merge_map`.
- **Restores in the child:** a new statement with a `sys:restoredFrom` chain ending in an inherited statement that is also among the removed ones, with equal content, cancels both (content-mode rule of D55). A child that tried something and reverted it therefore merges as nothing.

A statement the child restored at or before `base_t` (the revert of a fork made at a checkpoint) stands for the inherited statement at the end of its `sys:restoredFrom` chain wherever a later child statement refers to it.

### B2. Id mapping *(revised)*

Ids ≤ the marks are kept. New ids are minted in the parent in ascending child order, which is references-first because a statement is always younger than what it references. The map is stored in `merge_map(fork TEXT, kind INTEGER, child_id INTEGER, parent_id INTEGER, PRIMARY KEY (fork, kind, child_id))`, append-only. A child-new statement that is already mapped is not inserted again; a later child retraction of it retracts the mapped parent statement.

Nodes and blank nodes created in the child follow the same rule. Named IRIs need no mapping: they are values.

**Content the parent already holds (D83).** Assert is idempotent over content and overlapping valid time (`statement-lifecycle`), and merge-back keeps that rule: a child-new statement whose content is live in the parent is not inserted. Its child id is mapped to the existing parent statement, it is listed in `existing`, and it still gets a provenance row (B6), so the parent records that a second source found the same fact. This is the common case when several agents are sent to learn about the same thing; without the rule the report would hide it, and with a blind insert the parent would hold the fact twice.

**Resolving child ids.** `View::resolve_merged(fork, iri)` maps a skolem IRI of the child to the parent statement, node or blank node through `merge_map`, so an agent that keeps working in the parent can translate the citations it made in the fork. When the merged fork is the result of a rebase, merge-back also writes the composed rows for every earlier fork in its `rebase_map`, so an id from before the rebase resolves in the parent without the fork files.

### B3. Applying in one parent transaction *(revised)*

Order: tag (B8), retractions of inherited and mapped statements, then insertions, then `derive` calls for derived statements, then embeddings, provenance (B6) and lineage. Retracting first frees `sys:one` and `sys:unique` slots the child freed, as revert does.

- **Retraction of a statement already retracted in the parent:** no-op, reported as `already_retracted`.
- **Late arrival (D68).** A merged statement is a late arrival when one of its referents (subject, object or support) is live in the child at `c1` but is not live in the parent after the merge's retractions. It is inserted, then retracted with kind `Cascade` in the same transaction; the date guards allow it. The comparison with the child matters: a `sys:supersedes` link names a statement that is retracted in the child too, so it is not a late arrival and is inserted live, as supersede itself writes it.
- **Valid time** is copied; transaction time is the merge transaction.
- **The parent's schema governs.** Value types, uniqueness and cardinality are those the parent declares at the merge, including declarations the merge itself brings.

Two cases that the first design let pass without a word are now reported, because both lose or duplicate another writer's work:

- **Layers lost.** A child retraction (most often a supersede) of an inherited statement cascades in the parent to dependents the child never saw: layers, references and derivations asserted in the parent after the fork. A supersede inside one file replays every layer onto the new statement; across a fork it cannot, because the child's replay did not know them. They are retracted with kind `Cascade` and listed in `layers_lost`, apart from the ordinary `cascaded`.
- **Divergent correction.** The child superseded an inherited statement that the parent also retracted after the fork. The retraction is a no-op, and the child's replacement is inserted beside whatever the parent put in its place. It is listed in `conflicts` with kind `DivergentCorrection`, naming the child's replacement and, when the parent superseded too, the parent's.

### B4. Cardinality and uniqueness (D67) *(revised)*

Merge-back inserts without cardinality replacement. The only parent statements a merge-back retracts are the ones the child retracted (B1), their dependents, and those a `PreferChild` policy names.

This is simpler than the first design, which let an inserted `sys:one` value replace "inherited" parent values as an ordinary write would. That rule was either empty or wrong. If the child replaced an inherited value, the replacement is already in the child's diff as a retraction of kind `Cardinality`, and B3 applies it. If the child still holds the inherited value live beside its own, the child did not replace it. The one way to get there is a rebase that kept both values (`add-memory-rebase` R3) and was never resolved; under the old rule its merge-back would have retracted the parent's value, which is exactly the silent replacement D67 forbids.

After the retractions, every live parent value of a `sys:one` predicate that overlaps an inserted value for the same subject is a conflict, whether it was asserted after the fork or carried unresolved from a rebase:

- `KeepBoth`: both stay live and are listed in `conflicts`.
- `PreferParent`: the child's value is inserted and immediately retracted with kind `Cardinality` (kept in history, not live), and the conflict is reported as resolved.
- `PreferChild`: the overlapping parent values are retracted with kind `Cardinality`.

`sys:unique` clashes fail the apply with `MergeConflictUnresolved` under `KeepBoth`, carrying the clashing statements, and follow the preference otherwise.

**Sibling forks commute.** Under `KeepBoth`, with no `sys:unique` clash, merging forks A then B of the same parent leaves the same live content as B then A: insertions do not replace, retractions are idempotent, and late arrivals depend only on the final retraction set. A property test checks it. This is what makes "send five agents, merge what comes back" safe without choosing an order.

### B5. Derivations (D70) *(revised)*

A child statement with support links is merged through `derive(content, remapped supports)`. If the parent returns `Existing(D)`, the child id is mapped to `D` and nothing is inserted. Supports retracted in the parent make the derivation a late arrival (B3).

`derived: Skip` leaves out every statement with support links, its links and its dependents, and counts them in `skipped`. It is for parents whose own rule sets are the authority: the merge brings the facts, and the parent's next materialization draws the conclusions from the merged state. The default stays `Carry`, because summaries written by an agent with `derive` have no program that could recompute them.

### B6. Provenance (D69, D84) *(revised)*

Tags of the child are not merged. Transaction metadata is not merged onto parent transactions, but it is no longer reduced to two text columns either.

- **`merge_source(eid, merge_t, op, fork, child_eid, child_t, child_instant)`**, append-only, one row per inserted, existing or retracted statement, written in the merge transaction. `op` is insert, existing or retract.
- **Source transactions.** For each child transaction that contributed, the parent writes the transaction's metadata statements onto the IRI `<urn:tiramemsu:fork:UUID/tx/N>`: `sys:author`, `sys:source`, `sys:reason` and any user predicate, with their original objects. They are bookkeeping, written idempotently (a second merge-back that meets the same child transaction adds nothing). A user write with a subject under `urn:tiramemsu:fork:` fails with `ReservedNamespace`, so provenance cannot be forged.
- **`tm:mergedFrom`**, a virtual predicate from a statement to its source transaction IRI, read from `merge_source` like `tm:txAdded` is read from the row. `?r tm:mergedFrom ?t . ?t sys:author ?a` answers "which agent learned this" in SPARQL, and Cypher gets `tiramemsu.mergedFrom(r)`.
- **`View::merge_source(eid)`** returns the rows. It follows `sys:supersedes` and `sys:restoredFrom` links back to a statement that has rows, so correcting a merged fact in the parent does not lose where it came from.
- **Evidence.** Wherever evidence lists authors and sources of a statement (`View::conflicts`, recall), the authors and sources of its source transactions are listed too. Otherwise every merged fact would appear to be written by whoever pressed "merge".

*Why not two text columns:* agents tag their transactions with more than an author: a session, a model, a tool call, a task. A fixed pair of columns drops them, and a table that no query language can read cannot be used in a trust rule. *Why not a layer statement per merged statement:* it would double the rows of every merge; the virtual predicate costs none.

The merge transaction itself gets `(<urn:tiramemsu:fork:UUID> sys:mergedBack tx:<t>)`, so the fork lists as merged, and `sys:mergeApproval` with `"auto"` or `"reviewed"` (B7). A statement the child holds through a rebase already has a `merge_source` row in the child; merge-back copies that row's original fork, transaction and instant, and its source transaction statements, so provenance names the first writer (`add-memory-rebase` R7).

### B7. Preview, approval and policy (D71, D78, D79) *(revised)*

`preview_merge_back` is the apply inside a dry-run transaction, as `preview_revert` and `preview_bundle` are; failures go into the report.

**Approval is bound to a digest (D78).** The first design promised that preview equals apply "with no parent write in between". That is not enough for a review: the reviewer looks at a preview, and before the apply the agent commits more to the child, or another merge changes what this one would cascade. The apply would then do something nobody reviewed.

The report therefore carries `through` (the child transaction `c1`) and `digest`: SHA-256 over a canonical encoding of the fork UUID, `c0`, `c1`, the options that change the outcome, and the effects in order (each insertion, existing match, retraction, cascade, lost layer, late arrival and conflict, by child id or inherited id and content, never by a minted parent id). `merge_back` with `expect: digest` computes the same digest from what it is about to commit and fails with `PreviewStale`, writing nothing, when they differ. A parent write that does not change the effects leaves the approval valid, so a busy parent does not make every approval stale. Reviewer applies (CLI, bridge) require `expect` unless the preview is clean under the policy; `merge_back_if_clean` runs the preview and the apply under one writer lock and needs none.

**The policy is the parent's (D79).** `MergePolicy` is a value the host passes, or the MCP server reads from its configuration. It is never an argument an agent supplies, and neither is `on_conflict`: through MCP the conflict policy is always `KeepBoth`.

| Field | Default | A preview needs review when |
| --- | --- | --- |
| `auto_apply` | `false` | always, if `false` |
| `scope` (graphs, predicates) | none | a change touches a statement outside the scope (`OutOfScope`) |
| `max_changes` | 10 000 | insertions + retractions + cascades exceed it (`TooLarge`) |
| `max_behind` | none | the parent committed more than this many transactions since the fork (`Stale`) |
| `max_corrections` | 0 | more inherited statements are corrected than this (`RetractsParent`) |

A **correction** is an inherited statement the child retracted with kind `Supersede` or `Cardinality` whose replacement arrives in the same merge. Any other retraction of a parent statement always needs review. This settles the open question of the first design: a consolidation or clean-up agent can be allowed a bounded number of corrections, and an agent can never delete parent facts unreviewed. A retraction of a statement the same fork merged earlier is the fork's own work and needs no review unless it cascades into parent statements.

`review_reasons` lists every reason with a count: `Conflict`, `CheckFailure`, `RetractsParent`, `CascadesIntoParent`, `LayersLost`, `OutOfScope`, `TooLarge`, `Stale`, `Expired`. `clean` is true when the list is empty. The reasons are for the agent as much as for the reviewer: an agent told `TooLarge` can merge in parts (B12), and one told `Stale` can rebase.

`max_behind` is a proxy. The store cannot know which parent facts a fork read, so it cannot tell that a fork's conclusions rest on facts the parent has since dropped, unless they are linked as supports. Counting how far the parent moved is the cheap signal that the fork should be rebased first.

### B8. Tag before merge (D72) *(revised)*

Unless `tag_before: None`, the parent tags its previous transaction `merge-back/<label>/<t>`, where `<t>` is the merge transaction and `<label>` the fork's label, or the first eight characters of its UUID if it has none. Transaction numbers are unique, so the name cannot collide; the first design numbered merges per fork, which collides when a label is used again after a discard. A `revert_to` that tag retracts the merged statements; their `merge_map` rows remain, so the next merge-back sees them as mapped and retracted in the parent and does not insert them again. To bring them back, the reviewer reverts the revert.

### B9. Sealed values (after `add-crypto-shredding`)

Inherited sealed values compare by stored ciphertext and need nothing. Child-new sealed values are decrypted with the child's key and re-sealed under the parent's key for the subject. A subject the child erased is erased in the parent only with `propagate_erasure: true`; otherwise the merge reports it and the reviewer decides.

### B10. Merge requests (D80) *(new)*

A report that needs review is a return value. The agent that received it ends its session, and nothing in the parent says that a fork is waiting. The first design asked whether conflicts should be written down; the answer is to write down the request.

- `Db::request_merge_back(&child, note)` runs the preview and commits in the parent, as lineage, `(<fork> sys:mergeRequested "<digest>")` with the child transaction `through`, the note and the review reasons. It writes no belief. A newer request for the same fork replaces the older one.
- `forks()` lists the fork as `pending`; `Db::merge_requests()` lists pending requests, oldest first.
- The reviewer previews, then applies with `expect` set to the request's digest. If the fork or the parent moved in a way that changes the effects, the apply fails with `PreviewStale` and the request is listed as stale.
- `Db::decline_merge_back(fork, reason)` records `(<fork> sys:mergeDeclined "<reason>")`. The agent reads it with `fork_status`, fixes the work in the branch and asks again. A reviewer's "no, because" therefore reaches the agent the same way a "yes" does.

Conflicts need no record of their own: with `KeepBoth` both values are live, so `View::conflicts` finds them at any time, and its evidence names each value's source transaction (B6).

### B11. Undoing one merge-back (D85) *(new)*

`revert_to` the automatic tag undoes the merge-back and everything after it. With several agents merging into one parent, that is the wrong tool: taking out the second of five merges would take out the last three too.

`Tx::undo_merge_back(fork, merge_t)` is the inverse of one merge transaction:

- every statement that transaction inserted and that is still live is retracted with kind `Explicit`, and its dependents cascade, including later work that was built on it (grounded memory leaves no other choice);
- every statement that transaction retracted, including cascades and lost layers, is restored as revert restores (fresh eid, `sys:restoredFrom`), unless a referent is no longer live or a constraint refuses it; those are listed in `not_restored`.

It records `(<fork> sys:mergeUndone tx:<merge_t>)`. `merge_map` rows remain, so the undone statements are not inserted again by a later merge-back, exactly as after a revert. `preview_undo_merge_back` is its dry run. Undoing every merge of one fork, newest first, removes that fork's whole contribution; this is the answer to "this agent was wrong, or was fed poisoned input".

### B12. Partial merge-back (D86) *(new)*

`opts.filter` (graphs, predicates) merges only part of the child's change. As in sync change sets, a filter drops only whole closures: a selected statement comes with every child-new statement it references. Inherited retractions are selected by the retracted statement's graph and predicate.

A filtered merge-back does not advance the cursor. The next merge-back reads from the same `c0`, skips what `merge_map` already maps and what is already retracted, and applies the rest. A reviewer can therefore accept the plain facts today and leave the corrections for a second look, and an agent can split a `TooLarge` merge.

### B13. Reports an agent can read *(new)*

A merge of 10⁵ statements must not be returned whole to a model. Through MCP every list in a report is cut to `limit` entries (default 50) with its exact total, and the report adds per-predicate and per-graph counts. `conflicts`, `failures` and `review_reasons` are never cut below `limit`. The digest covers the whole change, not the part shown. The library and the bridge return full lists unless a limit is given.

## Risks / Trade-offs

- [Squash loses per-transaction structure] → `merge_source` and source transactions keep child transaction, instant and all metadata per statement; the child file stays until discarded.
- [Long merges hold the parent's writer] → the merge is one transaction by design (atomic review); benchmarked at 10⁴ and 10⁵ child changes; `max_changes` sends large merges to review, and a filter splits them.
- [A child reads a parent that moved on] → `behind` in `fork_status`, `max_behind` in the policy; concurrent values are conflicts, never silent replacements.
- [Ids of child-new statements differ between child and parent] → by design (squash); `resolve_merged` answers "which parent statement is child statement n".
- [A supersede across a fork drops the parent's newer layers] → reported as `layers_lost`, never clean; a rebase first shows the same loss in the branch, where the agent can re-add the layers.
- [Undo cascades into later work] → `preview_undo_merge_back` shows it first; `not_restored` lists what could not come back.
- [`tm:mergedFrom` touches both front ends and the native runner] → it follows the existing virtual-predicate path (`tm:txAdded`); the differential tests cover it.
- [Digest needs a hash] → SHA-256, the first use of a hash crate in the store; `add-signed-bundles` needs one too.

## Migration Plan

`merge_map`, `merge_cursor` and `merge_source` are created empty by the fork format if both changes ship together, else by the next free format number (SQLite) and layout (redb). No graph row changes.

## Open Questions

- Should merge-back carry the child's tags with a prefix (`<label>/<name>`) instead of skipping them?
- Should a supersede across a fork replay the parent's newer layers onto the child's replacement instead of reporting them lost? It needs the full old-to-new map of the child's supersede, which the store does not keep today (only the root pair survives, as the `sys:supersedes` link).
- Should a contribution to an existing statement (`existing`) also record a confirmation (`sys:confirmedBy`) in the parent, so that confirmation counts rise when several agents agree?
