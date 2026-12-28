# tiramemsu-langgraph

A LangGraph store (`BaseStore`) and checkpointer (`BaseCheckpointSaver`) on
[tiramemsu](https://github.com/Volland/tiramemsu), an embedded bitemporal graph
database.

LangGraph's own stores overwrite an item on `put` and drop it on `delete`. This
store keeps every earlier value: a delete is a retraction with a reason, the
memory can be read as of any transaction, tag or instant, and every search hit
comes with the store's evidence. The checkpointer keeps thread state in the same
file, so a checkpoint can read the memory as it was at that step.

```sh
pip install tiramemsu-langgraph            # store and checkpointer
pip install "tiramemsu-langgraph[forks]"   # plus thread forks (needs langgraph)
```

It depends on `tiramemsu` (same minor version) and `langgraph-checkpoint>=4,<5`.

## Quick start

Give the graph a store and a checkpointer on one file:

```python
from typing import TypedDict
from langgraph.config import get_store
from langgraph.graph import START, END, StateGraph
from tiramemsu import Database
from tiramemsu_langgraph import TiramemsuSaver, TiramemsuStore

db = Database("agent.tiramemsu", text_index=True)
store = TiramemsuStore(db, author="support-bot", source="chat")
saver = TiramemsuSaver(db)

class State(TypedDict, total=False):
    reply: str

def remember(state: State) -> State:
    get_store().put(("users", "u1"), "drink", {"likes": "green tea"})
    return {}

def answer(state: State) -> State:
    item = get_store().get(("users", "u1"), "drink")
    return {"reply": f"You like {item.value['likes']}"}

g = StateGraph(State)
g.add_node("remember", remember)
g.add_node("answer", answer)
g.add_edge(START, "remember")
g.add_edge("remember", "answer")
g.add_edge("answer", END)
graph = g.compile(store=store, checkpointer=saver)

out = graph.invoke({}, {"configurable": {"thread_id": "t1"}})
assert out["reply"] == "You like green tea"
```

Share one `Database` object between the store and the saver. Both also accept a
path, and they open the file with the text index on.

## The store

A namespace is a named graph and an item is a node. Each top-level field of the
value is one statement. A put writes only what changed, in one transaction: an
unchanged field writes nothing, a changed field is superseded, a removed field is
retracted and a new field is asserted. Putting the same value again commits
nothing at all.

```python
from tiramemsu import Database
from tiramemsu_langgraph import TiramemsuStore

db = Database("memory.tiramemsu", text_index=True)
store = TiramemsuStore(db, author="app", source="chat")
ns = ("users", "u1")

store.put(ns, "profile", {"city": "Lviv", "food": "tea"})
with db.transact() as tx:
    tx.tag("before-move")                    # a name for this moment
store.put(ns, "profile", {"city": "Kyiv", "food": "tea"})  # supersedes `city` only
with store.provenance(reason="user asked to forget"):
    store.delete(ns, "profile")              # a retraction, not a delete

assert store.get(ns, "profile") is None
old = store.as_of("before-move").get(ns, "profile")
assert old.value == {"city": "Lviv", "food": "tea"}

for change in store.history(ns, "profile"):
    print(change.t, change.kind, change.value, change.author, change.reason)
# 1 put {'city': 'Lviv', 'food': 'tea'} app None
# 3 put {'food': 'tea', 'city': 'Kyiv'} app None
# 4 delete None app user asked to forget
```

- `store.as_of(ref)` returns a read-only store for a transaction number (`int`), a
  tag (`str`) or an instant (`datetime`). Its writes raise `PermissionError`.
- `store.history(namespace, key)` returns every change of an item, oldest first:
  the value after each transaction, with its number, instant, author, source and
  reason.
- Item values are JSON. Strings, integers, floats and booleans are stored as
  literals of their own type. `None`, objects and lists are stored as `rdf:JSON`
  literals, so nested values come back equal but are opaque to filters.

### Provenance

`author` and `source` from the constructor go on every transaction. A
`provenance` block overrides them for the writes inside it, and can add a
`reason` and a `confidence`, which is written as a `v:confidence` layer on each
field statement the block writes. The block is a context variable, so it follows
`asyncio` tasks. Value keys are never read as provenance: a value with an
`"author"` key is data.

```python
from tiramemsu import Database
from tiramemsu_langgraph import TiramemsuStore

store = TiramemsuStore(Database("p.tiramemsu", text_index=True), author="app")
with store.provenance(author="agent7", source="email", confidence=0.6, reason="from signature"):
    store.put(("users", "u1"), "contact", {"phone": "+380 44 000 0000"})
last = store.history(("users", "u1"), "contact")[-1]
assert (last.author, last.source, last.reason) == ("agent7", "email", "from signature")
```

### Search

With an `IndexConfig`, a put also writes one string statement per indexed path
that is present in the value. When `embed` is set, it also writes that text's
vector, computed by your embedder before the write transaction. A search with a
`query` is one hybrid recall (text and vector, fused by reciprocal rank) over the
namespace prefix's graphs. Items are ranked by their best hit, then the filter
applies, then `offset` and `limit`. A search without a query lists items, newest
change first.

```python
from tiramemsu import Database
from tiramemsu_langgraph import TiramemsuStore

def embed(texts):  # stand-in for a real model: one dimension per topic
    topics = [{"tea", "coffee", "beverages"}, {"flights", "lisbon", "travel"}]
    return [[float(len(set(t.lower().split()) & topic)) + 0.01 for topic in topics] for t in texts]

store = TiramemsuStore(
    Database("s.tiramemsu", text_index=True),
    index={"dims": 2, "embed": embed, "fields": ["text"]},
)
ns = ("users", "u1")
store.put(ns, "a", {"text": "I drink tea every morning", "score": 7})
store.put(ns, "b", {"text": "Booked flights to Lisbon", "score": 3})
store.put(ns, "c", {"text": "private note"}, index=False)   # no index statement, no vector

assert [h.key for h in store.search(ns, query="beverages")][0] == "a"   # by the vector
assert [h.key for h in store.search(ns, filter={"score": {"$gte": 5}})] == ["a"]

hit = store.search_with_evidence(ns, query="tea")[0]
print(hit.item.key, hit.score, hit.similarity, hit.lexical, hit.confidence, hit.authors)
```

- `fields` defaults to `["$"]`, the whole value as JSON text. Paths use LangGraph's
  syntax (`"a.b"`, `"tags[*]"`), and `index=[...]` on a put overrides them for that
  put.
- Without `embed` and `dims`, search uses the text channel only. LangGraph's own
  stores require both.
- Filters take equality and `$eq`, `$ne`, `$gt`, `$gte`, `$lt` and `$lte` on
  top-level fields. Any other operator raises `ValueError` before anything is
  read.
- `score` is the fused rank score, not a cosine similarity.
  `search_with_evidence` gives the similarity, the lexical score, each channel's
  rank and the evidence (confidence, confirmations, authors, added-at) of the
  statement that ranked the item.
- The store never calls a model: embeddings come from `IndexConfig.embed`, in
  your process. `abatch` awaits `aembed_documents` and `aembed_query`.

## The checkpointer

A checkpoint is a node with its thread, namespace, id, parent link, timestamp,
metadata (`rdf:JSON`) and serialized body. Channel values are nodes per thread,
namespace, channel and version, written only when `new_versions` names them, so
an unchanged channel is not written again. Pending writes are nodes per task and
index. Each `put` and each `put_writes` is one transaction. `delete_thread`,
`delete_for_runs` and `prune` retract, with the reasons `langgraph delete_thread`,
`langgraph delete_for_runs` and `langgraph prune`. `prune("keep_latest")` keeps,
per namespace, the latest checkpoint plus every ancestor and write its delta
channels need. `copy_thread` copies the whole checkpoint tree in one transaction.

The checkpointer passes LangGraph's conformance suite
(`langgraph-checkpoint-conformance` 0.0.3) at level FULL, 8 of 8 capabilities:
put, put_writes, get_tuple, list, delete_thread, delete_for_runs, copy_thread and
prune. The suite skips `delta_channel_history` and `transcript`: the saver does not
override them, and it uses the base class's `get_delta_channel_history`, which
walks parents through `get_tuple`.

### The memory at a step

Each checkpoint records the transaction that wrote it. `saver.store_view(config,
store)` returns a read-only store as of that transaction, and `saver.tag(config,
name)` names it with a tiramemsu tag.

```python
from typing import TypedDict
from langgraph.config import get_store
from langgraph.graph import START, END, StateGraph
from tiramemsu import Database
from tiramemsu_langgraph import TiramemsuSaver, TiramemsuStore

db = Database("steps.tiramemsu", text_index=True)
store, saver = TiramemsuStore(db), TiramemsuSaver(db)

class State(TypedDict, total=False):
    done: bool

def remember(state: State) -> State:
    get_store().put(("mem",), "k1", {"food": "tea"})
    return {"done": True}

g = StateGraph(State)
g.add_node("remember", remember)
g.add_edge(START, "remember")
g.add_edge("remember", END)
graph = g.compile(store=store, checkpointer=saver)
config = {"configurable": {"thread_id": "t1"}}
graph.invoke({"done": False}, config, durability="sync")

before = next(s for s in graph.get_state_history(config) if s.next == ("remember",))
assert saver.store_view(before.config, store).get(("mem",), "k1") is None
assert saver.store_view(config, store).get(("mem",), "k1").value == {"food": "tea"}
```

This holds only when the store and the saver share one file. With two files,
`store_view` raises `ValueError` naming both. Pass `durability="sync"` when you
need exact step boundaries. Under LangGraph's default `"async"` durability, a
step's checkpoint can commit after the next node's store writes, so the view of
that checkpoint may already include them.

## Thread forks

With `thread_forks=ForkConfig(dir)`, a write made while a graph runs with a
`thread_id` goes to a fork of the file for that thread, created on the thread's
first write. Reads in that thread's runs use the fork once it exists. Other
threads, and calls made outside a graph run, use the parent file.
`close_thread(thread_id)` merges the fork back if the merge is clean under
`ForkConfig.policy`, and otherwise records a merge request for a reviewer. A
thread that deletes facts the parent holds always needs review.

```python
from typing import TypedDict
from langgraph.config import get_store
from langgraph.graph import START, END, StateGraph
from tiramemsu import Database
from tiramemsu_langgraph import ForkConfig, TiramemsuStore

store = TiramemsuStore(Database("main.tiramemsu", text_index=True), thread_forks=ForkConfig("forks"))

class State(TypedDict, total=False):
    seen: bool

def node(state: State) -> State:
    s = get_store()
    if s.get(("shared",), "k") is None:
        s.put(("shared",), "k", {"v": 1})
        return {"seen": False}
    return {"seen": True}

g = StateGraph(State)
g.add_node("node", node)
g.add_edge(START, "node")
g.add_edge("node", END)
graph = g.compile(store=store)

graph.invoke({}, {"configurable": {"thread_id": "t1"}})          # writes to forks/thread-t1.tiramemsu
assert store.get(("shared",), "k") is None                        # the parent does not see it yet
report = store.close_thread("t1")
assert report["merged"] and store.get(("shared",), "k").value == {"v": 1}
```

## Differences from LangGraph's stores

- **Deletes retract.** `delete`, `put(..., None)`, `delete_thread`,
  `delete_for_runs` and `prune` retract statements, with a reason. The data stays
  in history and the file does not shrink: these calls reclaim no space.
- **TTL is refused.** `supports_ttl` is `False`, and a put with a TTL raises
  `NotImplementedError` and writes nothing, including through `batch`.
- **`score` is a fused rank score**, not a cosine similarity. Code that
  thresholds on similarity should use `search_with_evidence`.
- **Key order is not kept.** A changed field is a new statement, so `get` may
  return the top-level keys in a different order than they were put.
- **`updated_at`** is the instant of the newest live statement of the item. A put
  that only removes fields does not move it.
- **Text-only search** is allowed (`fields` without `embed`).
- **Namespace labels and keys are IRIs**, which tiramemsu never seals. A
  namespace that holds a user id cannot be erased by crypto-shredding.
- **No store conformance suite** is published for LangGraph stores, so none was
  run. The checkpointer passes `langgraph-checkpoint-conformance` (above).

### Erasure

Nothing in this store is deleted. Data that must be erasable has to be a sealed
literal: mark the field's predicate `sys:sensitive`. Its values are then sealed
with the item's key, and erasing the item destroys that key. Do not index a
sensitive field, because an index statement copies its text under a predicate
that is not sealed. Keep personal data out of namespace labels and keys.

```python
from tiramemsu import Database, Iri
from tiramemsu_langgraph import TiramemsuStore, field_iri, item_iri

db = Database("erase.tiramemsu", text_index=True)
store = TiramemsuStore(db)
with db.transact() as tx:
    tx.assert_(Iri(field_iri("email")), Iri("urn:tiramemsu:sys:sensitive"), True)

ns = ("users", "u1")
store.put(ns, "contact", {"email": "ann@example.org", "lang": "uk"}, index=False)
with db.transact() as tx:
    tx.erase_subject(Iri(item_iri(ns, "contact")))

value = store.get(ns, "contact").value
assert value["lang"] == "uk" and value["email"] != "ann@example.org"   # reads as sys:Erased
```

## File size

The script in `benchmarks/file_growth.py` runs a 100-turn chat graph whose
`messages` channel grows every turn, which is the worst case for a saver that
stores each version. Results of 2026-12-26 on macOS, `tiramemsu` 0.15.1:

| Saver | 100 turns (300 checkpoints) |
|---|---|
| `SqliteSaver` (langgraph-checkpoint-sqlite 3.2.0) | 8.7 MiB |
| `TiramemsuSaver` | 17.8 MiB (2.1×) |

Both savers store every version of the channel. The difference comes from blobs
stored as base64 literals (one third larger) and from the statement rows and
their indexes. When you do not need `store_view`, use `SqliteSaver` beside
`TiramemsuStore`.

## Async

`abatch` and every `a*` method of the saver run the blocking native call in
`asyncio.to_thread`. The binding releases the GIL during each call, so the event
loop keeps running. Writes still go one at a time through the file's single
writer.

## Development

```sh
uv venv .venv && uv pip install -p .venv/bin/python -e ../../bindings/python -e ".[test]"
.venv/bin/python -m pytest          # unit tests, conformance suite, README examples
.venv/bin/python -m mypy            # strict
.venv/bin/python benchmarks/file_growth.py
```

## License

MIT OR Apache-2.0.
