## Context

On SQLite the guarantee is: the key row is overwritten inside the erase transaction, `secure_delete` zeroes freed content and a `wal_checkpoint(TRUNCATE)` removes the old page image, so a scan of the file and the WAL finds neither key nor plaintext (test `no_key_or_plaintext_is_left_in_the_file`). redb is copy-on-write: a commit writes new pages and the old ones stay in the file until reused.

## Decisions

### S1. Erasure compacts the file

After the erase commit the facade calls redb's compaction so no page of the previous B-tree version survives, then the same byte-scan test as on SQLite runs on the redb file. If the file cannot be compacted (a reader holds a snapshot), erasure waits or fails with a clear error rather than reporting success.

### S2. A key-encryption key does not make a stale page safe

With `key_encryption_key`, a stale page holds a wrapped key, but the key-encryption key is global: it unwraps the old copy as well. Only compaction (S1) or a key provider that holds keys outside the file makes erasure final. The docs say so; wrapped keys still keep a file or backup from opening without the key-encryption key.

### S3. The key manager is shared

`SealKeys` (`crates/tm-core/src/seal.rs`) already takes an `Executor` to fetch rows; it gains a trait for "fetch and put key rows" that `SqlStore` and the redb session implement.

## Risks

- Compaction rewrites the whole file: erasure is O(file size) on redb. Acceptable for an operator action; measured in the change.
- A long-lived reader blocks compaction.

## Open Questions

- Should erasure on redb be asynchronous (key destroyed at once, compaction scheduled)? The key is gone from the live tree immediately; only old pages linger, so the guarantee holds against anyone without the old file image.
