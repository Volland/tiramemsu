---
type: Decision
openspec: [framework-memory, crewai-memory, llamaindex-memory]
---
# Framework Memory

Decisions M1–M12 of the OpenSpec change `add-python-framework-memory` (2026-12-26): the Python package `tiramemsu-memory` in `integrations/memory/`, CrewAI and LlamaIndex memory over one shared record encoding.

The change applied the design's proposed answers. The questions: one package with extras, and LangGraph stays in its own package; one root `integrations/<name>/` for every adapter; no erasure through the adapters; consolidation deletes are not merged with the save that follows; CrewAI filters private records; floors `crewai>=1.15,<2` and `llama-index-core>=0.14,<0.15`. M11 and M12 were decided while implementing. Every decision has status proposed (the ontology default) until it is agreed. The package is described in [[bindings#Framework Memory]].

## One Package With Two Extras

M1: `tiramemsu-memory` (import `tiramemsu_memory`) has the extras `crewai` and `llamaindex`, and the modules `records` (shared), `crewai` and `llamaindex`. The shared encoding is most of the code.

- motivated_by:: [[constraints#Never Forget]] {weight: secondary, note: "one encoding means one place that maps deletes to retractions"}
- changed_by:: [[changes#Add Python Framework Memory]] {date: 2026-12-26}

The LangGraph adapter shipped as its own package ([[langgraph]]) before this change and stays there. Rejected: two packages named for each ecosystem (`tiramemsu-crewai`, `llama-index-memory-tiramemsu`), which duplicate or split the encoding; modules inside `tiramemsu`, whose releases would then follow the frameworks'.

## One Root For Adapters

M2: every framework adapter lives in `integrations/<name>/`: `ai-sdk`, `langgraph` and `memory`. The design had proposed `integrations/python/` and asked for one root to be agreed.

- changed_by:: [[changes#Add Python Framework Memory]] {date: 2026-12-26}

The package has its own release workflow, `tiramemsu-memory.yml`, and its own tags `tiramemsu-memory-vX.Y.Z`. Its minor version follows the `tiramemsu` minor it pins, and a weekly workflow tests the newest CrewAI and llama-index-core, past the pinned ranges.

## Records Are Nodes And Scopes Are Named Graphs

M3: a record is the node `urn:tiramemsu:memory:record:<id>`, with one statement per field. Every statement is a member of `urn:tiramemsu:memory:scope:<path>`, and a prefix covers the paths equal to it or below `prefix + "/"`.

- motivated_by:: [[data-model#Named Graphs]] {weight: primary, note: "the scope filter runs inside the exact search"}
- changed_by:: [[changes#Add Python Framework Memory]] {date: 2026-12-26}

Strings, numbers, booleans and dates are literals of their own type, and any other metadata value is one `rdf:JSON` literal. A scope change retracts each kept statement's `sys:inGraph` membership layer and adds the new one, so unchanged fields keep their statements. Measured: a prefix over 1 000 sub-scopes searched in 74 ms. Rejected: one JSON literal per record, and a scope filtered after the search.

## Removal Is A Retraction With A Reason

M4: `delete`, `forget`, `reset`, `delete_message(s)`, `delete_oldest_messages` and `set_messages` retract in one transaction with `sys:reason` (the operation and its criteria) and `sys:author`; `update` and archiving supersede.

- motivated_by:: [[constraints#Never Forget]] {weight: primary}
- motivated_by:: [[constraints#Grounded Memory]] {weight: secondary, note: "layers and memberships go with the content"}
- motivated_by:: [[recipes#Provenance From Transaction Metadata]] {weight: primary}
- changed_by:: [[changes#Add Python Framework Memory]] {date: 2026-12-26}

Reasons read like `delete record_ids=['…']`, `reset /travel` or `delete_message s1 2`, after a configurable `reason_prefix`. The author defaults to `crewai` or `llamaindex`. CrewAI does not tell the backend why it deletes, so consolidation is told apart only through the prefix or the author. An update that changes nothing commits no transaction. Rejected: a soft-delete flag.

## Vectors Come From The Caller

M5: the adapters store only vectors the framework or the caller hands them, on the content statement. A length that differs from the model's dimensions fails before the transaction; without configured dimensions, the first vector sets them.

- motivated_by:: [[query#Vector Recall]] {weight: primary, note: "the application computes embeddings; the store never calls a model"}
- changed_by:: [[changes#Add Python Framework Memory]] {date: 2026-12-26}

CrewAI's adapter raises CrewAI's `EmbeddingDimensionMismatchError`, and the others raise a `DimensionError(ValueError)`. The model is defined only in a transaction that stores a vector. A vector sent with unchanged content is ignored (there is no read-back to compare it with), and changed content without one stays unembedded and is listed by `unembedded()`.

## Evidence Travels In Metadata

M6: CrewAI's `(record, score)` returns the store's similarity as the score, and `metadata["tiramemsu"]` holds the eid, similarity, confidence, confirmations, authors, `tAdd` and `addedAt`. The LlamaIndex block renders evidence after each hit.

- motivated_by:: [[query#Hybrid Recall]] {weight: secondary, note: "evidence as the store reports it, never recomputed"}
- changed_by:: [[changes#Add Python Framework Memory]] {date: 2026-12-26}

The key is refused on save and dropped on update, because CrewAI's consolidation updates records it got back from a search. Rejected: a `MemoryRecord` subclass, which CrewAI's copies may not keep.

## Filters Over-Fetch

M7: category and metadata filters are not store filters. The search asks for `limit × 4` hits and doubles the request until `limit` records pass, every candidate was seen, or a hit falls below `min_score`.

- motivated_by:: [[query#Vector Recall]] {weight: secondary, note: "the search is exact, so the filtered result equals a filtered exact search"}
- changed_by:: [[changes#Add Python Framework Memory]] {date: 2026-12-26}

Rejected: a named graph per category, which multiplies memberships and still needs this path for metadata.

## Access Time Is Volatile

M8: `last_accessed` is a volatile value of the record node, in epoch milliseconds. CrewAI sets it through the optional `touch_records(ids)` hook after a recall, or through `update`.

- motivated_by:: [[storage#Volatile Table]] {weight: primary}
- changed_by:: [[changes#Add Python Framework Memory]] {date: 2026-12-26}

A record never touched reads its creation time, and an update compares against that same value, so writing back an unchanged record is not a touch. A volatile-only transaction writes no meta statement and no event, though it still takes a transaction number. As-of views read the creation time.

## Chat Store And Memory Block

M9: `TiramemsuChatStore` keeps each message as the node `…:message:<key>/<position>` in the session's graph, and archiving supersedes its status. `TiramemsuMemoryBlock` stores flushed messages as records and recalls them with one hybrid recall.

- motivated_by:: [[query#Hybrid Recall]] {weight: primary}
- motivated_by:: [[constraints#Never Forget]] {weight: secondary}
- changed_by:: [[changes#Add Python Framework Memory]] {date: 2026-12-26}

`delete_message` takes the position as its id; positions are never reused, because the next one is read from the history view. A flushed record carries its session and role as layers on its content, and a `confidence` from the message's kwargs as a `v:confidence` layer. A `writer` callable receives the messages instead. `atruncate` drops the lowest-ranked hits first. Rejected: a LlamaIndex vector store, whose nodes have no place for evidence or reasons.

## Async By Worker Thread

M10: async methods run the synchronous call in `asyncio.to_thread`. The binding releases the GIL, and writes queue on the single writer.

- motivated_by:: [[constraints#Single Writer]] {weight: primary}
- changed_by:: [[changes#Add Python Framework Memory]] {date: 2026-12-26}

Rejected: a native async binding.

## Past Views Refuse Writes

M11: `as_of(tx=…)` or `as_of(tag=…)` on the record store, the CrewAI backend, the chat store and the block returns a copy over an as-of view. Every write method raises `PermissionError` before any call to the store.

- motivated_by:: [[time-model#Cascade]] {weight: secondary, note: "the as-of view shows what a retraction removed"}
- changed_by:: [[changes#Add Python Framework Memory]] {date: 2026-12-26}

`RecordStore.tag(name)` names the latest transaction, for `as_of(tag=name)`.

## Times To The Millisecond

M12: record times are `xsd:dateTime` literals, which the store keeps to the millisecond and reads back as UTC. The CrewAI adapter returns naive UTC, as CrewAI does.

- changed_by:: [[changes#Add Python Framework Memory]] {date: 2026-12-26}

Found by probing: a naive `datetime` is read as UTC and microseconds are dropped. Lossy: a CrewAI `created_at` with microseconds comes back rounded down to the millisecond.
