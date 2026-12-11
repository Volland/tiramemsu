## Context

`reserve-replica-id` split the payload of allocated ids into a 12-bit origin and a 48-bit counter, bounded the counters at 2⁴⁸ − 1, and made format 1 reject every non-zero origin (`lat.md/data-model.md#ObjectId#Origin Bits`). It deferred two questions: whether `TX` carries an origin, and the skolem form for foreign ids.

Since this change was first written (2026-10-10), the store gained a second backend (redb, `lat.md/backends.md`), a backend-neutral transaction engine (`crates/tm-store/src/engine/`) beside the SQL one (`crates/tm-core/src/engine/`), checkpoints (`lat.md/checkpoints.md`), derived beliefs (`lat.md/derived-beliefs.md`) and, proposed, forks with identity and lineage (`add-memory-fork`) and squash merge-back (`add-memory-merge-back`). This revision (2026-12-03) narrows the change to peer sync and closes the gaps the branch-and-merge review found (`lat.md/branching.md`). A second review on 2026-12-04, for agent fleets, added D10 and D11 and revised D1, D6 and D7 (D88 in `lat.md/branching.md`): who wrote a fact must survive a sync, and a peer that retracts other peers' facts must be visible before the merge.

The event log is a view over the statement rows (`lat.md/time-model.md#Event Log`): one assert row at `t_add` per statement and one retract row at `t_ret` with `ret_kind`. Fact bundles move values with bundle-local ids; `Db::preview_bundle` runs an import as a dry run. `View::conflicts` lists overlapping distinct values with attributed evidence.

## Goals / Non-Goals

**Goals:**
- One canonical name per statement across every peer that holds it, without rewriting a stored id.
- A merge whose result does not depend on order or repetition, for peers with the same constraints.
- Incremental exchange with a preview before anything is written.
- No origin number spent on a file that never syncs.

**Non-Goals:**
- Sandboxes (merge-back), transport, discovery, conflict resolution by the store, merging derived state.

## Decisions

### D1. Origin 0 means "this file"; numbers come from the parent (revised, D73)

Each file keeps its local ids at origin 0 forever. A file becomes a peer by receiving an origin number `meta.origin = n` once.

- **From the parent:** `parent.make_peer(&child)` requires that the child is the parent's fork (`add-memory-fork` lineage), was never merged back, and that the parent has an origin (a root without one takes 1 first; a fork without one must become its own parent's peer first, else `OriginUnset`). It takes the next free number in the parent's registry, writes `(<fork> sys:peerOrigin n)` in the parent, and writes in the child `meta.origin = n`, the registry rows of every known origin, and the child's inherited ranges.
- **Inherited ranges:** `origin_range(kind, hi, origin)`: local ids of `kind` with counter ≤ `hi` are canonically `(origin, counter)`. The child copies its parent's ranges and adds `(kind, hw_kind, parent origin)` from the fork record. A local id above every range is `(meta.origin, counter)`.
- **Numbers are never reused.** When the parent's registry reaches 4 095, `make_peer` fails with `OriginsExhausted`.
- **Unrelated files:** `set_origin(n)` still lets an operator number files that share no lineage; it works once, before the first export.
- **Merge-back and sync do not mix:** a fork that was merged back cannot become a peer (its merged statements already carry parent-minted ids), and a peer is not merged back (`add-memory-merge-back` refuses files with `meta.origin ≠ 0`).
- **Neither do rebase or a start in the past:** a rebased fork is refused (`ForkRebased`), and so is a fork made at a checkpoint (`add-memory-fork` F7). Such a fork begins with a revert, and as a peer it would export that revert, so its parent would retract everything it learned since the checkpoint.

The registry maps numbers to lineage UUIDs; a known number with a different UUID fails with `OriginConflict`, and two files with the same UUID fail with `SameIdentity` (`add-memory-fork`).

*Alternatives:* operator-assigned numbers for every file (the first design; a copied file would claim pre-fork ids as its own origin and duplicate the shared history); a number per fork (exhausts 4 095 numbers with sandboxes); a UUID inside every id (no room in 60 bits).

### D2. Skolem IRIs: `<origin>.<n>` for foreign, unchanged for local

Foreign ids render as `urn:tiramemsu:stmt:<origin>.<n>` (and `node:`, `bnode:`, `tx:`). Local ids keep `urn:tiramemsu:stmt:<n>`, so every IRI already stored, cited or sent stays valid; `stmt:<self>.<n>` parses to the same local id, and in a peer with inherited ranges `stmt:<ancestor>.<n>` parses to local `n` when a range of that ancestor covers `n`. The decimal form with the origin folded into the number stays rejected.

