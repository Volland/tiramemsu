# Design: LangGraph store and checkpointer

## Context

The `tiramemsu` package (`bindings/python/python/tiramemsu/_db.py`) is synchronous and releases the GIL during each native call. It has everything both classes need: `transact` as a context manager with `assert_`, `supersede`, `retract`, `retract_matching`, `meta`, `add_to_graph`, `define_embedding_model` and `set_embedding`; `View.recall`, `View.graphs`, `View.triples` and `View.sparql`; `Database.as_of`, `tags`, `fork`, `merge_back_if_clean` and `request_merge_back`. SPARQL reads `tm:addedAt` and `tm:txAdded` per statement ([[query#Views and Scans#Virtual Predicates]]). Text recall matches string objects only; IRIs are never sealed ([[time-model#Erasure]]).

LangGraph's interfaces, from `langgraph-checkpoint` 4.4.2 (`libs/checkpoint` on `main`, read 2026-12-26):

- `BaseStore`: abstract `batch(ops)` and `abatch(ops)` over `GetOp(namespace, key, refresh_ttl)`, `PutOp(namespace, key, value | None, index, ttl)` (a `None` value deletes), `SearchOp(namespace_prefix, filter, limit=10, offset=0, query, refresh_ttl)` and `ListNamespacesOp(match_conditions, max_depth, limit=100, offset=0)`. `Item(value, key, namespace, created_at, updated_at)`, `SearchItem(..., score)`. Filters take `$eq`, `$ne`, `$gt`, `$gte`, `$lt`, `$lte`. `IndexConfig(dims, embed, fields)`, where `embed` is a LangChain `Embeddings`, a sync or async function, or a `"provider:model"` string resolved by `ensure_embeddings`; `get_text_at_path` and `tokenize_path` are exported. Namespace labels may not be empty or contain `.`. `supports_ttl` defaults to `False`, and the base `put` raises `NotImplementedError` for a TTL then.
- `BaseCheckpointSaver`: `get_tuple`, `list(config, filter, before, limit)`, `put(config, checkpoint, metadata, new_versions)`, `put_writes(config, writes, task_id, task_path)`, `delete_thread`, `delete_for_runs`, `copy_thread`, `prune(thread_ids, strategy)`, async variants, and `get_delta_channel_history` for delta channels. `CheckpointMetadata.source` is `input`, `loop`, `update` or `fork`.
- JavaScript: `@langchain/langgraph-checkpoint` 1.2.3 has the same two abstract classes (`libs/checkpoint/src/store/base.ts`, `src/base.ts` in `langgraphjs`).

## Goals / Non-Goals

**Goals:**
- Drop-in `store=` and `checkpointer=` for a compiled graph.
- Say exactly where LangGraph's model and tiramemsu's differ, and never fake a delete.

**Non-Goals:**
- Beating `PostgresSaver` or `SqliteSaver` on checkpoint throughput.
- TTL expiry; a JavaScript package (open question 1).

## Decisions

All decisions are proposed; none is agreed yet.

### G1. A namespace is a named graph; an item is a node

Namespace `(l1, …, ln)` is graph `urn:tiramemsu:lg:ns/<enc(l1)>/…/<enc(ln)>` and item `key` in it is node `urn:tiramemsu:lg:item/<enc(l1)>/…/<enc(ln)>/<enc(key)>`, with percent-encoding of every label. Each item has an anchor statement `(item, lg:key, key)` and every item statement is a member of the namespace graph. Prefix search and `list_namespaces` read `View.graphs()` and filter by prefix in Python.

- motivated_by:: [[data-model#Named Graphs]] {weight: primary}

Rejected: a `lg:namespace "a.b"` string layer with `STRSTARTS` in SPARQL. Recall filters by graph, not by string prefix, so search would need a second pass. Lossy: labels end up in IRIs, which are never sealed, so a namespace holding a user id cannot be erased by crypto-shredding.

### G2. One statement per top-level field, changes as supersedes

Field `f` is `(item, urn:tiramemsu:lg:field/<enc(f)>, value)`: strings, integers, floats and booleans as literals, `None`, objects and lists as `rdf:JSON` literals. A put diffs against the live fields and writes only the difference in one transaction (supersede changed, retract removed, assert added). `created_at` and `updated_at` come from `tm:addedAt` of the anchor and of the newest field statement.

- motivated_by:: [[constraints#Never Forget]] {weight: primary, note: "history per field, not per blob"}

Rejected: the whole value as one JSON literal. Every put would supersede one large statement, `history` could not say which field changed, and filters would parse JSON on every search. Lossy: key order of the top-level dict is not kept; nested values are opaque to recall and filters, as they are to LangGraph's own filters.

### G3. Index statements carry search text and vectors

For each `IndexConfig.fields` path (default `"$"`, the whole value as JSON text) present in a value, the store writes `(item, lg:index/<enc(path)>, text)` with `get_text_at_path`, and the vector of that text on the same statement, so both recall channels hit one eid. Vectors are computed with `ensure_embeddings(index["embed"])` before the transaction, `aembed_documents` in `abatch`. Search maps hits to items by subject, keeps each item's best rank, applies the filter, then `offset` and `limit`. `score` is the reciprocal-rank fusion score.

- motivated_by:: [[query#Hybrid Recall]] {weight: primary}
- motivated_by:: [[constraints#Single Writer]] {weight: secondary, note: "no model call inside a transaction"}

Rejected: vectors on field statements. Paths into nested values and `"$"` have no field statement. Lossy: `score` is a fused rank score, not a cosine similarity, so code that thresholds on LangGraph's similarity must change; `search_with_evidence` returns similarity, lexical score and evidence per hit.

### G4. Delete is a retraction with a reason

`delete` and `PutOp(value=None)` retract the item's live statements with `retract_matching(s=item)` and record `sys:reason`. `get` and `search` read the now view, so the item is gone there; `as_of` and `history` still read it.

- motivated_by:: [[constraints#Never Forget]] {weight: primary, since: "0.16"}

Rejected: emulating LangGraph's hard delete. There is no such operation, and inventing one in the package would break the property the package is sold on. Lossy: the file keeps growing; a user who needs data gone must model it as `sys:sensitive` literals and erase the subject (the README shows how, and that namespace and key IRIs are not covered).

### G5. Provenance from configuration and a context block

`TiramemsuStore(db, author=, source=)` sets `sys:author` and `sys:source` on every transaction; `with store.provenance(author=, source=, reason=, confidence=)` overrides them in a `contextvars` scope, which works across `asyncio` tasks. A confidence becomes a `v:confidence` layer on each written field and index statement.

- motivated_by:: [[recipes#Provenance From Transaction Metadata]] {weight: primary}

Rejected: reserved value keys such as `"_author"`. A value is the application's data; reading authority from it lets any writer of values claim an author.

### G6. Async by worker thread

`abatch` runs `batch` in `asyncio.to_thread`, after awaiting async embeddings. The GIL is released during native calls, so the event loop keeps running; writes still serialize on the single writer.

- motivated_by:: [[constraints#Single Writer]] {weight: primary}

Rejected: a native async binding. It is a core binding change and out of scope.

### G7. Checkpoints are statements; blobs are typed literals

A checkpoint is node `urn:tiramemsu:lg:ckpt/<enc(thread)>/<enc(ns)>/<enc(id)>` with `lg:thread`, `lg:ns`, `lg:id`, `lg:parent`, `lg:ts`, `lg:metadata` (`rdf:JSON`) and one `lg:channelVersion` link per channel. Channel values are nodes per `(thread, ns, channel, version)` holding `serde.dumps_typed` output as `lg:type` and `lg:bytes` (`xsd:base64Binary`), written only when `new_versions` names them, as `PostgresSaver` does with its blobs table. Pending writes are nodes with `lg:task`, `lg:taskPath`, `lg:idx`, `lg:channel` and the blob.

- motivated_by:: [[constraints#Never Forget]] {weight: secondary}

Rejected: one literal per checkpoint holding all channel values. Every superstep would copy the whole message history. Rejected: the volatile table. It keeps one value per key and no history, which loses replay.

### G8. A checkpoint names its transaction, not a tag

The checkpoint's anchor statement carries its transaction through `tm:txAdded`; `store_view(config)` opens `as_of(tx)` on the shared file. `saver.tag(config, name)` writes a tiramemsu tag for a checkpoint on request.

- motivated_by:: [[time-model#Checkpoints]] {weight: primary}

Rejected: a tiramemsu tag per LangGraph checkpoint. Graphs checkpoint every superstep; tag names must be unique among live tags and each costs a statement, and the transaction number already identifies the moment.

### G9. LangGraph forks stay in one file; thread forks are opt-in files

LangGraph's fork (replay from an earlier `checkpoint_id`, metadata source `fork`) is a new checkpoint with an older parent: a tree inside one file. A tiramemsu fork is a file. With `TiramemsuStore(thread_forks=ForkConfig(dir, policy))`, the store reads the running graph's `thread_id` with `langgraph.config.get_config()` and routes that thread's writes to a fork made on its first write; `close_thread` merges back if clean, else records a merge request.

- motivated_by:: [[branching#A Branch Is A Forked File]] {weight: primary}
- motivated_by:: [[branching#Merge-Back Is Policy-Gated]] {weight: secondary}

Rejected: one file per thread by default. Threads are often per request; a file copy per request is heavy, and cross-thread memory is what `BaseStore` is for. Lossy: `get_config()` works only inside a graph run, so a store call outside a run uses the parent file.

### G10. Thread deletion retracts; prune respects delta chains

`delete_thread`, `delete_for_runs` and `prune` retract with a fixed reason. `prune("keep_latest")` keeps the latest checkpoint per namespace plus every ancestor and write that `get_delta_channel_history` needs, because the base class warns that a naive prune breaks delta channels.

- motivated_by:: [[constraints#Never Forget]] {weight: primary}

Lossy: LangGraph users call these to reclaim space; here they reclaim none.

## Constraints

- [[constraints#Never Forget]] constrains G2, G4, G7 and G10.
- [[constraints#Single Writer]] constrains G3 and G6.
- The store never calls a model ([[query#Vector Recall#Embeddings And Models]]); `IndexConfig.embed` runs in the caller's process.
- LangGraph `langgraph-checkpoint>=4,<5` interfaces as cited in Context.

## Risks / Trade-offs

- [Checkpoint volume makes the file large] → channel values are written once per version (G7); the README recommends `SqliteSaver` beside `TiramemsuStore` when `store_view` is not needed.
- [LangGraph adds abstract methods in a minor release] → pinned `<5`; CI runs against the newest 4.x.
- [`get_config()` is called outside a run] → thread forks fall back to the parent and log once.
- [Fused score breaks similarity thresholds] → documented in G3; `search_with_evidence` gives similarity.

## Migration Plan

New package; nothing to migrate. A helper `copy_from(store)` that reads another `BaseStore` with `search` and writes every item is a possible follow-up, not in this change.

## Open questions

1. A JavaScript counterpart over `@tiramemsu/node` for `@langchain/langgraph-checkpoint` 1.x: in 0.16, later, or not at all? Proposed: later, after Python usage is measured.
2. Directory: `integrations/langgraph/` (proposed) or `bindings/langgraph/`? Should it share a mapping module with `add-python-framework-memory` (CrewAI, LlamaIndex)?
3. Should the checkpointer ship in this change, or the store first and the checkpointer once checkpoint volume on tiramemsu is measured?
4. Default deletion reasons: fixed strings (proposed) or required from the caller?
5. TTL: refuse (proposed), or map an expired item to a retraction by a sweep the application runs (`store.sweep(at)`)?
6. `score`: fused score (proposed) or cosine similarity when the vector channel found the item, for closer LangGraph compatibility?
7. Thread forks through `get_config()` (proposed), or an explicit `store.for_thread(thread_id)` the application passes into the graph?
8. Should `IndexConfig` without `embed` (text-only search) be allowed, as the spec proposes, given LangGraph's own stores require `dims` and `embed`?
