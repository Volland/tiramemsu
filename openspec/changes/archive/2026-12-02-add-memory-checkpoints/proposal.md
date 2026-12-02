# Memory checkpoints: tag, diff and revert

Phase 1 of git-like memory. Phase 2 (fork a file under a new origin and merge it back) builds on `add-memory-merge` and is not part of this change. There are no branches inside a file: decision D18 stays ([[time-model#Speculative Transactions]]).

## Why

Agents need to say "remember this point", "what changed since then" and "go back to it". The market research of 2026-12-01 shows where demand concentrates:

- **Fork-and-rollback is what ships and sells.** LangGraph forks from any checkpoint, Claude Code has `/rewind`, E2B forks sandboxes, Neon sells snapshots as agent checkpoints, and ChronoMem argues that memory systems are "forward-only".
- **Memory products lack it.** Mem0 and Zep keep history, but have no rollback or diff.

Tiramemsu already stores everything needed:

- every transaction (`tx` table);
- every event (`event` view, `events_since`);
- every past state (`asOf(t)`).

What is missing is three things:

- names for moments;
- a net difference between two moments;
- a way back that keeps history, so it obeys [[time-model#Never Forget]].

## What Changes

- **Checkpoints (tags).** `Tx::tag(name, at)` names a committed transaction with an engine-owned statement `(tx sys:tag "name")`, and `Tx::untag(name)` retracts it.
  - A name is unique among live tags, so it can be reused after untag.
  - Tags are history like any statement: `asOf` shows which tags existed then.
  - `Db::tags()` lists the live tags.
  - `Db::resolve(ref)` turns a tag, a transaction number or `now` into a transaction number.
- **Views at a tag.** `Db::at_tag(name)` is `as_of(t)` for the tagged transaction. The JSON bridge `asOf` accepts `tag`.
- **Diff.** `Db::diff(from, to, DiffOptions)` returns the net change between `asOf(from)` and `asOf(to)`:
  - `added`: live at `to`, not at `from`;
  - `removed`: live at `from`, not at `to`, with each statement's retraction kind and transaction;
  - `superseded`: removed/added pairs linked by `sys:supersedes`.
  - **Modes:** `by: statement` (eids, the default) or `by: content`. Content mode pairs statements with equal `(s, p, o, valid)`, so a revert shows as no change.
  - **Order:** `from > to` is allowed and swaps the lists.
  - **Transient statements:** with `include_transient`, statements asserted and retracted inside the range are listed separately.
  - **Size:** query budgets and a `limit` apply.
- **Revert.** `Tx::revert_to(ref, RevertOptions)` makes the now view equal in content to `asOf(ref)`, inside the caller's transaction. It never deletes or rewrites a row:
  - every statement live now but not at `ref` is retracted (`Explicit`, so cascades follow);
  - every statement live at `ref` but not now is asserted again with a new eid and its original valid time;
  - references among restored statements are remapped, and derived statements are restored through `derive` with remapped supports;
  - each restored statement gets a `sys:restoredFrom` link to its original eid;
  - the transaction records `(tx sys:revertedTo <tx of ref>)`.
  - **What is not touched:** tags, volatile values, embeddings and derived indexes stay as they are. Restored statements appear in `unembedded`.
  - **What can fail:** schema checks, unique constraints and Datalog `error` constraints apply to the result, and any failure fails the whole revert.
  - **Erased content stays erased:** a statement whose content was erased is not restored and is reported.
  - **Options:** `tag_before: Some(name)` tags the state just before the revert, so the revert can itself be undone.
- **Preview.** `Db::preview_revert(ref)` runs the revert as a dry run, like `preview_bundle` does for bundles. It reports retractions, restorations, cascades, constraint failures and erased statements.
- **Surfaces.**
  - JSON bridge: reads `tags`, `resolve`, `diff`, `previewRevert`; transaction ops `tag`, `untag`, `revertTo`.
  - Node and Python wrappers.
  - `tm` CLI: `tm tag`, `tm untag`, `tm tags`, `tm diff`, `tm revert [--dry-run]`.
  - MCP:
    - `checkpoint` (write, refused in read-only mode);
    - `checkpoints` and `diff` (reads);
    - `revert`, only with the new `--allow-revert` server flag, refused in read-only mode.
- **Not breaking.** No storage format change: tags and links are statements under new reserved `sys:` predicates.

## Capabilities

### New Capabilities

- `memory-checkpoints`: tags on transactions, resolving references, views at a tag, net diff between two moments, revert as a compensating transaction, revert preview, and their bridge, CLI and MCP surfaces.

### Modified Capabilities

None. Existing views, events, bundles and MCP tools keep their behavior. The new MCP tools and the `--allow-revert` flag are specified in `memory-checkpoints`.

## Impact

- **Core (`crates/tm-core`):**
  - `src/vocab.rs`: `SYS_TAG`, `SYS_RESTORED_FROM`, `SYS_REVERTED_TO`, all engine-owned.
  - `src/engine/reserved.rs`: user writes of these predicates are `ReservedNamespace`.
  - New `src/engine/checkpoint.rs`: `Tx::tag`, `Tx::untag`, `Tx::revert_to`.
  - New `src/diff.rs`: net diff from two transaction-time scans, and over the storage trait in `crates/tm-store/src/read.rs`.
  - `src/error.rs`: `TagExists`, `TagNotFound`, `InvalidTx`, `RevertConflict`.
- **Facade (`crates/tiramemsu`):**
  - `src/db.rs`: `tags`, `resolve`, `at_tag`, `diff`.
  - `src/review.rs`: `preview_revert`, next to `preview_bundle`.
  - `src/view.rs`: SQLite and redb paths.
- **Bindings:** `bindings/json/src/{read,tx}.rs`, Node, Python and WASM, the WASM build through the JSON bridge.
- **CLI and MCP:** `crates/tiramemsu-cli/src/main.rs`; `crates/tiramemsu-mcp/src/{config,tools}.rs`.
- **lat.md sections touched:**
  - [[time-model#Speculative Transactions]] (contrast with checkpoints);
  - [[time-model#Event Log]];
  - [[time-model#Never Forget]];
  - [[overview#Non-Goals]] (branches are forks, not heads inside a file);
  - [[overview#Decision Record]] (new decisions);
  - [[data-model#Vocabulary Mapping#Reserved Namespaces]];
  - [[api#MCP Tools]];
  - [[roadmap]];
  - [[tests]] (a new Memory Checkpoints group).
- **Binding decisions and constraints:**
  - D18 (no persistent branches; speculation starts from now) is kept;
  - Never Forget (no row deleted; `t_ret` set once) constrains revert to retract and re-assert;
  - Event Log correctness (`asOf(t)` equals replay up to `t`) is the base of diff;
  - D28 (graphs are tags on statements) means graph memberships are restored like other layers.
- **Requirements added:**
  - [[openspec:memory-checkpoints#Tags name committed transactions]]
  - [[openspec:memory-checkpoints#References resolve to transactions]]
  - [[openspec:memory-checkpoints#Net diff between two moments]]
  - [[openspec:memory-checkpoints#Revert restores content without deleting history]]
  - [[openspec:memory-checkpoints#Revert respects constraints and erasure]]
  - [[openspec:memory-checkpoints#Revert preview]]
  - [[openspec:memory-checkpoints#Checkpoint surfaces]]
  - [[openspec:memory-checkpoints#Agent access to revert is opt-in]]
- **Same on both backends:** SQLite and redb must give identical results (`crates/tiramemsu/tests/backends.rs`).

## Non-goals

- Named branches or multiple heads inside one file. A branch will be a forked file with its own origin (phase 2, on `add-memory-merge`).
- Three-way merge.
- Reverting part of the graph, such as one subject or one named graph. This can be added later as a revert filter.
- Tag syntax in SPARQL, Cypher or Datalog. Queries use the view a tag resolves to.
- Undoing a revert by deleting rows. It is undone by another revert to `tag_before`.
