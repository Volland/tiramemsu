## Context

`add-memory-merge` wrote the registry, export and merge against `Executor` (SQL) because that was the shortest correct path, and recorded the redb gap as a requirement. Merge-back is the precedent for the port: its tables live behind `ReadStore`/`WriteStore` and `replay_into_target` runs unchanged on both backends.

## Decisions

### R1. Port to the traits, then delete the SQL versions

Export and merge are written once over `ReadStore`/`TxOps`, and SQLite reaches them through `SqlStore`. Keeping two implementations would let the backends drift; the differential test (random fleet from `memory_merge.rs`, run on every backend pair) is the proof that the port is faithful before the SQL code goes.

### R2. The origin scope stays a thread-local

`OriginContext` is loaded from the registry on open and refreshed after `make_peer` and a merge that registers origins, as for SQLite. redb reads and writes enter it in the same two places (the view operation and the transaction body).

### R3. Origin precedence is a row visibility check on redb

SQL predicates do not exist there. `View::selects` already filters rows by transaction and valid time; it gains the precedence test over the live rows of the same `(s, p)` pair, which on redb is a range scan of the `spo` permutation.

## Risks

- Export reads the event log by range; redb has `added_since` and `retracted_since` but no per-origin index, so a large first export is a full scan. Measured, not optimised, in this change.
- A layout bump means older builds refuse the file (`FormatVersion`), as for every earlier bump.

## Open Questions

- Should converting a peer between backends keep its origin number? The registry is copied, so yes by default; `tm convert` should say so.
