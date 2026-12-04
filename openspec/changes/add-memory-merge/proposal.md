# Memory sync over origin bits

Phase 2c of git-like memory, after `add-memory-fork` and `add-memory-merge-back`. Revised on 2026-12-03 (decisions D62, D68–D70, D73, D74 in `lat.md/branching.md`): this change is now **sync between long-lived peers only**. One-shot sandboxes merge back into their parent with `add-memory-merge-back`, which needs no origin number. Builds on `reserve-replica-id` (archived, implemented). Signing is the separate change `add-signed-bundles`, which this change can use but does not require. Revised again on 2026-12-04 for agent fleets (D88): transaction metadata travels with the statements it describes, so authorship survives a sync, and the preview lists apart the retractions of statements the receiving file wrote.

## Why

Some memories live side by side for a long time and must keep exchanging what they learn: an agent on a laptop and the same agent on a server, a team of agents with their own files, or a fork that never stops being a peer of its parent. For them, squash merge-back is wrong: it re-mints ids, so a statement cited by its skolem IRI in one file names nothing in the other, and changes cannot relay through a third file.

The data model is already a CRDT. Statement content never changes, eids are never reused, and a retraction only sets `t_ret` once, from NULL, so statements form a grow-only set with a once-only tombstone (a 2P-set): a merge is the union of statements plus the earliest retraction of each.

The obstacle was identity, and `reserve-replica-id` removed it: the payload of `NODE`, `BNODE`, `STMT` and `TX` ids is `(origin << 48) | counter` (`crates/tm-core/src/id.rs`, `ObjectId::origin`, `ObjectId::counter`); every file writes origin 0, and any non-zero origin is rejected today (`ObjectId::check_origin`). `add-memory-fork` adds the other half: every file has a UUID and every fork knows its parent and the id high-water marks at the fork.

Fact bundles (`crates/tm-core/src/bundle.rs`, `crates/tm-store/src/engine/bundle.rs`) move one belief with its evidence by minting fresh local ids: right for hand-offs, wrong for synchronization.

## What Changes

