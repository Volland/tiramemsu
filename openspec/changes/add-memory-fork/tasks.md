# Tasks

## Dependencies

- `add-memory-checkpoints` (archived 2026-12-02).
- Erasure tasks (6.x) wait for `add-crypto-shredding`; mark their `implements` edges `{confidence: partial}` until then.

## 1. Format and identity

- [ ] 1.1 SQLite: a migration to the next free format creating `lineage` with the `self` row (design F1); `FORMAT_VERSION` bump; migration test that `triple`, `term` and `tx` are unchanged. Annotate with `@tg: implements:: [[openspec:memory-fork#Every file has an identity]]`.
- [ ] 1.2 redb: layout 2 with a `lineage` table, migrating layout 1 on open; keep the redb 4.4 fixture opening.
- [ ] 1.3 `convert` copies lineage rows; differential test across backends.
- [ ] 1.4 `Db::identity()`; errors `SameIdentity`, `ForkFailed`, `UnknownFork` with JSON bridge codes.

## 2. Fork

- [ ] 2.1 Platform clone (`clonefile`, `FICLONE`) with full-copy fallback, behind a small safe wrapper (no `unsafe` in the facade; use a vetted crate such as `reflink-copy`).
- [ ] 2.2 `Db::fork` (design F3): writer lock, durability step per backend, clone, write the child's identity and parent record, commit the parent's lineage transaction. Annotate with `@tg: implements:: [[openspec:memory-fork#Fork creates a copy with a new identity]]`.
- [ ] 2.3 Engine-owned `sys:forkedTo`, `sys:forkLabel`, `sys:forkExpires`, `sys:mergedBack`, `sys:discarded` in `vocab.rs` and `reserved.rs`. Annotate with `@tg: implements:: [[openspec:memory-fork#The parent records forks as history]]`.

## 3. Listing and lifecycle

- [ ] 3.1 `Db::forks()`, `Db::fork_status(child)` (design F4). Annotate with `@tg: implements:: [[openspec:memory-fork#Forks are listed with their state]]`.
- [ ] 3.2 `Db::discard_fork(uuid, delete_file)`.
- [ ] 3.3 `SameIdentity` check as a shared helper for merge-back and sync. Annotate with `@tg: implements:: [[openspec:memory-fork#Same identity is refused]]`.

## 4. Surfaces

- [ ] 4.1 JSON bridge `identity`, `forks`, `forkStatus`, `fork`, `discardFork`; Node and Python wrappers with typed results (mypy `--strict`).
- [ ] 4.2 `tm fork`, `tm forks [--orphans <dir>]`, `tm discard-fork`.
- [ ] 4.3 MCP `--fork-dir`, tools `fork` and `forks` (design F5). Annotate with `@tg: implements:: [[openspec:memory-fork#Agents fork only into the fork directory]]`.

## 5. Tests

- [ ] 5.1 `crates/tiramemsu/tests/fork.rs`, on both backends: one test per scenario of `memory-fork`, each with one `@tg: verifies::` comment directly above it.
- [ ] 5.2 Crash test: a fork interrupted between child identity and parent record is refused by merge-back as `UnknownFork`.
- [ ] 5.3 Benchmark: fork time and writer-lock time for 10⁵ and 10⁷ statements, clone versus full copy.

## 6. Erasure (after `add-crypto-shredding`)

- [ ] 6.1 `EraseReport.forks_holding_key` (design F6). Annotate with `@tg: implements:: [[openspec:memory-fork#Erasure reports forks holding a key]] {confidence: partial}` until sealing lands.

## 7. Documentation

- [ ] 7.1 `lat.md/branching.md` (mark D61, D63, D64 accepted), `lat.md/storage.md#Format Versioning` and `#redb Layout`, `lat.md/time-model.md#Checkpoints`, `lat.md/api.md`; site article; `tg check`, `tg ontology check`, `openspec validate add-memory-fork`.