### D3. `TX` origins occur only as values

The `tx` table and `t` stay local and gap-free; a merge is one local transaction, and merged statements have `t_add` = that `t`. A foreign transaction never gets a row in `tx`; it occurs as a value: as the object of a confirmation, and as the subject of the metadata statements that D10 exchanges. The original transaction and instant per merged statement go into `merged_from`.

### D4. Union by canonical id, earliest retraction, content check

For each statement in a change set: unknown id → insert with its content and valid time; known id with equal stored content → nothing; known id with different stored content → `MergeConflict`, nothing written. Stored content is compared, so a sealed value compares by ciphertext. For each reported retraction: locally live → retract with the reported kind and cascade local dependents with kind `cascade`; locally retracted → unchanged.

**Late arrivals (new, D68):** an inserted statement whose referent is retracted locally (or retracted in the same change set) is inserted and retracted with kind `Cascade` in the same transaction. Without this rule a peer that received the retraction first would refuse the statement and the peers would diverge.

The set of (canonical id, content, retracted) is the same for any order and number of merges among peers with equal constraints, which a property test checks over three files.

### D5. Cross-origin cardinality is a read policy

A merge never applies `sys:one` or `sys:unique` across origins; local writes keep enforcing them against the union. Violations created by merges are listed by `View::conflicts` with `cross_origin: true` and each statement's origin. `origin_precedence` hides, for `sys:one` predicates, every value whose origin ranks below another overlapping value's origin for the same subject; it is a visibility predicate, so SPARQL, Cypher, the Rust API and the native runner agree.

### D6. Change sets come from the event log

`export_changes(since_t, filter)` reads events with `since_t < t ≤ last_t` and emits, references first, every asserted statement with its canonical id, content, valid time and origin time, and every retraction with its kind. Statements of any origin are included, so changes relay. Tags and lineage statements are excluded; transaction metadata follows D10. With a peer named, the exporter adds referenced statements not yet sent to that peer, and leaves out assertions whose canonical origin is that peer: the peer wrote them and holds them, so sending them back is only bytes. Retractions of the peer's statements are always sent. A `filter` (graphs, predicates) may only drop whole closures: a statement is exported only with everything it references, so a filtered change set never fails at merge.

### D7. Preview is a dry run of the real merge

`preview_merge` is `Tx::merge` in a dry-run transaction, with the report structure of `preview_bundle`: inserts, retractions, local cascades, late arrivals, check failures reported rather than raised, origins that would be registered, burned ids. Applying is an ordinary transaction that revalidates.

The report lists apart, as `retracts_local`, the retractions of statements this file originated, with their local cascades. In a fleet of agents one confused or poisoned peer can retract what every other peer wrote, and a 2P-set spreads a retraction to everyone and can never take it back. The union rule cannot refuse such a retraction without diverging, so the defence is to show it before it is applied: `MergeOptions.max_retracts_local` (default unlimited in the library, 0 in `tm sync apply` unless `--accept-retractions` is given) fails the merge with `MergeRefused`, writing nothing and leaving the cursor in place.

### D8. Constraints may refuse a merge (new)

Commit-time schema, Datalog and ELPI checks run on the merge transaction. A failure fails the whole merge, and the cursor does not advance. Convergence is therefore guaranteed among peers with the same constraints; peers with different constraints can differ, and the preview shows the refusal before anything is written.

### D9. Derivations stay separate (new, D70)

Two origins that derive the same conclusion over the same supports produce two statements with different canonical ids. Both stay, and each falls with its own support. Collapsing them would need a choice of survivor that depends on what each peer has seen.

### D10. Transaction metadata travels; tags and lineage do not (new, D88)

The first revision excluded all bookkeeping from change sets. For tags and lineage that is right: tag names are unique per file and lineage describes one file's forks. For transaction metadata it throws away the answer to "which agent wrote this": after a sync every foreign statement would be attributed to the local transaction that merged it, and its author to whoever ran the sync.

Metadata statements are ordinary statements whose subject is a transaction. A change set therefore carries, for each origin transaction that asserted or retracted a statement in it, that transaction's metadata statements (`sys:author`, `sys:source`, `sys:reason`, user predicates), with the subject in canonical form. In the receiving file the subject is the foreign transaction value `tx:<origin>.<n>` (D3), so nothing is written about a local transaction and no second clock appears. They merge by the union rule like any statement and relay like any statement.

