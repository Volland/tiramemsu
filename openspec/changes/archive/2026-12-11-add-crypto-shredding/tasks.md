## 1. Format and keys

- [x] 1.1 Storage format bump: create `seal_key(subject, generation, key, provider_ref, created_t, destroyed_t)` with no-delete and destroy-once triggers; set `PRAGMA secure_delete`; no graph row changes; older builds refuse the file.
- [x] 1.2 `crates/tm-core/src/seal.rs`: AES-SIV encrypt/decrypt with the predicate as associated data, key generation, in-memory key cache with zeroize, `KeyProvider` trait, AES-KW wrapping for the KEK option; cargo feature `sealing` (default on) with `aes-siv` and `zeroize`.
- [x] 1.3 `OpenOptions::sealing`, `key_encryption_key`, `key_provider` in `crates/tiramemsu/src/db.rs`; `MissingCapability("sealing")` and `KeyUnavailable` errors.

## 2. Schema and sealing on write

- [x] 2.1 Accept `sys:sensitive true` (`engine/reserved.rs`); never-used check over history and permanence (`engine/schema.rs`); refuse the `sys:unique` combination.
- [x] 2.2 Seal literal objects of sensitive predicates in `engine/ops.rs#write` (data subject walk, never inline, `lex` = key id prefix + ciphertext); reject IRI and node objects and `TX`-rooted subjects.
- [x] 2.3 `Tag::Sealed` decoding in sealing-format files (`id.rs`, `codec.rs`, `term.rs`); no plaintext in term caches.

## 3. Erase

- [x] 3.1 `Tx::erase_subject(subject)`: overwrite or provider-destroy the key, set `destroyed_t`; post-commit `wal_checkpoint(TRUNCATE)` in the facade; `Value::Erased` decoding and rendering (SPARQL/bridge IRI `sys:Erased`, Cypher `null`).
- [x] 3.2 New key generation for a subject written after erasure.

## 4. Reads

- [x] 4.1 Constant equality on sealed values (option 2, decided 2026-12-11): `crates/tm-exec/src/sealed_query.rs` rewrites a pattern or `FILTER(?o = const)` on a sensitive predicate into a join with the sealed ids whose plaintext matches, found by decrypt-and-compare in Rust (restricted to a constant subject); range filters, functions and ordering on a sealed value are refused with `Unsupported`. No `tm_unseal` UDF.

## 5. Derived storage guards

- [x] 5.1 Text index never indexes `SEALED`; test that recall cannot find a sealed value and that `term_fts` holds no row for it.
- [x] 5.2 Bundles withhold sealed statements and their referencers; `View::bundle_with` reports withheld eids; JSON bridge `bundle` returns `withheld`.
- [x] 5.3 Saved answers: sealed result cells stored by reference; `SensitiveConstant` check on save; re-read after erasure shows `sys:Erased`.
- [x] 5.4 `set_volatile` refuses a sensitive key.
- [x] 5.5 Expose an `is_sealed(eid)` helper `Tx::set_embedding` calls to refuse embeddings of sealed statements (`SealedValue`); the erase transaction deletes the `embedding` rows of the erased subject's statements, through an exception to `embedding_no_delete` that only the erase transaction can use (decide the mechanism: trigger `WHEN` on a transaction-scoped erase marker, or drop and recreate the trigger inside the transaction); tests that no other path can delete an embedding.

## 6. Bindings

- [x] 6.1 JSON bridge `eraseSubject`, `sealKeyStatus`, open options `sealing`, `keyEncryptionKey`; Node and Python wrappers; MCP renders `sys:Erased`, no erase tool.

## 7. Tests

- [x] 7.1 Idempotent assert of the same sealed value; equality query with bound and unbound subject; range filter; annotation of a sensitive fact uses the fact's subject key.
- [x] 7.2 Erasure: after `erase_subject` and checkpoint, scanning the database file and WAL bytes finds neither the key nor any plaintext of the subject's values; statements, eids, times and history remain; values read as `sys:Erased`; tx metadata records the eraser.
- [x] 7.3 Flag rules: refused on a used predicate (history included), refused retraction, refused with `sys:unique`.
- [x] 7.4 Wrapped keys without the KEK give `KeyUnavailable` for sealed values only; external provider destroy and outage paths.
- [x] 7.5 Never-forget audit still passes; triggers reject deleting a `seal_key` row and a second update.

## 8. Forks (moved from `add-memory-fork` 7.1, D74)

- [x] 8.1 `EraseReport.forks_holding_key`: the parent's forks that are not discarded and whose `sys:forkedTo` transaction is before the destroying transaction. Annotate with `@tg: implements:: [[openspec:memory-fork#Erasure reports forks holding a key]]`.
- [x] 8.2 `tm erase <db> <subject> [--with-forks <dir>]`: erase in every listed fork of the directory that opens, report the forks that did not. One test per scenario, each with one `@tg: verifies::` comment.
- [x] 8.3 Mark D74 accepted in `lat.md/branching.md#Erasure Crosses Forks`.

## 9. Documentation

- [x] 9.1 `lat.md/time-model.md#Erasure` (implemented, options), `lat.md/data-model.md#ObjectId` and `#Predicate Schema`, `lat.md/storage.md`, roadmap M6 done; `lat check`; validate OpenSpec.
