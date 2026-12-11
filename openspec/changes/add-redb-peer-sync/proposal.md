# Peer sync on redb

Follow-up of `add-memory-merge` (archived 2026-12-11), which implemented peer sync on SQLite only. A redb file answers `Unsupported` to every sync operation (requirement "Peer sync is SQLite only"). This change gives the redb layout the same operations, so a fleet can mix backends.

## Why

The two backends hold one logical database and convert losslessly (`lat.md/backends.md#Same Logical Database`). A fleet whose peers are one SQLite file and one redb file cannot sync today, and a redb file cannot become a peer, so converting a peer to redb is refused.

## What Changes

- **redb layout bump.** Four tables beside the graph: `origin` (number to UUID), `origin_range`, `merged_from` and `sync_peer`, and the `meta.origin = 0` row; `convert` copies them in both directions; layout 3 files upgrade in place on open without touching a graph row.
- **Storage traits.** `ReadStore` gains `origins`, `origin_ranges`, `merged_from_rows` (the default stub exists) and `sync_peers`; `WriteStore` gains the matching inserts and the `sync_peer` upsert; `MemStore`, `RedbStore` and `SqlStore` implement them.
- **One export and one merge over the traits.** `export_changes` (`crates/tm-core/src/merge.rs`) and `Tx::merge` (`crates/tm-core/src/engine/merge.rs`) are SQL today. They move onto `ReadStore` and the backend-neutral engine (`crates/tm-store/src/engine/merge.rs`), so SQLite and redb run the same code; the SQL versions are deleted after the differential test passes.
- **Facade.** `Db::make_peer`, `set_origin`, `export_changes`, `merge`, `preview_merge`, `sync_peers` and `origin_context` stop using `sync_write` and `read_committed` with a raw `Executor` and go through the writer and snapshot of either backend; the origin scope is entered around redb reads and writes as it is around SQLite ones.
- **Read policy.** `View::with_origin_precedence` is a SQL predicate today. On redb it becomes a visibility check in `View::selects` and the native runner, which also settles whether native regions honour it on SQLite.

## Impact

`crates/tm-core` (store traits, `merge.rs`, `engine/merge.rs`, `sync.rs`), `crates/tm-store` (engine, `mem.rs`, `copy.rs`), `crates/tm-redb` (tables, store, layout), `crates/tiramemsu/src/sync.rs`, `src/db.rs`, `src/view.rs`, `crates/tm-native`; `lat.md/backends.md`, `lat.md/branching.md`, `lat.md/storage.md`.
