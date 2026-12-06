# Merge-back benchmark

Measured on 2026-12-05 (macOS, release build) with:

```sh
cargo run --release -p tm-bench --example merge_back -- --sizes 10000,100000
```

Each cell seeds a parent with 1 000 statements, forks it, inserts `N` child statements, times `Db::preview_merge_back` (including canonical SHA-256 digest), then times `Db::merge_back` with `expect: Some(prev.digest)` while a concurrent thread commits in a loop on the parent (reporting the longest single commit wait), and finally times `Db::undo_merge_back`.

| backend | child changes | preview+digest ms | apply ms | writer wait ms (max commit) | undo ms |
|---|---:|---:|---:|---:|---:|
| sqlite | 10 000 | 250.1 | 277.7 | 265.3 | 144.7 |
| sqlite | 100 000 | 2 681.7 | 2 787.7 | 2 720.8 | 1 545.1 |
| redb | 10 000 | 141.2 | 323.5 | 170.1 | 111.8 |
| redb | 100 000 | 1 442.8 | 1 633.7 | 1 593.6 | 971.8 |
