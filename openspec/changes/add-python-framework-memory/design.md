# Design: CrewAI and LlamaIndex memory backends

## Context

The `tiramemsu` Python package wraps the JSON bridge one to one ([[bindings#Python]]): `Database.transact` (context manager or op list, with `dry_run`), `TxBuilder.assert_`, `supersede`, `retract`, `confirm`, `meta`, `set_embedding`, `add_to_graph`; `View.vector_search`, `recall`, `text_search`, `triples`, `sparql`, `unembedded`; `Database.as_of(tx=, tag=)`. The GIL is released during every call (`bindings/python/python/tiramemsu/_db.py`). Retraction reasons go on the transaction as `sys:reason`, never on the statement ([[time-model#Never Forget]], [[recipes#Provenance From Transaction Metadata]]). Volatile values reach Python with `add-volatile-surfaces` (0.15).

The two framework interfaces, as of 2026-12-26:

- **CrewAI** (crewai 1.15.54, released 2026-12-19). One unified `Memory` class replaced the separate short-term, long-term, entity and external memories; the `memory/` module now has only `unified_memory.py`, `storage/backend.py`, `lancedb_storage.py` and `qdrant_edge_storage.py`. A custom backend implements `StorageBackend` from `crewai.memory.storage.backend`: `save(records)`, `search(query_embedding, scope_prefix, categories, metadata_filter, limit=10, min_score=0.0) -> list[tuple[MemoryRecord, float]]`, `delete(scope_prefix, categories, record_ids, older_than, metadata_filter) -> int`, `update(record)`, `get_record(id)`, `list_records(scope_prefix, limit=200, offset=0)`, `get_scope_info(scope)`, `list_scopes(parent="/")`, `list_categories(scope_prefix)`, `count(scope_prefix)`, `reset(scope_prefix)`, and `asave`, `asearch`, `adelete`. `MemoryRecord` has `id`, `content`, `scope`, `categories`, `metadata`, `importance`, `created_at`, `last_accessed`, `embedding`, `source`, `private`. `Memory` computes embeddings with its own `embedder` and hands the backend vectors. `set_memory_storage_factory(factory)` routes `storage="<string>"` specs. Consolidation deletes a record "when the LLM judges it outdated or contradicted" above `consolidation_threshold` 0.85. Sources: docs.crewai.com/en/concepts/memory; github.com/crewAIInc/crewAI `lib/crewai/src/crewai/memory/storage/backend.py`, `storage/factory.py`, `memory/types.py`.
- **LlamaIndex** (llama-index-core, `main`). `Memory.from_defaults(session_id, token_limit=30000, memory_blocks, chat_history_token_ratio=0.7, token_flush_size, insert_method, chat_store: AsyncDBChatStore | None, table_name, async_database_uri, ...)`. Short-term messages live in an `AsyncDBChatStore` (`llama_index.core.storage.chat_store.base_db`: `get_messages`, `count_messages`, `add_message`, `add_messages`, `set_messages`, `delete_messages`, `delete_message`, `delete_oldest_messages`, `archive_oldest_messages`, `get_keys`; `MessageStatus.ACTIVE` / `ARCHIVED`). When history passes the ratio, the oldest messages are flushed into long-term `BaseMemoryBlock`s (`name`, `description`, `priority`, `accept_short_term_memory`; `_aget(messages, **kw) -> T`, `_aput(messages)`, `atruncate(content, tokens)`). Built-in blocks are `StaticMemoryBlock`, `FactExtractionMemoryBlock` (calls an LLM) and `VectorMemoryBlock` (a vector store plus `embed_model`). Sources: developers.llamaindex.ai/python/framework/module_guides/deploying/agents/memory/; github.com/run-llama/llama_index `llama-index-core/llama_index/core/memory/memory.py`, `storage/chat_store/base_db.py`.

## Goals / Non-Goals

**Goals:**
- Drop-in backends: a CrewAI or LlamaIndex user changes one constructor argument.
- The store's honesty survives the adapter: no silent delete, no invented score, no model call in the store.
- One record encoding shared by both adapters and by the LangGraph adapter if it joins later.

**Non-Goals:**
- Changing the CrewAI or LlamaIndex memory behaviour (their LLM scope inference and consolidation stay theirs).
- Fact extraction; that is `add-ingest-companion`, which the LlamaIndex block can call through its writer hook.
- Erasure through these APIs (see Open questions).

## Decisions

All decisions below are proposed and await the owner's interview.

### 1. One package with two extras (proposed)

`tiramemsu-memory` (import `tiramemsu_memory`) with `pip install tiramemsu-memory[crewai]` and `[llamaindex]`. Modules: `tiramemsu_memory.records` (encoding, shared), `tiramemsu_memory.crewai`, `tiramemsu_memory.llamaindex`. Each extra pins its framework to a tested range (`crewai>=1.15,<2`, `llama-index-core>=0.14,<0.15`, to be confirmed at implementation).

- motivated_by:: [[constraints#Never Forget]] {weight: secondary, note: "one encoding means one place that maps deletes to retractions"}

Reasons: the shared encoding (record node, scope graphs, retraction with reason, evidence) is most of the code, and two packages would duplicate or drift it; one CI matrix; the roadmap places adapters in separate packages over the bindings so the core does not change.

Rejected: two packages (`tiramemsu-crewai`, `llama-index-memory-tiramemsu`). It follows each ecosystem's naming (LlamaHub lists `llama-index-*` packages; CrewAI points to `crewai-mongodb-memory`) and gives each its own release pace, which matters because CrewAI releases several times a week. The cost is a third shared package or duplicated code. A thin `llama-index-memory-tiramemsu` re-export can be added later for discovery. Rejected: modules inside `tiramemsu` itself; the binding would carry framework code and its release would follow theirs.

### 2. Records are nodes; scopes are named graphs (proposed)

A record is the node `urn:tiramemsu:memory:record:<id>` with statements under the vocabulary `urn:tiramemsu:memory:` (`content`, `scope`, `category`, `importance`, `source`, `private`, `createdAt`, `meta/<key>`). Every statement of a record is a member of `urn:tiramemsu:memory:scope:<path>` ([[data-model#Named Graphs]]). A prefix query lists the scope graphs (`View.graphs()`), keeps those whose path equals the prefix or starts with `prefix + "/"`, and passes them as `graphs=` to `vector_search`, `recall` and `triples`.

Reasons: graph filters are applied by the store inside the exact search, so a scope restriction never drops a hit. `list_scopes`, `get_scope_info` and `count` are graph listings and counts.

Rejected: one JSON literal per record (no per-field history, no SPARQL over fields, no supersede of one field). Rejected: a scope as a plain statement filtered after the search (a scoped search with a limit would lose hits ranked behind other scopes).

### 3. Deletes are retractions in a transaction with a reason (proposed)

`delete`, `reset`, `delete_message(s)`, `delete_oldest_messages` and `set_messages` retract the record's statements in one transaction that also writes `tx.meta(sys:reason, "<op> <criteria>")` and `tx.meta(sys:author, <author>)`. Retracting the content statement cascades to its layers and embedding visibility ([[time-model#Cascade]]). `update` supersedes ([[time-model#Operations#Supersede]]).

- motivated_by:: [[constraints#Never Forget]] {weight: primary}
- motivated_by:: [[constraints#Grounded Memory]] {weight: secondary}

The reason names the operation, the criteria and, for CrewAI consolidation, the caller (CrewAI does not tell the backend why it deletes; the backend records `delete record_ids=[...]` and the configured author, for example `crewai:consolidation` when the application sets it). The `author` and a default `reason_prefix` are constructor arguments.

Rejected: a soft-delete flag statement (`deleted true`). It duplicates what retraction already means, and every read would have to filter it.

### 4. Embeddings come from the framework or the caller (proposed)

The backend is constructed with `model` (an IRI) and `dimensions`; it defines the model once (`define_embedding_model`) and stores each vector it receives with `set_embedding` on the content statement. CrewAI hands it `MemoryRecord.embedding` and `query_embedding` computed by `Memory`'s embedder. The LlamaIndex block takes an optional `embed_fn: Callable[[list[str]], list[list[float]]]` or a LlamaIndex `BaseEmbedding`; the adapter calls it, the store does not. A length mismatch raises CrewAI's `EmbeddingDimensionMismatchError` in the CrewAI adapter and `ValueError` elsewhere, before the transaction.

- motivated_by:: [[query#Vector Recall]] {weight: primary, note: "the application computes embeddings; the store never calls a model"}

Rejected: an embedding call inside the backend (breaks the principle and duplicates CrewAI's embedder configuration). Rejected: silently skipping a mismatched vector (a record that can never be found by meaning, with no error).

### 5. Evidence travels in the record's metadata (proposed)

CrewAI's protocol returns `(MemoryRecord, float)`, with no evidence slot. The backend returns the similarity as the float and puts the evidence under the reserved key `metadata["tiramemsu"] = {"eid", "similarity", "confidence", "confirmations", "authors", "tAdd", "addedAt"}`; a user metadata key `tiramemsu` is refused on save. The LlamaIndex block renders evidence as text after each hit.

Rejected: a subclass of `MemoryRecord` with evidence fields (CrewAI copies and re-validates records; a subclass may not survive). Rejected: dropping evidence (the point of the adapter).

### 6. Filters over-fetch until satisfied (proposed)

`categories` and `metadata_filter` are not store filters. The backend asks `vector_search` for `limit × 4` hits, filters, and doubles the request until it has `limit` matches or has seen every candidate (`candidates` in the result). Search is exact ([[query#Vector Recall]]), so the result equals a filtered exact search.

Rejected: a named graph per category (a record in several categories multiplies memberships, and metadata filters still need this path).

### 7. `last_accessed` is volatile (proposed)

`last_accessed` is a volatile value on the record node (`set_volatile`, now view only). CrewAI touches it on recall; as statements that would add one superseded statement per recall.

- motivated_by:: [[storage#Volatile Table]] {weight: primary}

Rejected: a statement per access (history churn). Rejected: not storing it (CrewAI reads it).

### 8. LlamaIndex: chat store plus a memory block (proposed)

`TiramemsuChatStore` replaces the default `SQLAlchemyChatStore`, so short-term history is in the same file with history and reasons; archive is a superseded `status` statement. `TiramemsuMemoryBlock` is the long-term block: `aget` is one `View.recall` ([[query#Hybrid Recall]]) and `aput` stores flushed messages, or hands them to a `writer` callable (for example `tiramemsu-ingest`).

Rejected: a LlamaIndex vector store (`BasePydanticVectorStore`) for `VectorMemoryBlock`. It reaches more of LlamaIndex (indexes, retrievers), but its node model has no place for evidence or retraction reasons; a later change can add it.

### 9. Async by thread (proposed)

Async methods run the synchronous call in `asyncio.to_thread`. The binding releases the GIL during calls, so a thread does not block the event loop. The single writer serializes writes ([[constraints#Single Writer]]).

Rejected: a native async binding (core change; not needed for correctness).

## Constraints

- [[constraints#Never Forget]] constrains every delete path: no `erase_subject`, no physical delete. {strength: must}
- [[constraints#Single Writer]] constrains `asave` and `adelete`: concurrent writes queue on the writer; the adapter does not retry.
- CrewAI and LlamaIndex interfaces (external, versions above) constrain method names and types: the adapters follow them exactly and pin tested ranges.

## Risks / Trade-offs

- [CrewAI changes `StorageBackend` often] → pinned range, a CI job against the newest CrewAI weekly, the protocol conformance test fails first.
- [Scope with many sub-scopes means many graphs in one search] → the graph list is passed as one filter; measure with 1 000 scopes in the test suite.
- [Records are many statements, so writes cost more than a LanceDB row] → bulk `save` writes all records of one call in one transaction; documented.
- [Retracted records still use disk] → by design; erasure stays an explicit store operation.

## Migration Plan

New package; nothing to migrate. Users switch by constructor argument. Rollback is removing the argument; the tiramemsu file stays readable with the `tiramemsu` package and `tm`.

## Open Questions

1. One package with extras, or two packages per ecosystem naming (Decision 1)? Should the LangGraph adapter (another 0.16 item) join this package as a third extra?
2. Directory: `integrations/python/` here; the Vercel AI SDK and LangGraph changes should use the same root. Agree one.
3. Erasure: should `reset` or a new `erase(record_id)` offer crypto-shredding when the content predicate is `sys:sensitive`, or stay out of the adapters?
4. Should CrewAI consolidation deletes followed by a save in the same consolidation be recorded as one supersede? The backend cannot see that they belong together without a hook in CrewAI.
5. `private` records: map to a separate graph per source so a non-matching `source` never reads them, or keep CrewAI's filtering in Python?
6. Version floors: confirm the lowest CrewAI and LlamaIndex versions to support.
