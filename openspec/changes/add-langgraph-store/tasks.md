# Tasks

Applied on 2026-12-26 with the design's proposed answers: 1 no JavaScript counterpart in this change; 2 `integrations/langgraph/`, no mapping module shared yet with `add-python-framework-memory`; 3 the checkpointer ships in this change; 4 fixed deletion reasons (a provenance block may give one); 5 TTL refused; 6 `score` is the fused score; 7 thread forks through `get_config()`; 8 text-only `IndexConfig` allowed. Changed while implementing (G3, G7 in `lat.md/langgraph.md`): one `lg:index` predicate for every index path, because recall filters by a fixed predicate list; the checkpoint body is one typed blob and channel-value IRIs are computed, so there are no per-channel `lg:channelVersion` links. Found while implementing (G11–G13): reads before writes in a batch; `store_view` needs `durability="sync"` for exact step boundaries; the saver's file is 2.1 times `SqliteSaver`'s on a 100-turn chat. Task 2.7: no store conformance suite is published (none in `langgraph-checkpoint` 4.4.2, no such PyPI package); task 4.5: `langgraph-checkpoint-conformance` 0.0.3 passes at level FULL (8 of 8).

## 1. Package

- [x] 1.1 Create the package directory chosen in design Open question 2 with `pyproject.toml` (`tiramemsu-langgraph`, `tiramemsu` and `langgraph-checkpoint>=4,<5`, test extra with `langgraph` and `pytest-asyncio`), `src/tiramemsu_langgraph/`, `py.typed` and a README stub; verify `pip install -e .[test]`, `pytest` and `mypy --strict` pass on the empty package.
- [x] 1.2 The IRI encoding of namespaces, keys, fields, index paths and checkpoints (design G1, G2, G7) in one module; unit tests that every label round-trips, including spaces, `/`, `%` and non-ASCII.

## 2. Store: items, namespaces, deletes

