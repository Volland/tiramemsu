## 1. Storage

- [x] 1.1 redb `seal_key` table with the destroy-once rule; layout bump and in-place upgrade; `convert` both ways.
- [x] 1.2 Key-row trait for `SealKeys` implemented by `SqlStore` and the redb session.

## 2. Engine

- [x] 2.1 Sealing on write in `crates/tm-store/src/engine` (sensitive check, data-subject walk, `seal_for`) and `erase_subject`; drop `reserved::check_backend_cannot_seal`.
- [x] 2.2 Decode through the key manager on redb snapshots; the sealed-value rewrite and native runner over redb.

## 3. Erasure guarantee

- [x] 3.1 Compaction after the erase commit and the byte-scan test on a redb file; failure when it cannot compact.
- [x] 3.2 Wrapped-key and external-provider tests on redb.

## 4. Documentation

- [x] 4.1 `lat.md/time-model.md#Erasure`, `lat.md/backends.md`; `tg check`, `tg ontology check`; `openspec validate add-redb-sealing`.
