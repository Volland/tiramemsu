## Status

Implemented 2026-11-30 on redb 5.0.0; released in 0.13.0. See `design.md`.

## 1. Compatibility fixture (before any upgrade)

- [x] 1.1 `write_redb_fixture` (ignored test) writes `crates/tiramemsu/tests/fixtures/history-redb-4.4.redb` on redb 4.4.0 (design U-5).
- [x] 1.2 `a_redb_4_4_file_opens_unchanged` passes on redb 4.4.0, annotated `Files from earlier redb versions`.

## 2. Phase 1: redb 4.6

- [x] 2.1 `tm-redb`: `redb = "4.6"`; `cargo update -p redb` to 4.6.0 (design U-1).
- [x] 2.2 Workspace `rust-version = "1.90"` (design U-6).
- [x] 2.3 `cargo test --workspace` and CI's `cargo clippy --all-targets -- -D warnings` on 4.6.0.

## 3. Phase 2: redb 5.0

- [x] 3.1 `tm-redb`: `redb = "5"`.
- [x] 3.2 Port to the 5.0 API: `range(..)` without the key-type turbofish; `compact(CompactionMode::Balanced)` (design U-3); anything else the compiler reports.
- [x] 3.3 `cargo test --workspace`, CI's clippy, `tm-redb`'s tests and `backends.rs` with `--features redb` on 5.0.0; the fixture test passes (design U-2).
- [x] 3.4 (2026-12-02: all seven combos pass `all`, including handoff) `scripts/feature-matrix.sh` (CI runs it; no combo there enables `redb`). Note: `cargo clippy -p tiramemsu --no-default-features --features redb` already fails before this change on a dead field in `view.rs`, which is outside this change.

## 4. Docs

- [x] 4.1 `lat.md/storage.md#redb Layout`: the redb version, unchanged layout, compaction mode, fixture test.
- [x] 4.2 `tg check` and `tg ontology check` pass.
