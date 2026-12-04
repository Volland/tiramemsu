# Tasks

## Dependencies

- `add-memory-fork` (fork protocol, lineage, `forks()`).
- `add-memory-merge-back` (replay rules B1–B5, `merge_map`, `merge_cursor`, `merge_source`).

## 1. Shared replay

- [ ] 1.1 Extract `replay(source, base, target, opts)` from merge-back (design R2); merge-back keeps its tests green on both backends.
- [ ] 1.2 Resolve ids the old fork created that are already in the parent's `merge_map` to their parent ids.

## 2. Rebase

- [ ] 2.1 `rebase_map` table (SQLite and redb, with the merge-back tables or the next format); `ForkRebased` error with a JSON bridge code.
- [ ] 2.2 `Db::rebase` (R1, R6): fork, replay into the new fork, parent lineage on success, cleanup on failure. Annotate with `@tg: implements:: [[openspec:memory-rebase#Rebase re-forks and replays]]`.
- [ ] 2.3 Conflict policy applied to the new fork (R3). Annotate with `@tg: implements:: [[openspec:memory-rebase#Conflicts land in the branch]]`.
- [ ] 2.4 `rebase_map`, report map, `View::resolve_rebased` (R4). Annotate with `@tg: implements:: [[openspec:memory-rebase#New ids are mapped and resolvable]]`.
- [ ] 2.5 `sys:rebasedFrom`, `rebased` state, `ForkRebased` in merge-back (R5). Annotate with `@tg: implements:: [[openspec:memory-rebase#Lineage records the rebase]]`.
- [ ] 2.6 Provenance rows naming the original writer; merge-back carries them (R7). Annotate with `@tg: implements:: [[openspec:memory-rebase#Provenance survives rebase]]`.
- [ ] 2.7 `Db::preview_rebase` into a temporary fork. Annotate with `@tg: implements:: [[openspec:memory-rebase#Rebase preview writes nothing]]`.

## 3. Surfaces

- [ ] 3.1 JSON bridge `previewRebase`, `rebase`; Node and Python wrappers with typed reports.
- [ ] 3.2 `tm rebase [--dry-run] [--prefer parent|child]`.
- [ ] 3.3 MCP `preview_rebase`, `rebase` with fork permission. Annotate with `@tg: implements:: [[openspec:memory-rebase#Agents rebase with fork permission]]`.

## 4. Tests

- [ ] 4.1 `crates/tiramemsu/tests/rebase.rs`, on both backends: one test per scenario of `memory-rebase`, each with one `@tg: verifies::` comment directly above it.
- [ ] 4.2 Property test: for random parent and fork histories without conflicts, rebase then merge-back gives the parent the same live content as a direct merge-back.
- [ ] 4.3 Property test: rebasing twice in a row with no new writes changes no live content in the second new fork.

## 5. Documentation

- [ ] 5.1 `lat.md/branching.md` (mark D75–D77 accepted), the site article `branches-and-merge.html`; `tg check`, `tg ontology check`, `openspec validate add-memory-rebase`.
