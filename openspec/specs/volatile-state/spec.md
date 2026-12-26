# volatile-state Specification

## Purpose
Defines the volatile side table for high-churn state (last-seen times, counters, per-turn scores) that does not deserve history: values are plain upserts outside the graph, visible only in the now view, and never mistaken for statements.

## Requirements

### Requirement: Volatile values are upserted per subject and key
Setting a volatile value SHALL upsert the row `(s, key)` with the encoded value and `updated_at` equal to the current transaction's instant, replacing any previous value for that pair. The key SHALL be an `IRI` and the subject any subject-capable ObjectId; other kinds SHALL fail with an invalid-term error. Clearing a volatile value SHALL remove the row for `(s, key)` and SHALL succeed when no row exists. Volatile writes SHALL be part of their transaction: rolled back when it fails, discarded by dry runs and speculation.

#### Scenario: Overwrite a counter
- **WHEN** transaction 3 sets `(alice, :lastSeen)` to `2026-09-01T10:00Z`, and transaction 4 sets it to `2026-09-02T10:00Z`
- **THEN** the volatile table holds one row for `(alice, :lastSeen)` with the second value and `updated_at` equal to transaction 4's instant

#### Scenario: Failed transaction discards the volatile write
- **WHEN** a transaction sets a volatile value and then fails
- **THEN** the volatile table is unchanged

#### Scenario: Clear a value
- **WHEN** a volatile value for `(alice, :score)` is cleared, and then cleared again
- **THEN** the row is gone and both calls succeed

### Requirement: Volatile values are not statements
Volatile values SHALL have no eid, no transaction-time lifetime, no valid time and no layers. They SHALL NOT appear in any triple lookup, in the history view or in the event log, and setting one SHALL NOT insert or retract any statement. A transaction whose only operation is a volatile write SHALL still record a `tx` row.

#### Scenario: Not visible as a triple
- **WHEN** `(alice, :lastSeen)` is set as a volatile value
- **THEN** a now-view triple lookup with subject `alice` and predicate `:lastSeen` returns nothing
- **AND** events since the previous transaction contain no row for it

### Requirement: Volatile values are visible only in the now view
A view SHALL resolve the values of a subject and key as follows: if statements `(s, key, o)` are selected by the view, their objects SHALL be returned (a key present both as a statement and as a volatile value resolves to the statement); otherwise, only for a now view, the volatile value SHALL be returned if one exists. As-of and history views SHALL return no volatile value, so volatile properties are absent rather than wrong under time travel.

#### Scenario: Now view reads the volatile value
- **WHEN** `(alice, :lastSeen)` is volatile and no statement `(alice :lastSeen ?)` is live
- **THEN** resolving `alice`'s `:lastSeen` in the now view returns the volatile value

#### Scenario: Absent under time travel
- **WHEN** the same key is resolved in an as-of view at the latest transaction, and in the history view
- **THEN** both return no value

#### Scenario: Statement wins over volatile
- **WHEN** `(alice :status "away")` is a live statement and `(alice, :status)` is also volatile with `"busy"`
- **THEN** resolving `alice`'s `:status` in the now view returns `"away"`

#### Scenario: Speculation sees its own volatile writes
- **WHEN** a speculative transaction sets `(alice, :score)` to 5 and its callback resolves it
- **THEN** the callback sees 5, and after speculation the committed value is unchanged

### Requirement: Leases are exclusive while live
Claiming a lease on `(s, key)` for `holder` at caller instant `at` until `until` SHALL be granted when no lease exists, when the existing lease is `holder`'s own (a renewal, which sets its new claim instant and expiry), or when the existing lease is not live at `at`; otherwise the claim SHALL return the live lease as held and write nothing. The subject and key SHALL follow the rules of volatile values. Milestone: Credenza P11.

#### Scenario: Competing claims
- **WHEN** holders A and B claim `(msg61, :lease)` at 1 000 until 31 000, A first
- **THEN** A's claim is granted with expiry 31 000, and B's returns A's lease as held, writing nothing

#### Scenario: Renewal by the holder
- **WHEN** A holds the lease until 31 000 and claims it again at 20 000 until 50 000
- **THEN** the claim is granted with expiry 50 000, and B's claim at 40 000 is held

### Requirement: Leases expire at the caller's instant
A lease SHALL be live at caller instant `at` while `at < expires_at`. Every lease operation SHALL judge liveness only by the `at` the caller passes, never by the transaction instant or any clock. A claim with `until <= at` SHALL fail with `InvalidLease`.

#### Scenario: Takeover after expiry
- **WHEN** A's lease expires at 31 000, the transaction clock reads 9 000 000 000, and B claims at 31 000 until 61 000
- **THEN** A's lease is live at 30 999 and not at 31 000, and B's claim is granted

#### Scenario: Expiry before the claim is refused
- **WHEN** a lease is claimed at 1 000 until 1 000, or until 999
- **THEN** the transaction fails with `InvalidLease` and no lease exists

### Requirement: Leases are released by their holder and pruned after expiry
Releasing `(s, key)` for `holder` SHALL remove the lease when `holder` holds it, live or expired, and SHALL otherwise change nothing and report that nothing was removed. Pruning at `at` SHALL delete every lease not live at `at` and report how many.

#### Scenario: Release
- **WHEN** A holds the lease and B releases it, then A releases it
- **THEN** B's release removes nothing, A's removes the lease, and B can then claim it

#### Scenario: Prune expired leases
- **WHEN** leases expire at 10 000, 20 000 and 30 000 and leases are pruned at 20 000
- **THEN** two leases are deleted and the one expiring at 30 000 remains

### Requirement: Leases are not statements
Leases SHALL have no eid, no history and no layers, SHALL NOT appear in any triple lookup, in the event log or as a volatile value or virtual property, and SHALL be visible only in a now view. Lease writes SHALL be part of their transaction: rolled back when it fails, discarded by dry runs and speculation.

#### Scenario: No statement and no history
- **WHEN** A claims `(msg61, :lease)`
- **THEN** no triple `(msg61, :lease, ?)` exists, `values(msg61, :lease)` is empty, the event log is unchanged, and as-of and history views see no lease

#### Scenario: Failed transaction discards the claim
- **WHEN** a transaction claims a lease and then fails
- **THEN** no lease exists
