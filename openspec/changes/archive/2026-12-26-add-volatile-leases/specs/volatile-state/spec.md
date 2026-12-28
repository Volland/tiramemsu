## ADDED Requirements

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
