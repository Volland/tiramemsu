# Tasks

Applied on 2026-12-27 with the design's proposed answers: 1 Python first, the plan JSON (`tiramemsu-ingest-plan/1`) and the run record are the contract for a later Node port; 2 every conflict stays manual in 0.16; 3 `keep_both` is refused on cardinality-one predicates; 4 the layer vocabulary is `urn:tiramemsu:ingest:`; 5 facts carry a quote layer and raw messages are not stored; 6 no shared package or module with `tiramemsu-memory`; 7 one generic prompt and schema ship. Following `add-python-framework-memory`, the package is in `integrations/ingest/`, not `integrations/python/tiramemsu-ingest/`. Decisions are I1–I14 in `lat.md/ingest.md`. Found while implementing: the bridge's `upsert` op takes no `as` name, so source nodes are IRIs keyed by the source (I13); a supersede patch cannot reference a node made in the same transaction, so a new entity that supersedes gets an IRI (I14); a predicate with no declared cardinality can conflict, a declared `many` cannot; forking records a transaction in the parent, so the Review before merge scenario now says the parent's only new transaction is the fork record. Task 1.2's job and task 6.4's workflow are written but not yet verified: they need a pushed branch and a TestPyPI token, so those two stay open.

## 1. Package scaffold

- [x] 1.1 Create `integrations/ingest/` (was `integrations/python/tiramemsu-ingest/`) with `pyproject.toml` (name `tiramemsu-ingest`, dependency `tiramemsu` only, extra `test`), `py.typed`, README stub; verify a fresh-venv install pulls no model provider package (`pip install` then `pip list`) and `mypy --strict` passes.
- [x] 1.2 Add a CI job that builds the binding wheel, installs the package and runs its tests with the network disabled; verify it runs green on a branch. (2026-12-27: the step passed in the `python` jobs of CI run 52131020156.)
- [x] 1.3 Test fixtures: a scripted model callable (responses keyed by request), a stub embedder, and a store seeded with the time-travel story of [[bindings#Test Strategy]]; verify a smoke test opens the seeded store.

## 2. Sources and extraction

- [x] 2.1 `Conversation` (messages with id, role, speaker, timestamp) and `Document` (URI, text, timestamp, metadata) with chunking; `Vocabulary` of allowed predicates (IRI, label, object kind, cardinality read from the store's schema); verify unit tests for chunk boundaries and vocabulary loading.
- [x] 2.2 The model protocol (`ModelRequest`, `ModelResponse`), the default extraction prompt and JSON schema, candidate parsing; validation of predicate, confidence, quote and term rules (reserved namespaces refused); verify the unknown-predicate and quote-not-in-source scenarios.
- [x] 2.3 Relative time resolution against the source timestamp, keeping the original expression; verify the "since last March" scenario and the no-timestamp case.
- [x] 2.4 Annotate code with `@tg: implements:: [[openspec:memory-ingest#The caller supplies the model]]`, `#Candidate facts are validated`, `#Relative time is resolved against the source`.
- [x] 2.5 `tests/test_extract.py`, one test per scenario with `@tg: verifies:: [[openspec:memory-ingest#<Requirement>#<Scenario>]]` above it (Scripted model no network, No embedding callable, Unknown predicate, Quote not in source, Since last March); verify `pytest` passes with the network disabled.

## 3. Resolution and planning

- [x] 3.1 Entity resolution by `text_search` over label predicates and, with `embed`, `vector_search`; threshold and margin; ambiguity items; shared new nodes within a plan; verify the existing-entity and two-close-matches scenarios.
- [x] 3.2 Rule planner: assert, confirm, derive with premises, conflict items, already-recorded detection by source layer and `sys:source`; refuse any assert on a cardinality-one predicate over a different live value; verify the new-fact, same-fact, inference, moved-city and same-conversation-twice scenarios.
- [x] 3.3 Conflict resolution API (`plan.resolve(item, "supersede", valid_from=)`, `"keep_both"`, `"skip"`, or a resolver callable); `keep_both` refused on cardinality one; verify the caller-resolves-by-supersede scenario including the history view.
- [x] 3.4 Layers and transaction metadata: confidence, source and quote layers, source node upsert, typed-layer declaration on first use, `tx.meta` for `sys:author`, `sys:source`, `sys:reason`; verify the layers and conflict-review scenarios with `View.conflicts(confidence=, source=)`.
- [x] 3.5 Annotate code with `@tg: implements::` for `[[openspec:memory-ingest#Entities are resolved against memory]]`, `#Each candidate is planned by rule`, `#Conflicts are surfaced`, `#Writes carry source author and confidence`, `#Re-ingesting a source is idempotent`.
- [x] 3.6 `tests/test_plan.py`, one test per scenario with `@tg: verifies::` above it (Existing entity reused, Two close matches, New fact, Same fact from a new source, Inference with premises, Moved city, Caller resolves by supersede, Layers and metadata, Conflict review reads them, Same conversation twice); verify `pytest` passes.

## 4. Preview, apply and fork review

- [x] 4.1 `ingest()` returns `IngestPlan` with `base_t`, ops, items and `preview = transact(ops, dry_run=True)`; plan JSON serialization; verify the nothing-committed scenario checks the latest transaction and event log.
- [x] 4.2 `plan.apply(partial=False)`: `UnresolvedItems`, revalidation past `base_t`, `StalePlan`, one transaction; verify the unresolved-items and memory-changed scenarios.
- [x] 4.3 `plan.apply(into_fork=label, fork_dir=)`: fork or reuse by label, apply there, return `preview_merge_back`; verify the review-before-merge scenario.
- [x] 4.4 Annotate code with `@tg: implements::` for `[[openspec:memory-ingest#Dry run by default]]`, `#Apply is explicit and atomic`, `#Apply into a fork for review`.
- [x] 4.5 `tests/test_apply.py`, one test per scenario with `@tg: verifies::` above it (Nothing committed, Unresolved items block apply, Memory changed under the plan, Review before merge); verify `pytest` passes.

## 5. Evaluation hook

- [x] 5.1 Run records (JSON with inputs, model requests and responses, items, ops, preview, report, timings, usage), observers for extract, resolve, plan and apply, and `RecordedModel` replay by request hash; verify the replay and observer scenarios.
- [x] 5.2 Annotate code with `@tg: implements:: [[openspec:memory-ingest#Runs are recorded for evaluation]]`; write `tests/test_runs.py` with `@tg: verifies::` above the Replay reproduces the plan and Observer sees each step tests; verify `pytest` passes.
- [x] 5.3 Document the run-record schema in the README for Track E, with a ten-line example that ingests sessions and asks a question as of a time; verify the example runs with the scripted model.

## 6. Docs, lat.md and release

- [x] 6.1 Record the design's decisions in a new `lat.md/ingest.md` (`type: Decision`, `openspec: [memory-ingest]` in frontmatter) with typed edges (`- motivated_by:: [[constraints#Never Forget]]`, `[[constraints#Single Writer]]`, `[[time-model#Operations#Cardinality One]]`), and add `- constrains:: [[openspec:memory-ingest#Conflicts are surfaced]] {strength: must}` under `lat.md/constraints.md#Never Forget`; verify `tg ontology check`.
- [x] 6.2 Update [[bindings#Python]] with a companion paragraph, [[api#Bindings]] with a row, [[data-model#Layers]] with the ingest layer vocabulary, and `lat.md/roadmap.md`; verify `tg check`.
- [x] 6.3 README: model wrappers for OpenAI, Anthropic, Ollama and LiteLLM as copyable snippets (not dependencies), the dry-run → resolve → apply flow, fork review; verify each snippet type-checks with `mypy`.
- [ ] 6.4 PyPI workflow for the pure-Python package (tag `tiramemsu-ingest-v*`); verify a TestPyPI dry run.
- [x] 6.5 Run `tg check`, `tg ontology check`, `tg trace memory-ingest --gaps` and `openspec validate add-ingest-companion --strict`; close every gap reported.
