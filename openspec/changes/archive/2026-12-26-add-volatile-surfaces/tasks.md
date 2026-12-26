# Tasks

Tasks assume the proposed answers to the open questions of design.md (`LeaseHeld` with the decoded holder, a 24 h default MCP TTL cap, `tm volatile` included, exit status 3); change them here if the answers differ.

## 1. Core and bridge

- [x] 1.1 `Error::LeaseHeld { holder, expires_at }` in `crates/tm-core/src/error.rs`, JSON code `LeaseHeld` in `bindings/json/src/lib.rs`; verified by a unit test of the code mapping.
- [x] 1.2 Transaction ops `setVolatile`, `clearVolatile`, `claimLease` (with `require`), `releaseLease`, `pruneLeases` in `bindings/json/src/tx.rs`, with required instants (epoch ms or RFC 3339) and the results of the spec; verified by bridge tests 3.1.
- [x] 1.3 Read ops `lease` and `leases` in `bindings/json/src/read.rs`, `null` / `[]` outside a now view; verified by bridge tests 3.1.
- [x] 1.4 Annotate the bridge op handlers with `@tg: implements:: [[openspec:volatile-state#Volatile values and leases are bridge operations]]` and the `require` path with `@tg: implements:: [[openspec:volatile-state#A required claim aborts its transaction]]`.

## 2. Bindings, MCP and CLI

- [x] 2.1 Node: `Tx.setVolatile`, `clearVolatile`, `claimLease`, `releaseLease`, `pruneLeases`, `View.lease`, `View.leases`, `Database.claimLease`, types in `index.d.ts`; `npm test` passes.
- [x] 2.2 Python: `TxBuilder.set_volatile`, `clear_volatile`, `claim_lease`, `release_lease`, `prune_leases`, `View.lease`, `View.leases`, `Database.claim_lease` (the native `.pyi` stub is unchanged: the methods are pure Python over the bridge); `pytest` passes.
- [x] 2.3 Annotate the Node and Python methods with `@tg: implements:: [[openspec:volatile-state#Bindings expose volatile values and leases]]`.
- [x] 2.4 MCP: write tools `set_volatile`, `clear_volatile`, `claim_lease` (`at` optional, `until` or `ttlMs`, `require`, TTL cap option `--max-lease-ttl`), `release_lease`, `prune_leases` and read tool `leases`, all with `branch`; hidden in read-only mode; annotated `@tg: implements:: [[openspec:volatile-state#MCP tools claim and release leases]]`; verified by MCP tests 3.4.
- [x] 2.5 CLI: `crates/tiramemsu-cli/src/lease.rs` with `tm lease claim|release|list|prune` and `tm volatile set|clear|get`, `--at` defaulting to the wall clock, `--ttl`, `--json`, exit status 3 for a held claim; annotated `@tg: implements:: [[openspec:volatile-state#The tm CLI manages leases and volatile values]]`; verified by CLI tests 3.5.

## 3. Tests

- [x] 3.1 `bindings/json/tests/bridge.rs`: one test each with `@tg: verifies::` for `#Volatile values and leases are bridge operations#Claim over the bridge`, `#Volatile values set and cleared`, `#Leases outside a now view`, plus `InvalidLease` for `until <= at`; run on SQLite and redb.
- [x] 3.2 Bridge test with `@tg: verifies:: [[openspec:volatile-state#A required claim aborts its transaction#Claim and work are atomic]]`: neither the lease nor the assertion is written.
- [x] 3.3 Node and Python tests running the same lease script, each annotated `@tg: verifies:: [[openspec:volatile-state#Bindings expose volatile values and leases#Same story in both bindings]]`.
- [x] 3.4 `crates/tiramemsu-mcp/tests/server.rs`: `@tg: verifies::` for `#MCP tools claim and release leases#Agent claims without a clock` (reported `at`, `expiresAt = at + ttlMs`) and `#Read-only server`; a `branch` claim lands in the fork only.
- [x] 3.5 `crates/tiramemsu-cli/tests/cli.rs`: `@tg: verifies:: [[openspec:volatile-state#The tm CLI manages leases and volatile values#Held claim from the shell]]` (exit 3, nothing written), on a SQLite and a redb file.

## 4. Documentation

- [x] 4.1 Record decisions V1–V6 in lat.md as `Decision` sections (status proposed until the open questions are answered, then accepted) with `motivated_by::` edges as in design.md, and the clock rule as a `Constraint` with `constrains:: [[openspec:volatile-state#MCP tools claim and release leases]] {strength: must}`; only edge names from `tg ontology`.
- [x] 4.2 Update [[storage#Leases]] and [[storage#Volatile Table]] (surfaces, who supplies the instant), [[bindings#JSON Bridge]], [[api#Bindings]], [[api#MCP Tools]], [[backends#Backend Detection and CLI]]; add a [[changes]] entry; make sure `volatile-state` is in the `openspec:` frontmatter of `lat.md/storage.md`.
- [x] 4.3 Remove "Not yet in the bindings, the CLI or the query languages" from the leases entry of `CHANGELOG.md` [Unreleased] and add the surfaces; add a recipe to the MCP memory article (`site/articles/mcp-memory.html`) for claiming a task.
- [x] 4.4 Run `tg check`, `tg ontology check`, `tg trace volatile-state --gaps` and `openspec validate add-volatile-surfaces --strict`; close every gap they report.