- **Origin registry.** A storage format bump (SQLite, the next free number; redb, the next layout) adds `origin(n INTEGER PRIMARY KEY, uuid TEXT NOT NULL UNIQUE, label TEXT, registered_t INTEGER NOT NULL)` and the `meta` row `origin` (this file's origin number, 0 until set). UUIDs are the lineage UUIDs of `add-memory-fork`.
- **Origin numbers come from the parent (D73).** `Db::make_peer(&child)` assigns the child the next free number in the parent's registry, records it as lineage history in the parent (`(<fork> sys:peerOrigin n)`), and writes the child's `meta.origin` and its **inherited ranges**: a list of `(kind, counter range, origin)` entries saying that ids up to the fork's high-water marks belong to the parent's origin (and, for a fork of a fork, to each ancestor's). A root file that never forked takes number 1 when it first makes a peer. `Db::set_origin(n)` remains for operator-managed fleets of unrelated files, once, before the first export.
- **Foreign ids keep their identity.** Local ids stay origin 0 on disk. A local id's canonical form is `(origin of its inherited range, counter)` if a range covers it, else `(meta.origin, counter)`. A foreign statement, node or blank node is stored with its own origin; an incoming id whose canonical origin is this file's maps back to origin 0. Format-gated: files of this format accept registered non-zero origins; allocation stays origin 0.
- **Skolem form.** Foreign ids render and parse as `urn:tiramemsu:stmt:<origin>.<n>` (likewise `node:`, `bnode:`, `tx:`). Local ids keep `urn:tiramemsu:stmt:<n>`, so every IRI already cited keeps resolving; `stmt:<self>.<n>` also parses as local.
- **Transactions stay local.** `t` stays local and gap-free; a merge is one local transaction. Foreign transaction ids occur only as values. The original transaction and instant of each merged statement are kept in `merged_from(eid, origin, origin_t, origin_instant)`.
- **Merge semantics.** `Tx::merge(&ChangeSet)` inserts every statement whose canonical id is unknown, references resolved within the change set (so cycles merge too), and retracts every locally live statement the change set reports retracted, with the reported kind; local dependents cascade. A statement retracted locally stays retracted. A statement whose base is retracted locally is inserted and retracted with kind `Cascade` in the same transaction (D68). Same id with different stored content fails the merge with `MergeConflict`. Tags and lineage statements are not exchanged (D69).
- **Authorship survives (D88).** A change set carries the metadata statements of the origin transactions behind its statements, with the foreign transaction as their subject. `tm:mergedFrom` relates a merged statement to that transaction, as after a merge-back, and evidence lists the original authors and sources. `metadata: false` leaves them out.
- **Convergence, stated honestly.** The result is independent of merge order and repetition for files with the same commit-time checks. A merge that a file's own constraints reject fails as a whole and is reported; peers with different constraints can then differ, which the preview shows before anything is written.
- **Cross-origin policies.** A merge never enforces `sys:one` or `sys:unique` against another origin's statements; violations surface as conflicts: `View::conflicts` gains a `cross_origin` filter and reports each statement's origin. An opt-in view option `origin_precedence: [origin…]` resolves `sys:one` predicates at read time.
- **Derivations.** Equal derivations made independently by two origins both stay; each falls with its own support (D70: deduplication would depend on merge order).
- **Incremental sync.** `Db::export_changes(since_t, filter)` returns a `ChangeSet` (`tiramemsu-changeset/1` JSON) with source UUID, origin and range. `sync_peer(uuid, received_to_t, sent_to_t)` keeps cursors per peer. `Db::preview_merge(&ChangeSet)` runs the merge as a dry run; applying is a separate transaction that revalidates. The preview lists apart the retractions of statements this file originated, and `max_retracts_local` refuses a merge that carries more of them than allowed. With a peer named, the exporter does not send a peer its own assertions back.
- **Sealed values (after `add-crypto-shredding`).** Change sets withhold sealed statements, because keys differ between peers; content comparison uses stored ciphertext, so an erased and an intact copy of an inherited statement are equal (D74).
- **Surfaces.** JSON bridge `makePeer`, `setOrigin`, `exportChanges`, `previewMerge` (reads) and `merge` (op); Node and Python wrappers; `tm sync export|preview|apply`. No MCP tool (sync is an operator action).

## Capabilities

### New Capabilities

- `memory-merge`: origin registry, origin assignment from the parent, inherited ranges, foreign ids, skolem forms, change sets, merge semantics, preview, sync cursors and cross-origin read policies.

### Modified Capabilities

- `object-encoding`: "ObjectId layout" accepts registered foreign origins in files of the sync format.

## Impact

- **`crates/tm-core`:** `src/id.rs` (`check_origin` becomes format- and registry-aware; canonical id mapping with inherited ranges), `src/codec.rs` (`parse_skolem`/`skolem_iri` with `<origin>.<n>`), `src/value.rs`, new `src/merge.rs` (`ChangeSet`, export from the event log, merge planning), the SQL engine's merge in `src/engine/`, `src/conflict.rs` (`cross_origin`, origin evidence), `src/view.rs` (`origin_precedence`), `src/storage/` (format bump), `src/error.rs` (`MergeConflict`, `MergeRefused`, `OriginConflict`, `OriginUnset`, `OriginsExhausted`).
- **`crates/tm-store`, `crates/tm-redb`:** `Tx::merge` on the backend-neutral engine (`src/engine/merge.rs`), the new tables in redb, conversion of the registry, ranges, `merged_from` and `sync_peer`.
- **Facade (`crates/tiramemsu`):** `src/db.rs` (`make_peer`, `set_origin`, `export_changes`), `src/review.rs` (`preview_merge`), a `ChangeSetFormat` like `BundleFormat`.
- **Query front ends:** skolem parsing in `crates/tm-sparql/src/terms.rs` and Cypher `@id` resolution (`crates/tm-core/src/mapping.rs#Vocab#resolve_id`) accept the foreign forms; the native runner renders them.
- **Bindings:** `bindings/json`, Node, Python; `tm sync`.
- **Storage size:** foreign ids are 8-byte varints (about +5 bytes per occurrence over the row and its index entries: nine in SQLite, ten keys in redb), measured with the `add-scale-benchmarks` harness.
- **Docs:** `lat.md/branching.md`, `lat.md/data-model.md#ObjectId#Origin Bits`, `#Nodes and Identity`, `#Fact Bundles`, `lat.md/time-model.md#Event Log`, `lat.md/storage.md`.

## Non-goals

- Sandboxes merged once into their parent (`add-memory-merge-back`).
- Network transport, discovery or automatic replication; change sets are values the host moves.
- Merging volatile values, saved answers or derived indexes (rebuilt or caught up locally).
- Merging sealed values across files.
- Moving local layers when another origin superseded the statement they annotate (they cascade and are reported).
