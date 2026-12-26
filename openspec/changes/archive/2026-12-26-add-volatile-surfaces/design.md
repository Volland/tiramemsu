# Design: volatile values and leases on every surface

## Context

`Tx::set_volatile`, `Tx::clear_volatile`, the four lease methods and `View::lease` / `View::leases` exist in Rust on every backend ([[storage#Volatile Table]], [[storage#Leases]]). The JSON bridge has only the read op `values` (`bindings/json/src/read.rs`) and the error code `InvalidLease` (`bindings/json/src/lib.rs`). Node, Python and WASM wrap the bridge one to one ([[bindings#JSON Bridge]]); `tiramemsu-mcp` maps typed tools onto bridge ops (`crates/tiramemsu-mcp/src/tools.rs`); the `tm` CLI calls the facade directly (`crates/tiramemsu-cli/src/main.rs`).

Binding transactions are op lists submitted at the end of a block (`TxBuilder` in `bindings/python/python/tiramemsu/_db.py`, `Tx` in `bindings/node/lib/index.ts`). A caller therefore sees a claim's outcome only after commit, and cannot branch on it inside the same transaction as Rust can.

**Goals:** every surface can set and clear volatile values and claim, renew, release, list and prune leases, with the Rust semantics; "claim, then write the work" is atomic on the op-list surfaces.

**Non-goals:** SPARQL or Cypher access to leases or volatile writes; volatile counters and salience (`add-read-time-salience`); any storage change.

## Decisions

### V1. Op names and results follow the Rust API

Ops are `setVolatile`, `clearVolatile`, `claimLease`, `releaseLease`, `pruneLeases`, `lease`, `leases`, with camelCase arguments as in the other bridge ops. `claimLease` returns `{granted, lease}` with the caller's lease when granted and the live holder's when held, mirroring `LeaseClaim::Granted` / `Held`. Subjects, keys, holders and values are bridge terms, resolved as in `eraseSubject` and `addToGraph`.

- motivated_by:: [[bindings#JSON Bridge]] {weight: primary, note: "one op per Rust method"}

Rejected: one `lease` op with a `mode` field. It hides four methods with different arguments behind one schema and makes typed bindings harder.

### V2. `require: true` turns a held claim into a transaction failure

A claim with `require: true` that is held fails the transaction with the new `Error::LeaseHeld { holder, expires_at }` (code `LeaseHeld`). Without `require`, a held claim is a normal result that writes nothing, as in Rust.

- motivated_by:: [[storage#Leases]] {note: "a held claim writes nothing; the op list cannot branch"}

Rejected: (a) always failing on a held claim, which breaks the Rust semantics and the polling pattern of competing consumers; (b) conditional ops ("run these ops only if granted"), which add control flow to the bridge for one case.

### V3. Instants are required in the library surfaces, defaulted in MCP and the CLI

The bridge, Node, Python and WASM require `at` and `until`; they read no clock, so an application with its own clock (Credenza's node clock) keeps exact answers. MCP and the CLI default an omitted `at` to the process's wall clock in epoch milliseconds and return the instant they used, and accept `ttlMs` (MCP) or `--ttl` (CLI) instead of `until`. An LLM or a person cannot be expected to supply epoch milliseconds, and both processes already read a clock for fork expiry and file stamps.

- motivated_by:: [[storage#Leases]] {weight: primary, note: "the core never reads a clock to judge a lease"}
- motivated_by:: [[branching#Agents Address Branches By Label]] {weight: secondary, note: "the MCP server already reads its clock for fork expiry"}

Rejected: defaulting `at` in the bindings too. It would be convenient, but it puts a second clock into applications that bring their own, the case leases were built for.

### V4. A one-op convenience method in the bindings

`Database.claimLease` / `claim_lease` runs a single claim as its own transaction and returns `{granted, lease}` directly, because reading the outcome from `report.results` of a one-op block is the common case and is awkward.

### V5. MCP tools take `branch` and respect read-only mode

The new tools follow the conventions of the existing memory tools: `branch` selects a fork ([[branching#Agents Address Branches By Label]]), write tools are marked `writes: true` and hidden in read-only mode, `leases` is read-only. There is no MCP tool for a single `lease` read: `leases` with a filter on `s` and `key` covers it and keeps the tool list short.

### V6. CLI exit status for a held claim

`tm lease claim` exits 0 when granted, 3 when held and the usual error status otherwise, so shell scripts can loop on a claim without parsing output.

### V7. Single-claim surfaces abort a held claim's transaction

Found while implementing: a held claim writes no lease, but its transaction still commits, with a `tx` row and the new holder's term in the dictionary. An agent or script polling a busy lease would grow the history with empty transactions. The MCP `claim_lease` tool, `tm lease claim` and the bindings' `Database.claimLease` / `claim_lease` therefore always claim with `require` and turn `LeaseHeld` back into a `granted: false` result unless the caller asked for `require`. `Error::LeaseHeld` carries `claimed_at` as well, so the result keeps the lease's full shape. The op-list surfaces (bridge `claimLease`, `Tx.claimLease`) keep the Rust behaviour, because other ops in the same list may still need to commit.

- motivated_by:: [[constraints#Never Forget]] {note: "history is kept forever, so empty transactions are a permanent cost"}

Rejected: making `Tx::claim_lease` itself refuse to commit an otherwise empty transaction. It changes the core semantics of the change that added leases and cannot know whether the caller's transaction has other work.

## Constraints

- [[time-model#Never Forget]] constrains nothing new: volatile values and leases stay outside it, and the bridge never writes a statement for them.
- [[storage#Leases]] constrains V3: the core API keeps taking the caller's instant; only the MCP and CLI adapters may supply one.

## Risks / Trade-offs

- **Two clocks on one file.** An MCP agent using the server clock and an application using its own clock on the same file can disagree about liveness. Mitigation: the result always reports the instant used, and the docs say not to mix clocks on one lease key.
- **Held claims in op lists are silent without `require`.** A caller that forgets `require` gets a committed transaction whose work ran without the lease. Mitigation: the bindings document `require` on `claimLease`, and the templates use it.

## Open questions

1. Is `LeaseHeld` (V2) the right name, and should it carry the holder term or only its id? Proposed: the decoded holder term and `expiresAt`.
2. Should MCP clamp `ttlMs` to a server maximum, like fork limits, so an agent cannot hold a key for years? Proposed: a configurable `--max-lease-ttl`, default 24 h.
3. Should `tm volatile` be in this change, or only `tm lease`? Proposed: both; it is small and the CLI has no other way to write volatile values.
4. Exit status 3 for a held claim (V6): acceptable, or do you prefer printing JSON and exiting 0?