The virtual predicate `tm:mergedFrom` (`add-memory-merge-back` B6) relates a merged statement to `tx:<origin>.<origin_t>` from `merged_from`, so `?r tm:mergedFrom ?t . ?t sys:author ?a` reads the same after a merge-back and after a sync. Evidence in `View::conflicts` and recall lists those authors and sources.

`export_changes` takes `metadata: false` for hosts whose transaction metadata must not leave the file (a reason that quotes a prompt, for example).

### D11. What converges and what stays local (new)

Convergence is stated over (canonical id, content, retracted). Three things are local by design and may differ between converged peers: the transaction and instant at which a peer learned of a statement or its retraction; the retraction kind when two peers retracted the same statement independently (each keeps its own, and the earliest retraction rule keeps a retraction once made); and bookkeeping that is not exchanged. Queries over `t_add`, `asOf` and retraction kinds are therefore answers about one peer's history, not about the fleet.

## Implementation notes (2026-12-11)

What the first implementation does differently from the text above, so the change can be archived honestly:

- **SQLite only.** The sync tables, `Tx::merge`, `export_changes` and the origin policy exist for SQLite (format 9). A redb file answers `Unsupported` (requirement "Peer sync is SQLite only"); the redb layout bump and `crates/tm-store/src/engine/merge.rs` are left for a follow-up change, as for crypto-shredding.
- **Registered origins are accepted through a per-operation scope.** `ObjectId::check_origin` and the skolem parse and render are context-free, so the facade enters a thread-local `OriginContext` (own number, registry, inherited ranges) around every read and write instead of threading a registry through about 35 call sites. Inside it a registered foreign origin is accepted and own or inherited ids map back to local ones.
- **The decimal form with the origin folded in** (`stmt:281474976710661`) names the same id as the dotted form, so it is accepted exactly where the dotted form is, and rejected everywhere else, as before. The prose "SHALL remain rejected" holds for files with no registered origin.
- **Change sets include the statement a retraction names**, with its closure, even when the statement was asserted before the range, so the receiver never sees a retraction of an unknown id and the result does not depend on order.
- **`origin_precedence` is a SQL predicate on live views** (`scan_predicates`), so it covers SPARQL, Cypher and the Rust read API that go through SQL planning. Whether regions routed to the native LFTJ or path operators honour it has not been checked; as-of and history views ignore it.
- **Storage cost** measured on SQLite: about 78 bytes per merged statement over the same statement written locally (3 000 statements), mostly the `merged_from` row.

## Risks / Trade-offs

- [Two files with the same number] → `OriginConflict` at the first merge that sees both UUIDs.
- [4 095 numbers] → only peers take one; sandboxes use merge-back; `OriginsExhausted` is explicit.
- [Foreign ids cost 8-byte varints] → only merged rows pay; measured with the scale harness on both backends.
- [Cross-origin violations are visible as duplicates] → by design; `conflicts` and `origin_precedence`.
- [Local layers on a statement superseded elsewhere are cascaded, not moved] → reported in `MergeReport.cascaded`.
- [Large change sets hold the writer] → chunked change sets, each chunk one atomic transaction, the cursor advancing per chunk.
- [A change set that the receiver's constraints refuse blocks every later change from that peer] → the cursor does not move (D8), so the block is visible in `sync_peer` and in the preview; the fix is a write on either side. See the open question.
- [A peer retracts what others wrote] → `retracts_local` in the preview and `max_retracts_local` (D7).
- [Metadata leaves the file] → `metadata: false` (D10).

## Migration Plan

One storage format bump (SQLite) and layout bump (redb) after `add-memory-fork`: creates `origin` (with the file's own UUID row), `origin_range`, `merged_from`, `sync_peer` and `meta.origin = 0`, and changes no graph row. Files that never become peers behave exactly as before. Older builds refuse migrated files. Bundles and merge-back keep working unchanged.

## Open Questions

- Should `origin_precedence` also apply to `sys:unique` (hide lower-ranked subjects holding the same value)?
- Should a later format widen the origin field for files that hold no high counters?
- Should a receiver be able to skip the closure of a statement its constraints refuse and take the rest of the change set? It would end the head-of-line block, at the price of a peer that knowingly holds less than the others; today the merge fails as a whole.
