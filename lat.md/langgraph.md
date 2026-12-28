---
type: Decision
openspec: [langgraph-store, langgraph-checkpointer]
---
# LangGraph Store And Checkpointer

Decisions G1–G13 of the OpenSpec change `add-langgraph-store` (2026-12-26): the Python package `tiramemsu-langgraph` in `integrations/langgraph/`, a LangGraph `BaseStore` and `BaseCheckpointSaver` on one tiramemsu file.

The change applied the design's proposed answers: directory `integrations/langgraph/`, the checkpointer in this change, fixed deletion reasons, TTL refused, the fused score as `score`, thread forks through `get_config()`, and text-only search allowed. No JavaScript counterpart. G3 and G7 changed while implementing and G11–G13 were decided then. Every decision has status proposed (the ontology default) until it is agreed. The package is described in [[bindings#LangGraph]].

## A Namespace Is A Named Graph

G1: namespace `(l1, …, ln)` is the graph `urn:tiramemsu:lg:ns/<enc(l1)>/…/<enc(ln)>`, item `key` is the node `…:lg:item/<labels>/<enc(key)>`, and every item statement is a member of the namespace graph.

- motivated_by:: [[data-model#Named Graphs]] {weight: primary}
- changed_by:: [[changes#Add LangGraph Store]] {date: 2026-12-26}

Each label is percent-encoded byte by byte outside `A-Z a-z 0-9 . _ ~ -` ([[integrations/langgraph/src/tiramemsu_langgraph/_names.py#enc]]), so the last segment of an item IRI is its key, and an IRI can be written into SPARQL without escaping. `list_namespaces` reads `View.graphs()`; a graph with no live member drops out of it, so a namespace whose last item is deleted disappears. Lossy: labels are IRIs, which are never sealed, so a namespace holding a user id cannot be crypto-shredded.

## One Statement Per Field

G2: each top-level value field is `(item, lg:field/<enc(f)>, value)`; a put diffs against the live fields and writes only the difference in one transaction, and an unchanged put or a delete of a missing item commits nothing.

- motivated_by:: [[constraints#Never Forget]] {weight: primary, note: "history per field, not per blob"}
- changed_by:: [[changes#Add LangGraph Store]] {date: 2026-12-26}

Strings, integers, floats and booleans are literals of their own type; `None`, objects and lists are `rdf:JSON` literals. The diff compares by type and value, so `1`, `1.0` and `True` differ; a float such as `3.0` comes back from the store as an `xsd:double` literal and is decoded. An anchor `(item, lg:key, key)` marks a live item; `created_at` is its `tm:addedAt` and `updated_at` the newest `tm:addedAt` among the item's live statements. Skipping the transaction matters: an empty transaction still takes a transaction number. Lossy: top-level key order is not kept, and a put that only removes fields does not move `updated_at`.

## Index Statements Carry Text And Vectors

G3: each indexed path present in a value gives `(item, lg:index, text)` with `get_text_at_path`, and its vector from `IndexConfig.embed` on the same statement, so both recall channels hit one eid.

- motivated_by:: [[query#Hybrid Recall]] {weight: primary}
- motivated_by:: [[constraints#Single Writer]] {weight: secondary, note: "no model call inside a transaction"}
- changed_by:: [[changes#Add LangGraph Store]] {date: 2026-12-26}

Changed while implementing: one predicate `lg:index` for every path instead of `lg:index/<enc(path)>`. Recall filters by a fixed predicate list, and per-path predicates make that list open-ended across processes. The path is not kept; a put recomputes the texts it should have and retracts the rest. Search runs `View.recall` with `mode: "any"` over the prefix's graphs and keeps each item's best hit. Then come the filter, `offset` and `limit`. Lossy: `score` is the fused score; `search_with_evidence` gives similarity, lexical score and evidence.

## Delete Is A Retraction With A Reason

G4: `delete` and a put of `None` retract the item's live statements with `retract_matching(s=item)` and record `sys:reason`: `langgraph delete`, or the reason of the active provenance block.

- motivated_by:: [[constraints#Never Forget]] {weight: primary, since: "0.16"}
- changed_by:: [[changes#Add LangGraph Store]] {date: 2026-12-26}

`get` and `search` read the now view, so the item is gone there; `as_of` and `history` still read it. Data that must be erasable is a sealed literal: the README marks a field predicate `sys:sensitive`, keeps that field out of the index (an index statement copies the text under a predicate that is not sealed) and erases the item node.

## Provenance From Configuration

G5: `author` and `source` of the store go on every transaction as `sys:author` and `sys:source`; a `provenance(author, source, reason, confidence)` block overrides them in a context variable that follows `asyncio` tasks.

- motivated_by:: [[recipes#Provenance From Transaction Metadata]] {weight: primary}
- changed_by:: [[changes#Add LangGraph Store]] {date: 2026-12-26}

A confidence becomes a `v:confidence` layer on each field and index statement the put writes; a superseded statement replays its layers, so the old confidence is retracted first. Rejected: reserved value keys such as `"_author"`, which let any writer of values claim an author.

## Async By Worker Thread

G6: `abatch` awaits the embedder, then runs the native work in `asyncio.to_thread`; the binding releases the GIL, so the event loop keeps running while writes still serialize on the single writer.

- motivated_by:: [[constraints#Single Writer]] {weight: primary}
- changed_by:: [[changes#Add LangGraph Store]] {date: 2026-12-26}

The saver's async methods do the same. `to_thread` copies the context, so provenance blocks and `get_config()` work inside it. Rejected: a native async binding, a core change.

## Checkpoints Are Statements

G7: a checkpoint is a node with thread, namespace, id, parent, timestamp, metadata (`rdf:JSON`) and its serialized body; channel values are nodes per thread, namespace, channel and version, written only when `new_versions` names them.

- motivated_by:: [[constraints#Never Forget]] {weight: secondary}
- changed_by:: [[changes#Add LangGraph Store]] {date: 2026-12-26}

Changed while implementing: the body (`channel_versions`, `versions_seen`) is one `serde.dumps_typed` blob, and a channel value's IRI is computed from thread, namespace, channel and version, so there are no per-channel `lg:channelVersion` links. Blobs are `xsd:base64Binary` literals. Pending writes are nodes per task and index with `lg:checkpoint` links; a regular write already stored is kept and a special write (error, interrupt) replaces its value, as `InMemorySaver` does. The saver passes `langgraph-checkpoint-conformance` 0.0.3 at level FULL (8 of 8). Rejected: one literal per checkpoint holding every channel value, and the volatile table, which keeps no history.

## A Checkpoint Names Its Transaction

G8: the `tm:txAdded` of a checkpoint's `lg:id` statement is its moment; `saver.store_view(config, store)` opens the store as of that transaction and `saver.tag(config, name)` names it.

- motivated_by:: [[time-model#Checkpoints]] {weight: primary}
- changed_by:: [[changes#Add LangGraph Store]] {date: 2026-12-26}

`store_view` checks that the store and the saver share one file by identity and raises `ValueError` naming both otherwise. Rejected: a tiramemsu tag per LangGraph checkpoint, a statement per superstep under a name that must be unique. See G12 for the durability limit.

## Thread Forks Are Opt-In Files

G9: LangGraph's own forks (replay from an earlier checkpoint) stay a tree in one file; with `ForkConfig(dir)`, the store routes a thread's writes to a fork made on the thread's first write, found from `get_config()`.

- motivated_by:: [[branching#A Branch Is A Forked File]] {weight: primary}
- motivated_by:: [[branching#Merge-Back Is Policy-Gated]] {weight: secondary}
- changed_by:: [[changes#Add LangGraph Store]] {date: 2026-12-26}

Reads in a thread use its fork once it exists; reads never create one. `close_thread` merges back if clean under `ForkConfig.policy`, else records a merge request; a thread that retracts the parent's facts always needs review. Lossy: `get_config()` works only inside a graph run, so a call outside one uses the parent file (logged once).

## Thread Deletion Retracts

G10: `delete_thread`, `delete_for_runs` and `prune` retract with fixed reasons; `prune("keep_latest")` keeps, per namespace, the latest checkpoint and the ancestors back to one whose stored values seed every delta channel the latest names.

- motivated_by:: [[constraints#Never Forget]] {weight: primary}
- changed_by:: [[changes#Add LangGraph Store]] {date: 2026-12-26}

The delta channels are the keys of the latest checkpoint's `counters_since_delta_snapshot`; a channel is seeded where its blob is not `empty`, which is the walk `get_delta_channel_history` makes. Writes of kept checkpoints stay, and channel values no kept checkpoint uses are retracted. `copy_thread` copies the tree in one transaction. Lossy: these calls reclaim no space.

## Reads Before Writes In A Batch

G11: a batch reads first (gets, searches, namespace lists see the state before the batch), then applies its puts, the last per item winning, in one transaction, as `InMemoryStore` does; a TTL or a bad filter refuses the whole batch first.

- motivated_by:: [[constraints#Single Writer]] {weight: secondary, note: "one transaction per batch"}
- changed_by:: [[changes#Add LangGraph Store]] {date: 2026-12-26}

A batch whose puts change nothing commits no transaction. Write planning reads the fork when a thread has one, otherwise the parent; a fork is a file clone, so eids match.

## Store Views Need Sync Durability

G12: LangGraph's default `"async"` durability can commit step N's checkpoint after step N+1's store writes; `store_view` gives exact step boundaries only with `durability="sync"`, which the README says.

- motivated_by:: [[time-model#Checkpoints]] {weight: secondary}
- changed_by:: [[changes#Add LangGraph Store]] {date: 2026-12-26}

Found by the test of the scenario "Memory at a past step", which saw the next node's item in the earlier checkpoint's view under the default. The package does not force a durability mode.

## Checkpoint File Size

G13: on a 100-turn chat graph (300 checkpoints) the saver's file is 2.1 times `SqliteSaver`'s (17.8 MiB against 8.7 MiB, measured 2026-12-26); the README recommends `SqliteSaver` beside the store when `store_view` is not needed.

- changed_by:: [[changes#Add LangGraph Store]] {date: 2026-12-26}

Both store every version of the growing `messages` channel. The rest is base64 (a third larger than the bytes) and the statement rows with their indexes. `benchmarks/file_growth.py` reproduces it.
