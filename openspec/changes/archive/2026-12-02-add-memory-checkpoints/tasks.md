# Tasks

## 1. Vocabulary and errors

- [x] 1.1 Add `SYS_TAG`, `SYS_RESTORED_FROM` and `SYS_REVERTED_TO` to `crates/tm-core/src/vocab.rs`, and make all three engine-owned in `crates/tm-core/src/engine/reserved.rs`. Verify with a unit test: a user assert of each fails with `ReservedNamespace`.
- [x] 1.2 (also `InvalidTag`, for names that are empty, too long, hold a control character, or read as a number or `now`) Add `TagExists`, `TagNotFound` and `InvalidTx` to `crates/tm-core/src/error.rs`, with JSON bridge error codes. Verify with `cargo test -p tm-core error`.

## 2. Tags and references

- [x] 2.1 (as implemented: `crates/tm-core/src/checkpoint.rs`, on the backend-neutral `TxHandle` over a new engine-owned `write_engine` primitive in both engines) Implement `Tx::tag(name, at)`, `Tx::untag(name)` and tag listing in a new `crates/tm-core/src/engine/checkpoint.rs`, following design C1. Check name validity, live uniqueness and `at ≤ last t`. Annotate with `@tg: implements:: [[openspec:memory-checkpoints#Tags name committed transactions]]`.
- [x] 2.2 Implement `Db::tags`, `Db::resolve(ref)` and `Db::at_tag(name)` in `crates/tiramemsu/src/db.rs`, over both the SQL and storage-trait read paths. Annotate with `@tg: implements:: [[openspec:memory-checkpoints#References resolve to transactions]]`.
- [x] 2.3 Write tests in a new `crates/tiramemsu/tests/checkpoints.rs` for the scenarios Tag the current state, Duplicate live name, Reuse after untag, Future transaction, Users cannot forge tags, View at a tag equals asOf and Unknown reference. Put one `@tg: verifies:: [[openspec:memory-checkpoints#<Requirement>#<Scenario>]]` directly above each test. Verify with `cargo test -p tiramemsu --test checkpoints`.

## 3. Diff

- [x] 3.1 (as implemented: one function over `ReadStore`, used by SQLite through `SqlStore` and by redb directly, so no twin was needed) Implement the net diff from events in range (design C2) in a new `crates/tm-core/src/diff.rs`, with the storage-trait twin in `crates/tm-store/src/read.rs`. Cover statement and content modes, transient statements, supersede pairs, the swapped range, budgets and the limit. Annotate with `@tg: implements:: [[openspec:memory-checkpoints#Net diff between two moments]]`.
- [x] 3.2 Expose `Db::diff(from, to, DiffOptions)` and `View`-level plumbing in `crates/tiramemsu/src/{db,view}.rs`. Verify with `cargo test -p tiramemsu diff`.
- [x] 3.3 Write tests for Assert, retract and supersede in range, Transient statement and Reversed range. Add a proptest for Diff replays exactly, next to the Time Travel proptests. Add `@tg: verifies::` comments. Verify with `cargo test -p tiramemsu --test checkpoints`.

## 4. Revert

- [x] 4.1 Implement `Tx::revert_to(ref, RevertOptions)` in `crates/tm-core/src/engine/checkpoint.rs` (design C3):
  - retract before restore;
  - restore references-first with an eid remap, reusing the ordering and derive path of `crates/tm-core/src/engine/bundle.rs`;
  - write `restoredFrom` and `revertedTo`;
  - honor `tag_before`;
  - return `RevertReport`.

  Annotate with `@tg: implements:: [[openspec:memory-checkpoints#Revert restores content without deleting history]]`.
