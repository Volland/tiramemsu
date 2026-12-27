# LangGraph store and checkpointer

## Why

LangGraph is the default Python agent stack. It takes long-term memory through `BaseStore` (namespaced JSON items with optional semantic search) and thread state through `BaseCheckpointSaver`; both are interfaces a third party implements (`langgraph-checkpoint` 4.4.2, `libs/checkpoint/langgraph/store/base/__init__.py` and `libs/checkpoint/langgraph/checkpoint/base/__init__.py` on `main`, read 2026-12-26). The stores LangGraph ships overwrite an item on `put` and drop it on `delete`. A tiramemsu store keeps every earlier value, answers "what did the agent remember at this checkpoint", and reports evidence with search hits.

The roadmap places this in 0.16 "Fits your stack": separate packages over the bindings, the core unchanged.

## What Changes

- **A new Python package `tiramemsu-langgraph`** over the `tiramemsu` binding, depending on `langgraph-checkpoint>=4,<5`. It adds nothing to the core, the JSON bridge or the `tiramemsu` package.
- **`TiramemsuStore(BaseStore)`.** `batch` and `abatch` over `GetOp`, `PutOp`, `SearchOp` and `ListNamespacesOp`. A namespace is a named graph; an item is a node whose top-level value fields are statements; `put` of a changed item supersedes only the fields that changed and retracts removed ones; `delete` (and `put` with `None`) retracts with a reason; `search` with a query is hybrid recall over the indexed fields, with LangGraph's `IndexConfig` (`dims`, `embed`, `fields`) supplying the embeddings. Filters use LangGraph's operators. TTL is not supported.
- **Provenance.** Author and source on every transaction from the store's configuration or a `with store.provenance(...)` block; an optional confidence layer per put.
- **Additions outside `BaseStore`.** `store.as_of(ref)` returns a read-only store for a past transaction, tag or instant; `store.history(namespace, key)` returns every value an item had, with when and why it changed; `store.search_with_evidence(...)` returns hits with the store's evidence.
- **`TiramemsuSaver(BaseCheckpointSaver)`.** Checkpoints, channel blobs and pending writes as statements in the same file as the store, one transaction per `put`. Each checkpoint records its transaction, so `saver.store_view(config)` reads the store as it was when that checkpoint was written. `delete_thread`, `delete_for_runs` and `prune` retract; nothing is deleted, and the file does not shrink.
- **Optional thread forks.** A store can route a thread's writes to a forked file, found from the running graph's `thread_id`, and merge it back through the parent's merge policy.

Not in this change: a JavaScript counterpart over `@tiramemsu/node` for `@langchain/langgraph-checkpoint` (open question), CrewAI and LlamaIndex backends (`add-python-framework-memory`), TTL sweeps, extraction from conversation (`tiramemsu-ingest`).

## Capabilities

### New Capabilities

- `langgraph-store`: `TiramemsuStore`: how LangGraph namespaces, items, puts, deletes and searches map onto named graphs, statements, supersede, retract and hybrid recall, and where the mapping is lossy.
- `langgraph-checkpointer`: `TiramemsuSaver`: how LangGraph threads, checkpoints, pending writes and deletes map onto statements, transactions and forks.

### Modified Capabilities

None. Both classes use existing Python binding operations only.

## Impact

- Code: a new package directory (proposed `integrations/langgraph/`; see design Open questions) with `src/tiramemsu_langgraph/`, `tests/` (pytest against real files, plus LangGraph's own store and checkpointer conformance tests where the package exposes them), `pyproject.toml`, `README.md`; a CI job beside `.github/workflows/python-wheels.yml`. No change under `crates/` or `bindings/`.
- Dependencies: `tiramemsu` (same minor as the release), `langgraph-checkpoint>=4,<5`; `langgraph` only for tests and for `get_config` in thread forks.
- lat.md: [[bindings]] (a new section), [[bindings#Python]], [[api#Bindings]], [[data-model#Named Graphs]], [[query#Hybrid Recall]], [[time-model#Checkpoints]], [[branching#A Branch Is A Forked File]], [[recipes#Provenance From Transaction Metadata]], [[roadmap#Milestones]].
- Binding constraints: [[constraints#Never Forget]] constrains `delete`, `put` of `None`, `delete_thread`, `delete_for_runs` and `prune`; [[constraints#Single Writer]] (`abatch` runs the blocking call in a worker thread, one write at a time); the store never calls a model ([[query#Vector Recall#Embeddings And Models]]), so embeddings come from the caller's `IndexConfig`.
- Requirements added: [[openspec:langgraph-store#Package implements BaseStore]], [[openspec:langgraph-store#Namespaces are named graphs]], [[openspec:langgraph-store#Put writes only what changed]], [[openspec:langgraph-store#Delete retracts with a reason]], [[openspec:langgraph-store#Search is hybrid recall over indexed fields]], [[openspec:langgraph-store#Filters use LangGraph operators]], [[openspec:langgraph-store#Writes carry provenance from the application]], [[openspec:langgraph-store#Past values are readable]], [[openspec:langgraph-store#TTL is not supported]], [[openspec:langgraph-store#Threads can write to a fork]], [[openspec:langgraph-checkpointer#Package implements BaseCheckpointSaver]], [[openspec:langgraph-checkpointer#Checkpoints are statements in one transaction]], [[openspec:langgraph-checkpointer#A checkpoint reads the store as it was]], [[openspec:langgraph-checkpointer#Thread deletion retracts]], [[openspec:langgraph-checkpointer#Copying a thread copies its checkpoint tree]].