- [x] 2.1 `TiramemsuStore.batch` for `GetOp`, `PutOp` (diff and write in one transaction, design G2) and `ListNamespacesOp` (design G1). Annotate with `@tg: implements::` for [[openspec:langgraph-store#Package implements BaseStore]], [[openspec:langgraph-store#Namespaces are named graphs]] and [[openspec:langgraph-store#Put writes only what changed]].
- [x] 2.2 Delete and `PutOp(value=None)` as `retract_matching` plus `sys:reason` (design G4). Annotate with `@tg: implements:: [[openspec:langgraph-store#Delete retracts with a reason]]`.
- [x] 2.3 `abatch` through `asyncio.to_thread` (design G6).
- [x] 2.4 `provenance()` context block and configured author and source (design G5). Annotate with `@tg: implements:: [[openspec:langgraph-store#Writes carry provenance from the application]]`.
- [x] 2.5 `supports_ttl = False` and the `PutOp` TTL check in `batch`. Annotate with `@tg: implements:: [[openspec:langgraph-store#TTL is not supported]]`.
- [x] 2.6 Tests, one per scenario, each with `@tg: verifies::` directly above the test: `Package implements BaseStore#Graph node reads and writes`, `#Async variants`; `Namespaces are named graphs#Round trip of labels`, `#Prefix and depth`, `#Deleted namespace disappears`; `Put writes only what changed#Unchanged put`, `#One field changes`, `#Nested value`; `Delete retracts with a reason#Deleted item is gone now and kept in history`, `#Deleting a missing item`; `Writes carry provenance from the application#Provenance block`, `#Value keys are data`; `TTL is not supported#TTL requested`.
- [x] 2.7 Run LangGraph's store conformance tests, if `langgraph-checkpoint` 4.x ships them, against `TiramemsuStore`; record each test skipped because of retraction or TTL semantics in the README's "Differences from LangGraph's stores" list.

## 3. Store: search, past views, thread forks

- [x] 3.1 Index statements and vectors with `ensure_embeddings`, `get_text_at_path` and `tokenize_path` (design G3); search through `View.recall`, best rank per item, filters with the six operators, then `offset` and `limit`; `search_with_evidence`. Annotate with `@tg: implements::` for [[openspec:langgraph-store#Search is hybrid recall over indexed fields]] and [[openspec:langgraph-store#Filters use LangGraph operators]].
- [x] 3.2 `as_of(ref)` read-only store and `history(namespace, key)` from a SPARQL read on the history view with `tm:addedAt`, `tm:txAdded`, `sys:author` and `sys:reason`. Annotate with `@tg: implements:: [[openspec:langgraph-store#Past values are readable]]`.
- [x] 3.3 Thread forks with `get_config()` and `close_thread` (design G9). Annotate with `@tg: implements:: [[openspec:langgraph-store#Threads can write to a fork]]`.
- [x] 3.4 Tests with `@tg: verifies::`: `Search is hybrid recall over indexed fields#Semantic hit`, `#Text only`, `#Item not indexed`; `Filters use LangGraph operators#Range filter`, `#Unknown operator`; `Past values are readable#As of a tag`, `#History of an item`; `Threads can write to a fork#Isolated thread`, `#Close merges`.

## 4. Checkpointer

- [x] 4.1 `TiramemsuSaver`: `put`, `put_writes`, `get_tuple`, `list` and async variants over the layout of design G7. Annotate with `@tg: implements::` for [[openspec:langgraph-checkpointer#Package implements BaseCheckpointSaver]] and [[openspec:langgraph-checkpointer#Checkpoints are statements in one transaction]].
- [x] 4.2 `store_view(config)` and `tag(config, name)` (design G8). Annotate with `@tg: implements:: [[openspec:langgraph-checkpointer#A checkpoint reads the store as it was]]`.
- [x] 4.3 `delete_thread`, `delete_for_runs`, `prune` with delta-chain awareness (design G10), and `copy_thread`. Annotate with `@tg: implements::` for [[openspec:langgraph-checkpointer#Thread deletion retracts]] and [[openspec:langgraph-checkpointer#Copying a thread copies its checkpoint tree]].
- [x] 4.4 Tests with `@tg: verifies::`: `Package implements BaseCheckpointSaver#Resume after interrupt`, `#Replay from an earlier checkpoint`, `#List with filter and limit`; `Checkpoints are statements in one transaction#Unchanged channel`, `#Pending writes survive`; `A checkpoint reads the store as it was#Memory at a past step`, `#Different files`; `Thread deletion retracts#Deleted thread`, `#Prune keeps what the latest needs`; `Copying a thread copies its checkpoint tree#Copy then diverge`.
- [x] 4.5 Run LangGraph's checkpointer conformance tests, if shipped, against `TiramemsuSaver`, and measure file growth for a 100-step chat graph against `SqliteSaver`; put both results in the README.

## 5. Documentation and release

- [x] 5.1 README: quick start with `StateGraph(...).compile(store=..., checkpointer=...)`, the "Differences from LangGraph's stores" list (deletes retract, the file does not shrink, fused score, TTL refused, namespace IRIs are not erasable, key order), provenance, `as_of`, `history`, `store_view`, thread forks; verify every code block runs under pytest.
- [x] 5.2 Publish job beside `.github/workflows/python-wheels.yml` (pure-Python wheel and sdist); verify with `python -m build` and `twine check`.
- [x] 5.3 lat.md: a new `bindings.md` section for the package with `openspec: [langgraph-store, langgraph-checkpointer]` in the file's frontmatter, the row in [[api#Bindings]], and [[roadmap#Milestones]]; record design G1–G10 as `Decision` sections (`status: proposed` until agreed) with `motivated_by::` edges to [[data-model#Named Graphs]], [[constraints#Never Forget]], [[constraints#Single Writer]], [[query#Hybrid Recall]], [[recipes#Provenance From Transaction Metadata]], [[time-model#Checkpoints]] and [[branching#A Branch Is A Forked File]], and `constrains::` edges from [[constraints#Never Forget]] to [[openspec:langgraph-store#Delete retracts with a reason]] and [[openspec:langgraph-checkpointer#Thread deletion retracts]] `{strength: must}`.
- [x] 5.4 `CHANGELOG.md` entry under 0.16.
- [x] 5.5 Run `tg check`, `tg ontology check`, `tg trace langgraph-store --gaps` and `tg trace langgraph-checkpointer --gaps`, close every gap, and run `openspec validate add-langgraph-store --strict`.