- [ ] 4.2 (partial: commit-time checks run on the revert transaction; skipping erased content waits for `add-crypto-shredding`) Implement skipping erased content, transitively, with `RevertReport.erased` (design C4), and confirm that commit-time schema, Datalog and ELPI checks run on the revert transaction. Annotate with `@tg: implements:: [[openspec:memory-checkpoints#Revert respects constraints and erasure]] {confidence: partial}` until `add-crypto-shredding` lands.
- [x] 4.3 Implement `Db::preview_revert(ref)` in `crates/tiramemsu/src/review.rs` through speculation (design C5). Annotate with `@tg: implements:: [[openspec:memory-checkpoints#Revert preview]]`.
- [ ] 4.4 (partial: all but Enforced constraint failure and Erased content stays erased, which need erasure) Write tests, each with its `@tg: verifies::` comment:
  - Undo a bad import;
  - Layers and graph memberships come back;
  - History is kept (compare `asOf` of every earlier `t` before and after);
  - Revert can be undone;
  - Content mode hides a revert;
  - Unique conflict with a later statement;
  - Enforced constraint failure (with a sealed-term stub behind a cfg);
  - Erased content stays erased;
  - Preview matches the revert;
  - Preview reports a failure.

  Add the proptest Revert equals the past. Verify with `cargo test -p tiramemsu --test checkpoints`.

## 5. Surfaces

- [x] 5.1 JSON bridge:
  - reads `tags`, `resolve`, `diff` and `previewRevert` in `bindings/json/src/read.rs`;
  - transaction ops `tag`, `untag` and `revertTo` in `bindings/json/src/tx.rs`;
  - `asOf` with `tag`.

  Annotate with `@tg: implements:: [[openspec:memory-checkpoints#Checkpoint surfaces]] {confidence: partial}`. Write a test for the Bridge round trip scenario with its `@tg: verifies::` comment, and verify with `cargo test -p tiramemsu-json`.
- [x] 5.2 Add Node and Python wrappers and type stubs (`.pyi`, `.d.ts`). Verify with the binding test suites (`npm test` in `bindings/node`, `pytest` in `bindings/python`).
- [x] 5.3 Add the `tm` CLI subcommands `tag`, `untag`, `tags`, `diff` (text and JSON output) and `revert [--dry-run]` in `crates/tiramemsu-cli/src/main.rs`. Write a test for CLI dry run with its `@tg: verifies::` comment.
- [x] 5.4 Add the MCP tools `checkpoint`, `checkpoints` and `diff`, and `revert` only under `--allow-revert`, all refused in read-only mode, in `crates/tiramemsu-mcp/src/{config,tools}.rs`. Annotate with `@tg: implements:: [[openspec:memory-checkpoints#Agent access to revert is opt-in]]`. Write tests for Revert hidden by default, Read-only refuses writes and Agent rolls back, each with its `@tg: verifies::` comment.
- [x] 5.5 (as implemented: every test in `crates/tiramemsu/tests/checkpoints.rs` runs on both backends through `each` and compares the results) Add the operation sequence with tags, diffs and a revert to `crates/tiramemsu/tests/backends.rs` for the scenario Same result on both backends, with its `@tg: verifies::` comment. Verify with `cargo test -p tiramemsu --test backends --features redb`.

## 6. Documentation

- [x] 6.1 Add a `Checkpoints` section to `lat.md/time-model.md` covering tags, diff and revert, contrasted with Speculative Transactions, and list `memory-checkpoints` in its `openspec:` frontmatter.
- [x] 6.2 Record decisions C1–C7 as typed `Decision` sections, continuing the D-numbering in `lat.md/overview.md#Decision Record`. Use `motivated_by::` edges to Never Forget, Event Log, Speculative Transactions and Erasure, and add `constrains::` edges from the Never Forget and backend-parity constraints to the new requirements.
- [x] 6.3 Update the Non-Goals wording in `lat.md/overview.md`: no heads inside a file, and branches will be forks merged by `add-memory-merge`.
- [x] 6.4 (as implemented: the tests trace to the OpenSpec scenarios with `@tg: verifies::`, so no `tests.md` group was added) Update the other lat.md sections:
  - Reserved Namespaces in `lat.md/data-model.md` (the three new predicates);
  - MCP Tools in `lat.md/api.md`;
  - add a roadmap row;
  - add a `Memory Checkpoints` group to `lat.md/tests.md` that mirrors the scenarios.
- [x] 6.5 Run `tg check`, `tg ontology check` and `tg trace memory-checkpoints --gaps`, and close every gap reported.
- [x] 6.6 Run `cargo clippy --workspace --all-features` and `cargo test --workspace`. Both must pass.

## Workflow follow-up

- Archive with `openspec archive add-memory-checkpoints` after release.
- Phase 2: a `Db::fork(path, origin)` change on top of `add-memory-merge`.
