## ADDED Requirements

### Requirement: Volatile values and leases are bridge operations
The JSON bridge SHALL accept the transaction ops `setVolatile`, `clearVolatile`, `claimLease`, `releaseLease` and `pruneLeases` and the read ops `lease` and `leases`, with the semantics of the Rust API and with required instants: the bridge reads no clock. `claimLease` SHALL report whether it was granted and the lease that holds the key afterwards. The read ops SHALL return nothing outside a now view, and `until <= at` SHALL fail with code `InvalidLease`.

#### Scenario: Claim over the bridge
- **WHEN** an op list claims `(msg61, :lease)` for `agent:a` at 1 000 until 31 000, and a second op list claims it for `agent:b` at 2 000 until 32 000
- **THEN** the first returns `granted: true` with `expiresAt` 31 000, the second `granted: false` with `holder` `agent:a`, and the second commits no lease change

#### Scenario: Volatile value set and cleared
- **WHEN** an op list sets `(alice, :lastSeen)` to 42, `values` is read in a now view, then an op list clears it
- **THEN** `values` returns `[42]` after the set and `[]` after the clear, and no statement or event row was written

#### Scenario: Leases outside a now view
- **WHEN** `leases` is read at 5 000 in an as-of view while a lease is live at 5 000
- **THEN** the result is `[]`

### Requirement: A required claim aborts its transaction
A `claimLease` op with `require: true` that is held by another live holder SHALL fail the whole transaction with error code `LeaseHeld`, carrying the holder and expiry of the live lease, so that no other op of the same list commits. A granted required claim SHALL behave as an ordinary claim.

#### Scenario: Claim and work are atomic
- **WHEN** `agent:b` submits one op list that claims `(task7, :lease)` with `require: true` and asserts `task7 :assignee agent:b`, while `agent:a` holds a live lease on `(task7, :lease)`
- **THEN** the transaction fails with `LeaseHeld` naming `agent:a`, and neither the lease nor the assertion is written

### Requirement: Bindings expose volatile values and leases
The Node and Python bindings SHALL expose every volatile and lease bridge op as a transaction or view method, and a database method that runs one claim as its own transaction and returns its outcome. Instants SHALL be required and accepted as epoch milliseconds or the language's date type. `LeaseHeld` and `InvalidLease` SHALL be raised as the binding's coded error.

#### Scenario: Held one-claim call writes nothing
- **WHEN** `claimLease` / `claim_lease` on the database finds another holder's live lease
- **THEN** it returns `granted: false` with that lease, and the database's transaction count is unchanged

#### Scenario: Same story in both bindings
- **WHEN** the Node and Python tests run the same script — A claims, B is refused, A renews, time passes the expiry, B claims, A's release returns false, prune removes nothing live
- **THEN** both bindings report the same outcomes at every step

### Requirement: MCP tools claim and release leases
`tiramemsu-mcp` SHALL offer the write tools `set_volatile`, `clear_volatile`, `claim_lease` (with optional `require`), `release_lease` and `prune_leases`, and the read tool `leases`, each taking `branch` like the other memory tools. When `at` is omitted the server SHALL use its own wall clock in epoch milliseconds and SHALL return the instant it used. Read-only mode SHALL not offer the write tools.

#### Scenario: Agent claims without a clock
- **WHEN** an MCP client calls `claim_lease` with `s`, `key`, `holder` and `ttlMs` 30 000 and no `at`
- **THEN** the result is granted, reports the `at` the server used, and `expiresAt` equals that `at` plus 30 000

#### Scenario: Held claim over MCP writes nothing
- **WHEN** an MCP client claims a lease another holder has, without `require`
- **THEN** the result is `granted: false` with the live lease, and no transaction, statement or term is written

#### Scenario: Read-only server
- **WHEN** the server runs in read-only mode
- **THEN** `tools/list` includes `leases` and none of the volatile or lease write tools

### Requirement: The tm CLI manages leases and volatile values
The `tm` CLI SHALL offer `tm lease claim FILE S KEY HOLDER (--until T | --ttl D) [--at T] [--require]`, `tm lease release FILE S KEY HOLDER`, `tm lease list FILE [--at T]`, `tm lease prune FILE [--at T]`, `tm volatile set FILE S KEY VALUE`, `tm volatile clear FILE S KEY` and `tm volatile get FILE S KEY`, on SQLite and redb files alike, with `--at` defaulting to the wall clock and `--json` output like the other commands. A held claim SHALL exit with a non-zero status distinct from errors.

#### Scenario: Held claim from the shell
- **WHEN** `tm lease claim mem.db task7 :lease agent:b --ttl 30s` runs while `agent:a` holds a live lease
- **THEN** it prints the live holder and expiry, writes nothing and exits with the held status
