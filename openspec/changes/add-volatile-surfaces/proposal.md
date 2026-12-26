# Volatile values and leases on every surface

Target release: **0.15 — Ship trust and erasure** (`docs/feature-roadmap.md`, "Leases everywhere").

## Why

Leases (`add-volatile-leases`) and volatile writes exist only in Rust. The JSON bridge can read a volatile value (`values`) but cannot set or clear one, and it has no lease operation at all, so Node, Python, WASM, MCP and the `tm` CLI cannot use either. Teams of agents are the users who need leases most (a task claimed by one agent, a mailbox entry leased to one consumer), and they reach tiramemsu through MCP and the bindings, not Rust.

## What Changes

- **JSON bridge, transaction ops:** `setVolatile`, `clearVolatile`, `claimLease`, `releaseLease`, `pruneLeases`. `claimLease` returns `{granted, lease}`; with `require: true` a claim another holder still has fails the whole transaction with the new error code `LeaseHeld`, so "claim, then write the work" is one atomic op list.
- **JSON bridge, read ops:** `lease` and `leases` on a view, with a caller instant; outside a now view they return nothing, like `View::lease` and `View::leases`.
- **Node and Python:** `Tx.setVolatile` / `clearVolatile` / `claimLease` / `releaseLease` / `pruneLeases` and `View.lease` / `View.leases` (Python `set_volatile`, `clear_volatile`, `claim_lease`, `release_lease`, `prune_leases`, `lease`, `leases`), plus `Database.claimLease` / `claim_lease`, a one-op transaction that returns the outcome directly. Instants are required, as in Rust. WASM gets the bridge ops unchanged.
- **MCP:** write tools `set_volatile`, `clear_volatile`, `claim_lease`, `release_lease`, `prune_leases` and read tool `leases`, all taking `branch`. An omitted `at` is the server's wall clock, reported back in the result; the core still reads no clock. Read-only mode hides the write tools.
- **CLI:** `tm lease claim|release|list|prune FILE …` with `--at` defaulting to the wall clock, and `tm volatile set|clear|get FILE …`.
- **Error code:** `LeaseHeld` (JSON, Node, Python, MCP), raised only by a claim with `require: true`.

Not in this change: leases or volatile writes in SPARQL or Cypher; read-time salience and volatile counters (`add-read-time-salience`).

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `volatile-state`: adds the surface requirements — bridge ops, binding methods, MCP tools and CLI commands for volatile values and leases, the required claim, and who supplies the instant on each surface.

## Impact

- Code: `bindings/json/src/tx.rs`, `bindings/json/src/read.rs`, `bindings/json/src/lib.rs` (error code), `bindings/node/lib/index.ts` and its tests, `bindings/python/python/tiramemsu/_db.py` and its tests and stub, `crates/tiramemsu-mcp/src/tools.rs` (and the bridge mapping in `lib.rs`), `crates/tiramemsu-cli/src/main.rs` with a new `lease.rs`, `crates/tm-core/src/error.rs` (`Error::LeaseHeld`).
- lat.md: [[storage#Leases]], [[storage#Volatile Table]], [[bindings#JSON Bridge]], [[api#Bindings]], [[api#MCP Tools]], [[backends#Backend Detection and CLI]], [[changes]].
- Binding constraints: [[time-model#Never Forget]] (leases and volatile values stay outside it); the rule of [[storage#Leases]] that tiramemsu never reads a clock to judge a lease, which this change keeps in the core and relaxes only in the MCP server and the CLI, as the MCP server already does for fork expiry ([[branching#Agents Address Branches By Label]]).
- Requirements added: [[openspec:volatile-state#Volatile values and leases are bridge operations]], [[openspec:volatile-state#A required claim aborts its transaction]], [[openspec:volatile-state#Bindings expose volatile values and leases]], [[openspec:volatile-state#MCP tools claim and release leases]], [[openspec:volatile-state#The tm CLI manages leases and volatile values]].
- Compatibility: additive. No storage format change.
