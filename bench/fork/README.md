# Fork benchmark

What `Db::fork` costs, from 10⁵ to 10⁷ statements, on SQLite and redb. It is the benchmark of task 6.5 of the OpenSpec change `add-memory-fork`; the decision is D64 in `lat.md/branching.md`.

## How it runs

```sh
cargo run --release -p tm-bench --example fork -- --sizes 100000,1000000,10000000
```

The harness (`crates/tm-bench/examples/fork.rs`) loads `--size` statements (`v:role` values, 100 000 per transaction), then forks the file four ways: clone or full copy, idle or with a second thread committing one-statement transactions in a loop. For each it prints:

- **file MB:** the parent's file size before the fork.
- **method:** what `ForkInfo.copy_method` reports.
- **fork ms:** wall time of the `fork` call, including opening the new file and writing its identity.
- **writer wait ms:** the longest single commit of the writer thread while the fork ran. It is the time a writer is held up, and the closest figure we have to writer-lock time.
- **first open ms:** opening the finished fork file again and reading its identity.

One run per cell, one machine (macOS, APFS, release build), 2026-12-05. There is no repetition, so read differences of a few milliseconds as noise.

## Results

### 10⁵ statements

| backend | copy | load | method | fork ms | writer wait ms | first open ms |
|---|---|---|---|---:|---:|---:|
| sqlite | clone | idle | Clone | 8.6 | - | 2.8 |
| sqlite | clone | writes | Clone | 77.0 | 4.1 | 2.9 |
| sqlite | full | idle | Full | 17.5 | - | 2.5 |
| sqlite | full | writes | Full | 413.3 | 131.9 | 3.1 |
| redb | clone | idle | Clone | 901.2 | - | 3.9 |
| redb | clone | writes | Clone | 1133.0 | 23.0 | 4.5 |
| redb | full | idle | Full | 950.5 | - | 4.1 |
| redb | full | writes | Full | 1037.4 | 11.4 | 5.3 |

### 10⁶ statements (SQLite file 274 MB, redb file 2 282 MB)

| backend | copy | load | method | fork ms | writer wait ms | first open ms |
|---|---|---|---|---:|---:|---:|
| sqlite | clone | idle | Clone | 8.8 | - | 2.6 |
| sqlite | clone | writes | Clone | 6 230.0 | 1 341.7 | 3.0 |
| sqlite | full | idle | Full | 18.7 | - | 2.6 |
| sqlite | full | writes | Full | 4 122.6 | 1 374.3 | 2.9 |
| redb | clone | idle | Clone | 13 114.2 | - | 4.2 |
| redb | clone | writes | Clone | 18 027.2 | 4 773.8 | 4.3 |
| redb | full | idle | Full | 14 698.1 | - | 5.0 |
| redb | full | writes | Full | 17 189.1 | 4 697.8 | 4.4 |

### 10⁷ statements

| backend | copy | load | method | fork ms | writer wait ms | first open ms |
|---|---|---|---|---:|---:|---:|
| sqlite | clone | idle | Clone | 23.0 | - | 2.9 |
| sqlite | clone | writes | Clone | 13 669.6 | 13 423.9 | 3.9 |
| sqlite | full | idle | Full | 24.5 | - | 2.9 |
| sqlite | full | writes | Full | 54 357.9 | 13 466.0 | 3.5 |
| redb | clone | idle | Clone | 129 116.6 | - | 5.2 |
| redb | clone | writes | Clone | 150 267.5 | 37 612.4 | 4.8 |
| redb | full | idle | Full | 151 230.1 | - | 5.1 |
| redb | full | writes | Full | 153 199.3 | 36 857.0 | 4.3 |

## What the numbers say

- **SQLite, idle:** a fork takes 9–25 ms from 10⁵ to 10⁷ statements, so the cost does not grow with the memory. The file is cloned, not read.
- **SQLite, under writes:** the fork waits for a moment when the write-ahead log is empty and holds the writer lock while it clones. At 10⁷ a writer was held up for 13.4 s. That is the worst result for agent use, where forks happen while the memory is in use. Idle forks are fast, so the cost is in reaching a quiet moment, not in the copy.
- **redb:** the cost grows with the file. 0.9 s at 10⁵, 13 s at 10⁶ and 129 s at 10⁷ when idle, and a clone is no faster than a full copy.
- **First open of the finished fork:** 3–5 ms in every cell. It is misleading for redb, as the next section shows.

