---
type: Decision
openspec: [volatile-state]
---
# Volatile Surfaces

Decisions V1–V7 of the OpenSpec change `add-volatile-surfaces` (2026-12-26): how volatile values and leases reach the bridge, Node, Python, MCP and the `tm` CLI.

The behaviour is in [[storage#Leases]], [[bindings#JSON Bridge#Volatile Values And Leases]], [[api#MCP Tools]] and [[api#CLI]]. Leases themselves come from [[changes#Add Volatile Leases]].

## Op Names Follow Rust

V1: the bridge ops are `setVolatile`, `clearVolatile`, `claimLease`, `releaseLease`, `pruneLeases`, `lease` and `leases`, the camel-case of the `Tx` and `View` methods, and the MCP tools are their snake-case.

- motivated_by:: [[bindings#JSON Bridge]] {weight: primary}
- changed_by:: [[changes#Add Volatile Surfaces]] {date: 2026-12-26}

Every other bridge op is named that way, so a reader of the Rust docs can guess the JSON. Rejected: a single `lease` op with an `action` field, which would hide the read-write split that read-only mode depends on.

## A Required Claim Is An Error

V2: `claimLease` with `require: true` turns a held claim into the error `LeaseHeld` (`holder`, `claimedAt`, `expiresAt`), so the op list rolls back and the claim and the work it guards commit together.

- motivated_by:: [[storage#Leases]] {weight: primary}
- changed_by:: [[changes#Add Volatile Surfaces]] {date: 2026-12-26}

Without `require` the op returns `granted: false` like `Tx::claim_lease`. The error lives in `tm-core` beside `InvalidLease`, but `Tx::claim_lease` never raises it. Rejected: a per-op conditional (`if granted`) in the op list, which the bridge has no grammar for.

## Instants Are Required Below The Edges

V3: the bridge, Node and Python require `at` on every lease op. MCP and the CLI default it to the wall clock, accept `ttlMs` / `--ttl` for the expiry, and echo the `at` they used.

- motivated_by:: [[constraints#Caller Owns The Clock]] {weight: primary}
- changed_by:: [[changes#Add Volatile Surfaces]] {date: 2026-12-26}

An LLM agent has no clock it can trust and a person at a shell should not have to type one, while a library caller with a node clock must get exactly its own answers. The MCP server already reads the wall clock for fork expiry.

## A Convenience Claim On The Database

V4: `Database.claimLease` / `claim_lease` in Node and Python claim in a transaction of their own and return the claim result, for the common case of a claim with nothing else in it.

- motivated_by:: [[volatile-surfaces#A Required Claim Is An Error]] {weight: secondary}
- changed_by:: [[changes#Add Volatile Surfaces]] {date: 2026-12-26}

## MCP Lease Tools Follow The Server Policies

V5: the lease tools take `branch` like every other tool and honour read-only mode: `leases` is offered there, the five writes are not. `--max-lease-ttl` (24 h) caps a claim, and the result says `capped`.

- motivated_by:: [[branching#Agents Address Branches By Label]] {weight: secondary}
- changed_by:: [[changes#Add Volatile Surfaces]] {date: 2026-12-26}

The cap stops an agent from taking a lease that outlives every other agent's session by mistake.

## A Held Claim Exits 3

V6: `tm lease claim` exits 3 when another holder has the lease, which is neither success (0) nor an error (1) nor a usage error (2), so a shell script can branch on it. `--require` makes it the `LeaseHeld` error, exit 1.

- motivated_by:: [[api#CLI]] {weight: primary}
- changed_by:: [[changes#Add Volatile Surfaces]] {date: 2026-12-26}

## Single Claims Abort When Held

V7: a held claim writes no lease, but its transaction would still commit a `tx` row and a term. MCP `claim_lease`, `tm lease claim` and `Database.claimLease` therefore always claim with `require` and turn `LeaseHeld` back into `granted: false`.

- motivated_by:: [[constraints#Never Forget]] {weight: primary, note: "history is kept forever, so empty transactions are a permanent cost"}
- changed_by:: [[changes#Add Volatile Surfaces]] {date: 2026-12-26}

An agent polling a busy lease every few seconds would otherwise add a transaction per poll, forever. Op-list surfaces (bridge `claimLease`, `Tx.claimLease`) keep the Rust behaviour, because other ops in the list may still need to commit. Rejected: making `Tx::claim_lease` refuse to commit an otherwise empty transaction, which changes the core semantics and cannot see the rest of the caller's transaction.
