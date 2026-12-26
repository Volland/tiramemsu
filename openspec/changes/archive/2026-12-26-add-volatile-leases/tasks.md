## 1. Storage

- [x] 1.1 `lease` table: SQLite format 10 (`ddl_lease.sql`, migration `v9_to_v10`), redb layout 5 with the in-place upgrade from layout 4, the in-memory store; `convert` carries leases.
- [x] 1.2 `LeaseRow` and `ReadStore::lease`/`lease_all`, `WriteStore::put_lease`/`delete_lease` on every store.

## 2. Leases

- [x] 2.1 `tm_core::lease`: claim, release, prune and liveness over the storage traits, judged at the caller's instant; `Error::InvalidLease`.
- [x] 2.2 `Tx::claim_lease`, `release_lease`, `lease`, `prune_leases` in both engines and the facade handle; `View::lease` and `View::leases` (now view only).
- [x] 2.3 Annotate the implementing code with `@tg: implements::` for each requirement.

## 3. Tests

- [x] 3.1 `crates/tiramemsu/tests/volatile_leases.rs` on SQLite and redb, one test per scenario with `@tg: verifies::`; the format-9 migration; convert carries leases.
- [x] 3.2 `crates/tm-redb/tests/leases.rs`: the layout-4 upgrade.

## 4. Documentation

- [x] 4.1 `lat.md/storage.md` (`Leases`, format 10, redb layout 5), `lat.md/api.md`, `CHANGELOG.md`.
- [x] 4.2 `tg check`, `tg ontology check`, `tg trace volatile-state --gaps`; `openspec validate add-volatile-leases`.