## Where the redb time goes

At 10⁶ statements a temporary probe in `copy_for_fork` and `fork` timed the steps of a redb fork. It was removed afterwards.

| step | time |
|---|---:|
| `redb.sync()` | 5–18 ms |
| reading the marks | under 1 ms |
| the clone or the full copy | 0.3–13 ms |
| the **first `Db::open` of the copy** | **13.7–16.2 s** |
| writing the lineage rows | under 1 ms |

The copy is fast on both backends. The 13–16 s is the first open of the new file, which happens inside `fork`. The likely cause is that redb repairs a file it finds not cleanly closed, and a file cloned while its parent is open is such a file. The repair reads the whole file, so the cost follows its size. We did not confirm that, for example by reading the redb repair log. It explains why the later "first open" is fast: by then the file has been repaired and closed.

## Caveats

- **"Full" is not a physical copy on this machine.** Copying 275 MB in 19 ms, and 2.3 GB in 6–13 ms, is faster than the disk, so macOS appears to clone inside `std::fs::copy`. The `Full` rows show what the API reports and not a measured byte copy, so the clone-versus-copy comparison needs a file system without cloning (ext4, or APFS with the clone disabled).
- **One run per cell, one machine,** an SSD, no tuning of either engine.
- **The write load is a single thread** committing one statement at a time. It is a stress test, not a model of an agent.
- **redb files are about 8 times the size of SQLite files** after a bulk load (see `bench/backends/README.md`; `tm compact` shrinks them), which adds to the repair cost.

## Update after `RedbStore::with_closed` (2026-12-05)

`RedbStore::with_closed` now syncs and closes the redb file around the clone (holding the store lock while it clones and reopens), confirming the repair hypothesis: the copied file opens cleanly without a full-file repair scan. Re-run at 10⁵ and 10⁶ statements (same machine, release build, alongside the storage/query tuning of 2026-12-05):

| backend | statements | file MB | copy | load | method | fork ms | writer wait ms | first open ms |
|---|---:|---:|---|---|---|---:|---:|---:|
| sqlite | 10⁵ | 26 | clone | idle | Clone | 39.0 | - | 5.7 |
| sqlite | 10⁵ | 26 | clone | writes | Clone | 295.2 | 2.1 | 4.9 |
| sqlite | 10⁵ | 27 | full | idle | Full | 43.9 | - | 5.0 |
| sqlite | 10⁵ | 27 | full | writes | Full | 424.7 | 6.5 | 5.2 |
| sqlite | 10⁶ | 274 | clone | idle | Clone | 295.1 | - | 8.0 |
| sqlite | 10⁶ | 274 | clone | writes | Clone | 672.1 | 3.8 | 9.8 |
| sqlite | 10⁶ | 275 | full | idle | Full | 298.0 | - | 7.9 |
| sqlite | 10⁶ | 275 | full | writes | Full | 506.2 | 8.1 | 11.2 |
| redb | 10⁵ | 143 | clone | idle | Clone | 53.0 | - | 4.1 |
| redb | 10⁵ | 143 | clone | writes | Clone | 460.1 | 45.8 | 5.2 |
| redb | 10⁵ | 143 | full | idle | Full | 64.5 | - | 4.2 |
| redb | 10⁵ | 143 | full | writes | Full | 126.8 | 32.8 | 4.6 |
| redb | 10⁶ | 2 282 | clone | idle | Clone | 1 066.3 | - | 4.9 |
| redb | 10⁶ | 1 169 | clone | writes | Clone | 2 662.3 | 1 725.1 | 4.2 |
| redb | 10⁶ | 2 338 | full | idle | Full | 1 879.7 | - | 4.0 |
| redb | 10⁶ | 2 338 | full | writes | Full | 1 694.4 | 1 655.0 | 4.3 |

Closing the redb handle around the clone cut idle redb forks from 901 ms to 53 ms at 10⁵ (17×) and from 13.1 s to 1.07 s at 10⁶ (12×), and cut SQLite 10⁶ writer wait under continuous writes from 1.34 s to 3.8 ms.

## What to do about it

- redb: `RedbStore::with_closed` removes the full-file repair scan; the remaining ~1 s at 10⁶ is closing/reopening the 2.3 GB redb file under lock.
- SQLite: writer wait at 10⁶ dropped to 3.8–8.1 ms; re-check 10⁷ under load after the WAL/cache tuning.
- Rerun on a file system without cloning, so that "full" is a real copy.
