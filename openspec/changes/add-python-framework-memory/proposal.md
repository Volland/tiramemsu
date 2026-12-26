# CrewAI and LlamaIndex memory backends

## Why

Agents are built in frameworks, and tiramemsu is reachable from none of them. Mem0 grew through framework integrations; tiramemsu has none ([product strategy, `docs/product-strategy.md` on branch `product-strategy`], rows "Framework integrations" and 0.16 item 2). CrewAI and LlamaIndex both expose a pluggable memory store, so a backend over the existing Python binding puts tiramemsu's history, retraction and evidence behind the API their users already call, without changing the core.

Both frameworks delete memories as a normal operation: CrewAI's unified `Memory` deletes records on `forget`, `reset` and during LLM consolidation ("can delete an existing record when the LLM judges it outdated or contradicted"), and LlamaIndex's chat store deletes and archives messages. Here each of those becomes a retraction with a reason, so the record stays in history and can be read back.

## What Changes

- **New package `tiramemsu-memory`** under `integrations/python/tiramemsu-memory`, with the extras `crewai` and `llamaindex`. It depends on the `tiramemsu` package and on the framework only through its extra. The core crates, the JSON bridge and the `tiramemsu` package do not change.
- **CrewAI:** `TiramemsuStorage`, an implementation of CrewAI's `StorageBackend` protocol (`crewai.memory.storage.backend`, crewai 1.15), passed as `Memory(storage=TiramemsuStorage(...))` or selected by the string spec `"tiramemsu:<path>"` through `set_memory_storage_factory`. All 11 synchronous methods and the 3 async ones are implemented.
- **LlamaIndex:** `TiramemsuChatStore`, an `AsyncDBChatStore` for `Memory.from_defaults(chat_store=...)` (short-term history), and `TiramemsuMemoryBlock`, a `BaseMemoryBlock[str]` for `memory_blocks=[...]` (long-term recall).
- **Shared rules:** one record encoding (records as nodes with statements, scopes as named graphs); every delete, reset, archive or replacement is a retraction or supersede in a transaction that carries `sys:reason` and `sys:author`; embeddings come from the framework's own embedder or the caller, and the store never calls a model; search results carry the store's evidence (eid, similarity, confidence, confirmations, authors, transaction).
- **Read the past:** each backend offers `as_of(tx | tag)`, a read-only copy over an as-of view that refuses writes.
- **Docs and release:** a README per framework, a site article, a PyPI release workflow beside `python-wheels.yml`.

Not in this change: LangGraph, the Vercel AI SDK and other adapters (separate 0.16 items), extraction of facts from text (`add-ingest-companion`), hard erasure through these adapters, and a LlamaIndex vector-store integration.

## Capabilities

### New Capabilities

- `framework-memory`: the rules every framework adapter follows: record encoding, deletes as retractions with a reason, caller-supplied embeddings, evidence on results, read-only past views.
- `crewai-memory`: the CrewAI `StorageBackend` over tiramemsu.
- `llamaindex-memory`: the LlamaIndex chat store and memory block over tiramemsu.

### Modified Capabilities

None. The adapters use the `python-binding`, `hybrid-recall`, `vector-retrieval`, `named-graphs` and `volatile-state` surfaces as they are.

## Impact

- Code: new `integrations/python/tiramemsu-memory/` (package, tests, CI job). No change under `crates/` or `bindings/`.
- Depends on: `add-volatile-surfaces` (0.15) for `set_volatile` in Python, used for `last_accessed`.
- lat.md: [[bindings#Python]] (adapters section), [[api#Bindings]] (table row), [[roadmap#Milestones]], a new `lat.md/integrations.md` typed `Decision` with the decisions of design.md.
- Binding constraints: [[constraints#Never Forget]] (deletes become retractions), [[constraints#Grounded Memory]] (retracting a record's content cascades to its layers), [[query#Vector Recall]] ("the application computes embeddings; the store never calls a model").
- Requirements added: [[openspec:framework-memory#Records are nodes with statements]], [[openspec:framework-memory#Scopes are named graphs]], [[openspec:framework-memory#Deletes are retractions with a reason]], [[openspec:framework-memory#Embeddings are supplied by the caller]], [[openspec:framework-memory#Results carry evidence]], [[openspec:framework-memory#Past views are read-only]], [[openspec:crewai-memory#StorageBackend protocol]], [[openspec:crewai-memory#Vector search within a scope]], [[openspec:crewai-memory#Update supersedes]], [[openspec:crewai-memory#Access time is volatile]], [[openspec:crewai-memory#Storage spec string]], [[openspec:llamaindex-memory#Chat store keeps every message]], [[openspec:llamaindex-memory#Archive is a status change]], [[openspec:llamaindex-memory#Memory block recalls with evidence]], [[openspec:llamaindex-memory#Memory block stores flushed messages]].
- External: CrewAI `StorageBackend` and `MemoryRecord` (crewai 1.15.54, 2026-12-19); LlamaIndex `AsyncDBChatStore` and `BaseMemoryBlock` (llama-index-core). Citations are in design.md.
