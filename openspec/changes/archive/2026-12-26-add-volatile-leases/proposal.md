# Volatile leases

## Why

An application that hands work to competing consumers needs an exclusive claim that lapses on its own when the claimer goes away: a mailbox entry leased to one agent, a file kept open while a subscriber is live. Such a claim does not deserve history, so it belongs beside the volatile table. A plain volatile value cannot do it: it has no expiry, and a read-then-write in the caller would put the exclusivity rule outside the store.

Credenza asks for this as prerequisite P11 (M2 part): "tiramemsu volatile table with expiring entries (leases)", for its relay's open-on-demand owner files and its mailbox's competing consumers. Credenza judges every time against its own node clock and never lets storage read one, so the store must take the instant from the caller.

## What Changes

- **Leases.** A `lease(s, key, holder, claimed_at, expires_at)` table beside `volatile`. `Tx::claim_lease(s, key, holder, at, until)` grants the lease unless another holder's is live at `at`; the holder renews by claiming again. `Tx::release_lease`, `Tx::prune_leases(at)`, `Tx::lease(s, key, at)`, `View::lease(s, key, at)` and `View::leases(at)`. A lease is live at `at` while `at < expires_at`. Both instants are the caller's: tiramemsu never reads a clock to judge a lease.
- **Not statements.** Leases have no eid, no history and no layers, are not virtual properties, are visible only in a now view, and are part of their transaction (discarded on failure, dry run and speculation).
- **Format 10, redb layout 5.** SQLite gains the `lease` table by migration from format 9; redb gains it by an in-place upgrade from layout 4. `convert` carries leases both ways.
- **Error.** `Error::InvalidLease { at, until }` when `until <= at` (JSON code `InvalidLease`).

Not in this change: lease operations in the JSON bridge, Node, Python, MCP and the CLI; Cypher or SPARQL access to leases.

## Impact

- Code: `crates/tm-core` (`lease`, `store`, `sqlstore`, `engine/lease.rs`, `read`, `storage`, `handle`, `error`), `crates/tm-store` (`engine/lease.rs`, `read`, `mem`, `copy`), `crates/tm-redb` (`tables`, `store`), `crates/tiramemsu` (`view`, re-exports), `bindings/json` (error code).
- lat.md: [[storage#Volatile Table]], [[storage#Format Versioning]], [[storage#redb Layout]], a new [[storage#Leases]], [[api]].
- Binding constraints: [[time-model#Never Forget]] (leases stay outside the invariant, like `volatile`).
- Requirements added: [[openspec:volatile-state#Leases are exclusive while live]], [[openspec:volatile-state#Leases expire at the caller's instant]], [[openspec:volatile-state#Leases are released by their holder and pruned after expiry]], [[openspec:volatile-state#Leases are not statements]], [[openspec:storage-format#Format 10 adds the lease table]].
