## 1. Storage

- [ ] 1.1 redb layout bump: tables `origin`, `origin_range`, `merged_from`, `sync_peer`, `meta.origin = 0`; in-place upgrade of layout 3 files; `convert` both ways (`crates/tm-redb`, `crates/tm-store/src/copy.rs`).
- [ ] 1.2 `ReadStore` and `WriteStore` methods for the registry, ranges, `merged_from` and cursors, on `MemStore`, `RedbStore` and `SqlStore`.

## 2. Engine

- [ ] 2.1 `export_changes` over `ReadStore` in `crates/tm-core/src/merge.rs`; SQLite through `SqlStore`.
- [ ] 2.2 `Tx::merge` in `crates/tm-store/src/engine/merge.rs` and the trait method on `TxOps`; the SQL engine's merge delegates to the same code or is deleted after 2.3.
- [ ] 2.3 Differential test: the random fleet of `memory_merge.rs` over every backend pair.

## 3. Facade and policy

- [ ] 3.1 `make_peer`, `set_origin`, `export_changes[_for]`, `merge`, `preview_merge`, `sync_peers`, `origin` and the origin context on both writers; remove `sync_write` and the redb refusal.
- [ ] 3.2 `origin_precedence` on redb (`View::selects`) and the native runner; test that SPARQL, Cypher and the Rust API agree on both backends.
- [ ] 3.3 `tm make-peer`, `tm set-origin`, `tm sync` and the bridge ops on a redb file.

## 4. Documentation

- [ ] 4.1 `lat.md/backends.md`, `lat.md/branching.md#Peers Exchange Change Sets`, `lat.md/storage.md`; `tg check`, `tg ontology check`; `openspec validate add-redb-peer-sync`.
