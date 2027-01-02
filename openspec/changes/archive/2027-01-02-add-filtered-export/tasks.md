## 1. Export

- [x] 1.1 Under a graph filter, a closure that reaches a statement outside the named graphs is excluded whole, and `ChangeSet.excluded` reports it (`crates/tm-core/src/merge.rs`).
- [x] 1.2 `excluded` stays off the wire form; decoding gives an empty list (`crates/tiramemsu/src/changeset.rs`).

## 2. Tests

- [x] 2.1 `crates/tiramemsu/tests/filtered_export.rs`: named graph only, spanning closure excluded and reported, incremental cursor; on SQLite and redb.
