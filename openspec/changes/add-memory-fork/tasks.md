# Tasks

## Dependencies

- `add-memory-checkpoints` (archived 2026-12-02).
- Erasure tasks (7.x) wait for `add-crypto-shredding`; mark their `implements` edges `{confidence: partial}` until then.

## 1. Format and identity

- [x] 1.1 SQLite: a migration to the next free format creating `lineage` (with `base_t`) and the `self` row (design F1); `FORMAT_VERSION` bump; migration test that `triple`, `term` and `tx` are unchanged. Annotate with `@tg: implements:: [[openspec:memory-fork#Every file has an identity]]`.
- [x] 1.2 redb: layout 2 with a `lineage` table, migrating layout 1 on open; keep the redb 4.4 fixture opening.
- [x] 1.3 `convert` copies lineage rows; differential test across backends.
- [x] 1.4 `Db::identity()`; errors `SameIdentity`, `ForkFailed`, `UnknownFork`, `LabelInUse`, `ForkHasUnmergedWork` with JSON bridge codes.

## 2. Fork

- [x] 2.1 Platform clone (`clonefile`, `FICLONE`) with full-copy fallback, behind a small safe wrapper (no `unsafe` in the facade; use a vetted crate such as `reflink-copy`).
- [x] 2.2 `Db::fork` (design F3): checkpoint outside a transaction, writer lock, WAL-empty check with bounded retry (SQLite), durable state (redb), clone under a temporary name, child identity and parent record, rename, the parent's lineage transaction. Annotate with `@tg: implements:: [[openspec:memory-fork#Fork creates a copy with a new identity]]`.
- [x] 2.3 Engine-owned `sys:forkedTo`, `sys:forkLabel`, `sys:forkExpires`, `sys:forkedAt`, `sys:mergedBack`, `sys:discarded` in `vocab.rs` and `reserved.rs`; lineage statements are bookkeeping for `revert_to` and `diff`. Annotate with `@tg: implements:: [[openspec:memory-fork#The parent records forks as history]]`.
- [x] 2.4 `ForkOptions.at`: revert in the clone as its first transaction, `base_t` (design F7). Annotate with `@tg: implements:: [[openspec:memory-fork#A fork can start from a checkpoint]]`.
- [x] 2.5 Label validation and uniqueness among live forks. Annotate with `@tg: implements:: [[openspec:memory-fork#Fork labels are safe names]]`.

## 3. Listing and lifecycle

- [x] 3.1 `Db::forks()`, `Db::fork_status(child)` (design F4). Annotate with `@tg: implements:: [[openspec:memory-fork#Forks are listed with their state]]`.
- [x] 3.2 `Db::discard_fork(uuid, opts)` with `delete_file` and `force`. Annotate with `@tg: implements:: [[openspec:memory-fork#Discard protects unmerged work]]`.
- [x] 3.3 `SameIdentity` check as a shared helper for merge-back, rebase and sync. Annotate with `@tg: implements:: [[openspec:memory-fork#Same identity is refused]]`.

## 4. Surfaces

- [x] 4.1 JSON bridge `identity`, `forks`, `forkStatus`, `fork`, `discardFork`; Node and Python wrappers with typed results (mypy `--strict`).
- [x] 4.2 `tm fork [--at]`, `tm forks [--orphans <dir>]`, `tm discard-fork [--delete] [--force]`, `tm prune-forks`.
- [x] 4.3 MCP `--fork-dir`, tools `fork` (label required) and `forks` (design F5). Annotate with `@tg: implements:: [[openspec:memory-fork#Agents fork only into the fork directory]]`.

## 5. Agents in branches

- [x] 5.1 MCP `branch` argument on every memory tool: a set of open forks keyed by UUID, resolution by label or UUID among live forks, `UnknownFork`, the branch echoed in every response, idle forks closed and reopened. Annotate with `@tg: implements:: [[openspec:memory-fork#Agents work in a branch through the server]]` and `@tg: implements:: [[openspec:mcp-memory-adapter#Explicit local configuration]]`.
- [x] 5.2 `--max-forks`, `--fork-ttl`, `--fork-grace`, `ForkLimit`; MCP `discard_fork` without deletion; pruning at start and before each fork, limited to files of this parent's discarded or expired forks in the fork directory. Annotate with `@tg: implements:: [[openspec:memory-fork#Agent forks are bounded and reclaimed]]`.

## 6. Tests

- [x] 6.1 `crates/tiramemsu/tests/fork.rs`, on both backends: one test per scenario of `memory-fork`, each with one `@tg: verifies::` comment directly above it.
- [x] 6.2 Crash tests: a fork interrupted before the rename leaves no file at `dst`; a fork interrupted between child identity and parent record is refused by merge-back as `UnknownFork`.
- [x] 6.3 Concurrency test on SQLite: fork while a second connection writes and a third holds a read snapshot; the fork holds exactly the transactions up to `fork_t`.
- [x] 6.4 MCP tests: `branch` routing, path refusal, the limit, discard, pruning only its own files; one `@tg: verifies::` comment for each scenario of the `mcp-memory-adapter` delta.
- [x] 6.5 Benchmark (`crates/tm-bench/examples/fork.rs`; results in `lat.md/roadmap.md#Benchmarks`): fork time, writer-lock time and time to first open of the fork for 10⁵ and 10⁷ statements, clone versus full copy, idle and under a write load, both backends.

## 7. Erasure (after `add-crypto-shredding`)

- [ ] 7.1 `EraseReport.forks_holding_key`; erasure in the forks of a fork directory (design F6). Annotate with `@tg: implements:: [[openspec:memory-fork#Erasure reports forks holding a key]] {confidence: partial}` until sealing lands.

## 8. Documentation

- [x] 8.1 `lat.md/branching.md` (mark D61, D63, D64, D81, D82 accepted), `lat.md/storage.md#Format Versioning` and `#redb Layout`, `lat.md/time-model.md#Checkpoints`, `lat.md/api.md` (the `branch` argument and the fork flags); site article; `tg check`, `tg ontology check`, `openspec validate add-memory-fork`.
