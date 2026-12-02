# Upgrade redb to 4.6, then 5.0

## Status

Proposed and implemented 2026-11-30.

## Why

Every release from 0.8.0 to 0.12.0 shipped redb 4.4.0. Two releases have appeared since:

- **4.6.0** (2026-11-13) fixes bugs that can lose data: repair could fall back to a commit slot that failed its checksum and open a damaged file as an empty one; a leaked table could commit a corrupted database; `check_integrity()` reported a healthy 4 GiB file as damaged. It is semver-compatible with our `"4.4"` requirement. New databases also start at 72 KiB instead of about 1 MiB.
- **5.0.0** (2026-11-18) is the current major version. It breaks the API (`range` takes a `KeyRange`, `compact` takes a `CompactionMode`, the `'static` inherent `get`/`range` of `ReadOnlyTable` are gone) and changes the encoding of `Option<&str | String | bool | char>`. It locks the file with byte-range locks only. Staying on 4.x means falling behind on fixes.

## What Changes

- **Phase 1 — redb 4.6.** Raise `tm-redb`'s requirement to `redb = "4.6"` so no build can resolve the buggy 4.4, and update the lockfile. No code change.
- **Phase 2 — redb 5.0.** Raise to `redb = "5"`. Port `tm-redb` to the 5.0 API: `range` without the key-type turbofish, and `Database::compact(CompactionMode::Balanced)`, which keeps what `Db::compact()` reclaims unchanged.
- **No layout change.** No tiramemsu table uses an `Option` type or a custom `Value`, so the 5.0 encoding change does not touch our files. `info.layout` stays `1`, and redb files written by any earlier release open unchanged, with no migration step.
- **A compatibility fixture.** `crates/tiramemsu/tests/fixtures/history-redb-4.4.redb` was written by redb 4.4.0 (the shipped version) before the upgrade. A test opens it on each phase and compares rows, events, graphs, text recall and the next eid with a new file built from the same history.
- **MSRV.** The workspace `rust-version` goes from 1.88 to 1.90. redb 4.4 already required 1.90, so the old declaration was wrong.

## Capabilities

### Modified Capabilities

- `redb-storage`: a new requirement, *Files from earlier redb versions*: a redb file written by an earlier tiramemsu release opens and keeps its rows, history and numbering.

## Impact

`crates/tm-redb` (manifest, `rows.rs`, `store.rs`), workspace `Cargo.toml` (`rust-version`), `Cargo.lock`, `crates/tiramemsu/tests/backends.rs` and its fixture, `lat.md/storage.md`. The JSON bridge, the bindings and the CLI pick the change up through the facade and need no change. Statement identity, the never-forget invariants and per-view visibility are unchanged.

## Non-goals

- `CompactionMode::Maximum` (packing partially filled pages) as an option of `Db::compact` or `tm compact`. That would be a separate change, decided on benchmark numbers.
- redb's multi-process modes (`SingleWriter`, `MultiWriter`). tiramemsu keeps the default `ExclusiveWriter`.
- `no_std` builds of `tm-redb`.
