# Crypto-shredding on redb

Follow-up of `add-crypto-shredding` (archived 2026-12-11), which seals values and destroys keys on SQLite only. `sys:sensitive` is refused on a redb file (`reserved::check_backend_cannot_seal`) and a redb file never holds a `SEALED` term.

## Why

Erasure is the one legal requirement the store has (right to be forgotten). A deployment on redb has no way to hold personal data that can be erased without rewriting history.

## What Changes

- **Key table and destruction.** A `seal_key` table in the redb layout with the destroy-once rule, and a key destruction that is real on a copy-on-write file: the key bytes are overwritten, the erase commit is durable, and the file is compacted so the pages that held the old bytes are rewritten (redb has no WAL and no `secure_delete`).
- **Sealing in the storage-trait engine.** `crates/tm-store/src/engine` gains sealing on write (`seal_for`, the sensitive-predicate check, the data-subject walk) and `erase_subject`, as `crates/tm-core/src/engine/seal.rs` has for SQL.
- **Reads.** `decode` unseals through the key manager; the native runner and the planner's sealed-value rewrite (`crates/tm-exec/src/sealed_query.rs`) work over a redb snapshot.
- **Convert.** Converting between backends carries sealed terms and keys unchanged; a build without sealing refuses a file that has them.

## Impact

`crates/tm-redb`, `crates/tm-store`, `crates/tm-native`, `crates/tm-exec`, `crates/tiramemsu/src/db.rs`; `lat.md/time-model.md#Erasure`, `lat.md/backends.md`.
