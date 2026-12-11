## Dependencies

- `reserve-replica-id` (archived, implemented).
- `add-memory-fork` (lineage UUIDs, fork records, `SameIdentity`) and `add-memory-merge-back` (merge-back and sync must refuse each other's files; the insert path without cardinality replacement and the virtual predicate `tm:mergedFrom` are shared).
- Optional: `add-signed-bundles` for signed change sets. If `add-crypto-shredding` is archived first, rebase the `object-encoding` delta of this change on its "ObjectId layout" text.

## 1. Format and registry

- [x] 1.1 (SQLite format 9 done; the redb layout bump is left for a later change, see "Peer sync is SQLite only") SQLite format bump (next free number) and redb layout bump: `origin` with the file's own UUID row, `origin_range`, `merged_from(eid, origin, origin_t, origin_instant)`, `sync_peer(uuid, received_to_t, sent_to_t)`, `meta.origin = 0`; no graph row changes; older builds refuse the file; `convert` copies the new tables.
- [x] 1.2 `Db::make_peer(&child)` (design D1): checks lineage, assigns the next number, writes `sys:peerOrigin` in the parent and number, registry and inherited ranges in the child. Annotate with `@tg: implements:: [[openspec:memory-merge#Peers take origin numbers from their parent]]`.
- [x] 1.3 `Db::set_origin(n)` for files without lineage; errors `OriginConflict`, `OriginUnset`, `OriginsExhausted`. Annotate with `@tg: implements:: [[openspec:memory-merge#Origin registry]]`.

## 2. Identity

- [x] 2.1 Format- and registry-aware `ObjectId::check_origin`; canonical id mapping with inherited ranges (local 0 ↔ range origin or own number) on export and import. Annotate with `@tg: implements:: [[openspec:memory-merge#Canonical ids and foreign identity]]`.
- [x] 2.2 Skolem render and parse of `<origin>.<n>` for `stmt:`, `node:`, `bnode:`, `tx:` in `crates/tm-core/src/codec.rs`, SPARQL terms, Cypher `@id` and the native runner; local forms unchanged; own and inherited `<origin>.<n>` parse as local. Annotate with `@tg: implements:: [[openspec:memory-merge#Skolem IRIs for foreign ids]]`.

## 3. Change sets and merge

- [x] 3.1 `ChangeSet` and `export_changes(since_t, filter)` from the event log, references first, bookkeeping excluded, closure-preserving filters; JSON form `tiramemsu-changeset/1` (`ChangeSetFormat`). Annotate with `@tg: implements:: [[openspec:memory-merge#Incremental change sets]]`.
- [x] 3.2 `Tx::merge` in both engines (`crates/tm-core/src/engine/`, `crates/tm-store/src/engine/merge.rs`): union by canonical id, stored-content check (`MergeConflict`), earliest retraction with reported kind, local cascade, late arrivals inserted and cascaded, no cross-origin cardinality or uniqueness; `merged_from` rows; `sync_peer` cursor update; chunked application. Annotate with `@tg: implements:: [[openspec:memory-merge#Merge is union with earliest retraction]]`.
- [x] 3.3 `Db::preview_merge` as a dry run with a `MergePreview` report; commit-time check failures fail the merge without moving the cursor. Annotate with `@tg: implements:: [[openspec:memory-merge#Merge preview]]`.
- [x] 3.4 Exclude tags and lineage statements; keep independent derivations. Annotate with `@tg: implements:: [[openspec:memory-merge#Bookkeeping and derivations in sync]]`.
- [x] 3.5 Withhold sealed statements from change sets when sealing is present; compare stored ciphertext.
- [x] 3.6 Metadata statements of origin transactions in change sets, `metadata: false`; `tm:mergedFrom` over `merged_from`; origin authors and sources in evidence (design D10). Annotate with `@tg: implements:: [[openspec:memory-merge#Authorship survives sync]]`.
- [x] 3.7 `retracts_local` in the preview, `max_retracts_local`, `MergeRefused`, `tm sync apply --accept-retractions` (design D7). Annotate with `@tg: implements:: [[openspec:memory-merge#Retractions of local statements are shown and bounded]]`.
- [x] 3.8 Echo suppression for a named peer (design D6). Annotate with `@tg: implements:: [[openspec:memory-merge#A peer is not sent its own assertions]]`.

## 4. Cross-origin policies

- [x] 4.1 `ConflictQuery.cross_origin` and origin evidence in `View::conflicts`.
- [x] 4.2 View option `origin_precedence` for `sys:one` predicates as a visibility predicate on both backends and in the native runner. Annotate with `@tg: implements:: [[openspec:memory-merge#Cross-origin cardinality as read policies]]`.

## 5. Bindings

- [x] 5.1 JSON bridge `makePeer`, `setOrigin`, `exportChanges`, `previewMerge`, `merge`; Node and Python wrappers; `tm sync export|preview|apply`.

## 6. Tests

- [x] 6.1 Property test over three peers (a parent and two peer forks, plus one unrelated numbered file) with random asserts, retractions, supersedes and merges in random orders: the final sets of (canonical id, content, retracted) are equal; merging twice changes nothing; late arrivals converge.
- [x] 6.2 Identity: a statement cited as `urn:tiramemsu:stmt:2.5` resolves to the same content in every peer; a local `stmt:<n>` IRI cited before becoming a peer still resolves after; pre-fork statements keep the parent's origin in the child.
- [x] 6.3 Retraction from another origin cascades local layers (kind `cascade`); a locally retracted statement stays retracted when the change set has it live.
- [x] 6.4 `MergeConflict`, `MergeRefused`, `OriginConflict`, `SameIdentity`, `OriginsExhausted`; merge-back refuses a peer and `make_peer` refuses a merged-back fork, a rebased fork and a fork made at a checkpoint.
- [x] 6.5 Cross-origin `sys:one` conflict, `origin_precedence`, local `sys:one` assert retracting a foreign value and the retraction syncing back.
- [x] 6.6 Reference cycles merge; `merged_from` gives the original transaction and instant; preview equals apply; a constraint refusal leaves the cursor in place.
- [x] 6.7 Storage size of a merged store, both backends, with the scale harness.
- [x] 6.8 One `@tg: verifies::` comment directly above each scenario test.

## 7. Documentation

- [x] 7.1 `lat.md/branching.md` (mark D73 accepted), `lat.md/data-model.md#ObjectId#Origin Bits`, `#Nodes and Identity`, `#Fact Bundles`, `lat.md/time-model.md#Event Log`, `lat.md/storage.md`; a decision row in `lat.md/overview.md` closing the two open questions of `reserve-replica-id`; `tg check`, `tg ontology check`; `openspec validate add-memory-merge`.
