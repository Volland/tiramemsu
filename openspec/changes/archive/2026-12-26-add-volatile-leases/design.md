# Design: volatile leases

## Context

The volatile table holds plain upserts that only a now view sees. A lease adds two things a volatile value lacks: an expiry, and a rule that a second claimer is refused while the first claim is live. Credenza, the first user, measures time with its own node clock and passes it to storage on every call; storage never reads a clock.

## Decisions

### L1. Leases take the caller's instant

`claim_lease`, `lease` and `prune_leases` take `at`, and a lease is live while `at < expires_at`. The transaction instant is not used to judge a lease.

- motivated_by:: [[time-model#Transaction Time]] {note: "the tx instant is the store's own clock"}

Rejected: judging by the transaction instant. It would tie a lease to the store's clock, which a caller with a node clock does not control, and a read view has no instant at all.

### L2. A table of its own, not a column on `volatile`

Leases live in a `lease` table beside `volatile`, with the same key rules (subject-capable subject, IRI key).

Rejected: an `expires_at` column on `volatile`. Volatile values are read as virtual properties by the SQL generator, the native runner and the property resolvers, none of which has an instant to hide an expired value with; an expired lease would read as a live property. A separate table keeps every existing read path unchanged.

### L3. One implementation over the storage traits

`tm_core::lease` holds the rules (claim, release, prune, liveness) over `ReadStore`/`WriteStore`. The SQL engine reaches them through `SqlStore::new(exec)` and the storage-trait engine directly, so SQLite, redb and the in-memory store cannot disagree.

### L4. redb in the same change

`tm_store::LOGICAL_FORMAT` is the SQLite format version, and a redb file must match it to open. Moving SQLite to format 10 therefore moves redb too: layout 5 adds the `lease` table, and a layout-4 file is upgraded in place on open. This differs from crypto-shredding, which landed on SQLite first, because here the format number forces both together.

## Constraints

- [[time-model#Never Forget]] constrains the migration: it adds a table and touches no `triple`, `term` or `tx` row. Lease rows are deleted on release and prune, which is allowed because the table is outside the invariant, like `volatile`.

## Risks

- A caller that passes instants from different clocks gets inconsistent answers. The API documents that `at` is the caller's own clock, and the store cannot check it.
