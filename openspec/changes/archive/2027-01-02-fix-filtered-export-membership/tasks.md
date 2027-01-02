## 1. Export

- [x] 1.1 Membership rows of exported statements travel under a graph filter (`graph_scope`, `crates/tm-core/src/merge.rs`).
- [x] 1.2 A cascade-retracted member stays a member for its retraction; a statement that left the graph does not.

## 2. Tests

- [x] 2.1 `crates/tiramemsu/tests/filtered_export.rs`: membership travels and the receiver places the statement; retraction of a member travels; a statement that left the graph does not leave through it; SQLite and redb.
