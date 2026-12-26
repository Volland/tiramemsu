# Tasks

Open questions 1 and 2 in design.md (package split and directory) change the layout below; settle them before group 1.

## 1. Package scaffold

- [ ] 1.1 Create `integrations/python/tiramemsu-memory/` with `pyproject.toml` (name `tiramemsu-memory`, dependency `tiramemsu`, extras `crewai`, `llamaindex`, `test`), `py.typed`, README stub; verify `pip install -e .[crewai,llamaindex,test]` succeeds in a fresh venv and `mypy --strict` passes on the empty package.
- [ ] 1.2 Add a CI job beside the Python binding job that builds the binding wheel, installs the package with both extras and runs its tests, plus a weekly job against the newest CrewAI and LlamaIndex; verify both jobs run green on a branch.

## 2. Shared record encoding (`framework-memory`)

- [ ] 2.1 `tiramemsu_memory.records`: record ↔ statements (vocabulary `urn:tiramemsu:memory:`), scalar and JSON metadata, scope graph naming and prefix matching; verify unit tests for the round trip and for `/project` vs `/projects`.
- [ ] 2.2 Writes: save in one transaction with scope-graph memberships; delete and reset as retractions with `sys:reason` and `sys:author` via `tx.meta`; update as supersedes, no transaction when unchanged; verify tests read the history view and the retracting transaction's reason.
- [ ] 2.3 Embeddings: define the configured model once, `set_embedding` on the content statement, dimension check before the transaction, `unembedded()`; verify the no-vector and wrong-dimension scenarios.
- [ ] 2.4 Evidence: map `VectorHit`/`RecallHit` evidence to the `tiramemsu` metadata key and refuse that key on save; verify the evidence scenario with a confirmation by a second author.
- [ ] 2.5 `as_of(tx=, tag=)` read-only adapters raising `PermissionError` on every write method before any call to the store; verify the latest transaction number is unchanged.
- [ ] 2.6 Annotate the implementing code: `@tg: implements:: [[openspec:framework-memory#Records are nodes with statements]]`, `#Scopes are named graphs`, `#Deletes are retractions with a reason`, `#Embeddings are supplied by the caller`, `#Results carry evidence`, `#Past views are read-only`; verify with `tg edges --type implements`.
- [ ] 2.7 Write `tests/test_records.py` with one test per scenario, each with `@tg: verifies:: [[openspec:framework-memory#<Requirement>#<Scenario>]]` directly above it (Round trip, One statement per field, Prefix covers sub-scopes, Forgotten record stays in history, Reset of a scope, No vector no embedding, Wrong dimension, Evidence on a hit, Read the past refuse writes); verify `pytest` passes.

## 3. CrewAI backend (`crewai-memory`)

- [ ] 3.1 `TiramemsuStorage(path | Database, model=, dimensions=, author=, reason_prefix=)` implementing all `StorageBackend` methods, async mirrors via `asyncio.to_thread`; verify a protocol conformance test and an end-to-end crew test with a stub embedder (no network).
- [ ] 3.2 Search with scope graphs, category and metadata filters by over-fetch until `limit` or all candidates; `min_score` on similarity; verify the 50-record filter scenario.
- [ ] 3.3 `update` per-field supersede, `KeyError` for an unknown id; `last_accessed` as a volatile value (requires `add-volatile-surfaces`); verify the content-change, no-change and touch scenarios.
- [ ] 3.4 Storage factory: `register()` calls `set_memory_storage_factory` with a factory that claims only `tiramemsu:` specs; verify `"tiramemsu:./crew.db"` and `"lancedb"`.
- [ ] 3.5 Annotate code with `@tg: implements::` for `[[openspec:crewai-memory#StorageBackend protocol]]`, `#Vector search within a scope`, `#Update supersedes`, `#Access time is volatile`, `#Storage spec string`.
- [ ] 3.6 `tests/test_crewai.py`, one test per scenario with `@tg: verifies:: [[openspec:crewai-memory#<Requirement>#<Scenario>]]` above it (Protocol conformance, Async mirrors, Filters do not lose hits, Score is the store's similarity, Content change keeps the old value, No change no transaction, Touch without history, String selects the backend); verify `pytest -k crewai` passes.
- [ ] 3.7 README section for CrewAI: install, `Memory(storage=...)`, what `forget` does here, reading history with SPARQL; verify the snippet runs in the doc test.

## 4. LlamaIndex chat store and block (`llamaindex-memory`)

- [ ] 4.1 `TiramemsuChatStore(AsyncDBChatStore)`: messages as nodes with key, position, role, content and kwargs; deletes as retractions with reasons; archive as a superseded status; verify the ordered-history, deleted-message and archive scenarios.
- [ ] 4.2 `TiramemsuMemoryBlock(BaseMemoryBlock[str])`: `_aget` as one hybrid recall with evidence text, `atruncate` by rank, `_aput` storing records or calling `writer`; optional `embed_fn` or `BaseEmbedding`; verify with `Memory.from_defaults(chat_store=..., memory_blocks=[...])` and a mock LLM.
- [ ] 4.3 Annotate code with `@tg: implements::` for `[[openspec:llamaindex-memory#Chat store keeps every message]]`, `#Archive is a status change`, `#Memory block recalls with evidence`, `#Memory block stores flushed messages`.
- [ ] 4.4 `tests/test_llamaindex.py`, one test per scenario with `@tg: verifies:: [[openspec:llamaindex-memory#<Requirement>#<Scenario>]]` above it (Ordered history, Deleted message in history, Archived messages, Recall shows provenance, Truncate by rank, Flushed messages become records, Writer hook); verify `pytest -k llamaindex` passes.
- [ ] 4.5 README section for LlamaIndex; verify the snippet runs in the doc test.

## 5. Docs, lat.md and release

- [ ] 5.1 Record the design's decisions in a new `lat.md/integrations.md` (`type: Decision`, `openspec: [framework-memory, crewai-memory, llamaindex-memory]` in frontmatter), each with typed edges such as `- motivated_by:: [[constraints#Never Forget]]`, and add `- constrains:: [[openspec:framework-memory#Deletes are retractions with a reason]] {strength: must}` under `lat.md/constraints.md#Never Forget`; verify `tg ontology check`.
- [ ] 5.2 Update [[bindings#Python]] with an adapters paragraph and [[api#Bindings]] with a row for `tiramemsu-memory`; add the change to `lat.md/roadmap.md`; verify `tg check`.
- [ ] 5.3 PyPI workflow for the pure-Python package (trusted publishing, tag `tiramemsu-memory-v*`) and a line in `docs/python-publishing.md`; verify a TestPyPI dry run.
- [ ] 5.4 Site article "CrewAI and LlamaIndex memory that never forgets", with the history query for a forgotten record; verify the code in it runs.
- [ ] 5.5 Run `tg check`, `tg ontology check`, `tg trace framework-memory --gaps`, `tg trace crewai-memory --gaps`, `tg trace llamaindex-memory --gaps` and `openspec validate add-python-framework-memory --strict`; close every gap reported.
