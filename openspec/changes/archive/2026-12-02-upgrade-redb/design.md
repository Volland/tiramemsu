# Design: upgrade redb

## Context

`tm-redb` is the only crate that names `redb`; the facade, CLI and bindings see it through `RedbStore`. It uses 22 tables, all with keys and values of the types `&str`, `&[u8]`, `&[u8; N]`, `i64`, `u64` and `()` (`crates/tm-redb/src/tables.rs`). It opens files read-write in redb's default `ExclusiveWriter` mode and never read-only.

## Decisions

### U-1: Two phases, each tested on its own

4.6 is a patch-level move for us: no API change, only fixes. It goes first and the full suite runs on it. Only then does 5.0 land, so a failure has one cause. The requirement becomes `"4.6"` instead of staying `"4.4"`. Otherwise a downstream lockfile could keep 4.4 and its repair bug.

### U-2: Same layout, no `Legacy`

The 5.0 changelog breaks the encoding of `Option<&str>`, `Option<String>`, `Option<bool>` and `Option<char>`, including inside tuples and custom `Value` impls. tiramemsu declares none of these and implements no `Value` of its own: every row is hand-encoded into byte strings (`keys.rs`, `rows.rs`). The redb file header (`FILE_FORMAT_VERSION3`) is the same in 4.4, 4.6 and 5.0. So `LAYOUT` stays `"1"` and no migration runs on open.

Alternative rejected: bumping `LAYOUT` to 2 as a precaution. That would make older builds refuse files that they read correctly, for no benefit.

### U-3: `CompactionMode::Balanced`

`Database::compact()` in 4.x moves pages towards the start and truncates the file. In 5.0 that behaviour is `CompactionMode::Balanced`. `Maximum` also packs partially filled pages, which slows the next inserts (page splits). `Db::compact()` keeps the 4.x behaviour, and the `Compaction` requirement is unchanged.

### U-4: Locking across versions

redb 5 locks with byte-range locks only. Its changelog warns that redb ≤ 4.2 on Linux cannot detect a 5.x process, and that 4.3/4.4 read-only handles conflict with 5.x read-only opens. Every tiramemsu release shipped 4.4.0 and opens read-write in `ExclusiveWriter` mode. So an older tiramemsu and a new one on the same file still exclude each other: the second open fails with the "already open" storage error, as it does today between two processes of the same version. No tiramemsu release ever shipped redb ≤ 4.2.

### U-5: A fixture written by the shipped redb

A compatibility claim needs a file from the old engine, not one written by the new engine through an older API. The fixture is written once by `write_redb_fixture` (an ignored test) on redb 4.4.0, before the upgrade, and committed (128 KiB). `a_redb_4_4_file_opens_unchanged` compares it with a new file of the same history, under the same manual clock, and then writes to and compacts the old file.

### U-6: MSRV 1.90

redb 4.4, 4.6 and 5.0 all declare `rust-version = "1.90"`. The workspace declared 1.88, so the redb feature never built on 1.88. The workspace now says 1.90.

## Risks

- **Range lifetimes.** In 5.0, `Range` borrows its table until it is dropped. `RedbRead` keeps its tables in the struct and returns collected rows, so no range outlives its table. The compiler enforces this.
- **Downgrade.** A file written by 5.0 is in the same redb file format, so a 0.12 build can still open it. This is not promised beyond the fixture's direction, but nothing in this change prevents it.
