# tiramemsu-memory

CrewAI and LlamaIndex memory on [tiramemsu](https://github.com/Volland/tiramemsu), a
bitemporal memory database in one file. Your crew or agent keeps the memory API it already
calls, and gets three things its default store does not keep:

- **Forgetting is a retraction with a reason.** `forget`, `reset`, consolidation deletes
  and deleted chat messages leave the live view. Each one is recorded in a transaction
  with `sys:reason` (what was removed, and by which criteria) and `sys:author`. The
  removed records stay in the file's history.
- **Search results carry evidence.** Each hit carries the store's own similarity, plus
  its statement id, confidence, confirmations, the number of distinct authors and the
  transaction that added it. The adapter computes no score of its own.
- **The past stays readable.** `as_of(tx=...)` or `as_of(tag=...)` returns a read-only
  backend over the memory as it was then.

The store never calls a model. Vectors come from the framework's embedder or from yours.

```sh
pip install "tiramemsu-memory[crewai]"       # CrewAI 1.15+
pip install "tiramemsu-memory[llamaindex]"   # llama-index-core 0.14
```

## CrewAI

`TiramemsuStorage` implements CrewAI's `StorageBackend`: every synchronous method, the
three async ones, and the optional `touch_records`. Pass it to the unified `Memory`:

```python
from crewai import Memory
from tiramemsu_memory.crewai import TiramemsuStorage

def embed(texts):  # a stand-in; CrewAI's configured embedder works the same way
    return [[1.0 if w in t.lower() else 0.0 for w in ("lisbon", "seat", "food")] + [0.05] for t in texts]

storage = TiramemsuStorage("crew.tiramemsu", author="travel-crew")
memory = Memory(storage=storage, embedder=embed)
memory.remember("Ana prefers window seats", scope="/travel", categories=["pref"], importance=0.7)

[match] = memory.recall("which seat does Ana like?", depth="shallow", limit=1)
evidence = match.record.metadata["tiramemsu"]
print(match.record.content, "| authors:", evidence["authors"], "| confirmations:", evidence["confirmations"])
# → Ana prefers window seats | authors: 1 | confirmations: 0

memory.forget(record_ids=[match.record.id])
print(storage.count())
# → 0

# The record is gone from the live view and still in history, with the reason it went:
rows = storage.records.db.history().sparql("""
  SELECT ?text ?why ?who WHERE {
    ?record <urn:tiramemsu:memory:content> ?text ~ ?s .
    ?s tm:txRetracted ?t . ?t sys:reason ?why ; sys:author ?who }""")
for row in rows:
    print(row["text"], "|", row["why"], "|", row["who"])
# → Ana prefers window seats | delete record_ids=['*'] | travel-crew
```

`remember` given a scope, categories and an importance makes no LLM call, and neither does
`recall(depth="shallow")`. That is how these examples run offline. With fields left out,
CrewAI's own analysis runs as usual. The backend stores what CrewAI decides.

What each operation does here:

| CrewAI call | In the file |
|---|---|
| `remember`, `save` | One transaction per batch. A record is a node with one statement per field, and each statement is a member of the scope's named graph. The vector goes on the content statement. |
| `recall` / `search` | One exact vector search over the scope's graphs. Category and metadata filters over-fetch until `limit` records pass, so a filter never drops a hit. The score is the store's similarity. |
| `update` | Each changed field is superseded, so the old value stays in history. Unchanged fields are left alone. An update that changes nothing commits nothing. |
| `forget`, `delete` | Retractions, with `sys:reason` naming the operation and its criteria, for example `delete record_ids=['…']` or `delete scope=/travel categories=['pref']`. |
| `reset` | Retractions in one transaction, with reason `reset <scope>`. |
| `last_accessed` | A volatile value of the record node: no statement, no event, no history. A record never touched reads its creation time. |

Select the backend by a string instead, for example from configuration:

```python
from crewai import Memory
from tiramemsu_memory.crewai import TiramemsuStorage, register

register(author="travel-crew")  # Memory(storage="tiramemsu:<path>") now opens tiramemsu
memory = Memory(storage="tiramemsu:crew.tiramemsu", embedder=lambda texts: [[1.0, 0.0] for _ in texts])
print(type(memory._storage).__name__)
# → TiramemsuStorage
```

`register()` sets CrewAI's process-wide storage factory and replaces any other one. Specs
that do not start with `tiramemsu:`, such as `"lancedb"`, still go to CrewAI's own
storage. `unregister()` restores CrewAI's built-in selection.

Read the memory as it was before a change:

```python
from crewai.memory.types import MemoryRecord
from tiramemsu_memory.crewai import TiramemsuStorage

storage = TiramemsuStorage("crew.tiramemsu", dimensions=2)
storage.save([MemoryRecord(id="trip", content="Lisbon in May", embedding=[1.0, 0.0])])
storage.records.tag("before-trip")
trip = storage.get_record("trip")
storage.update(trip.model_copy(update={"content": "Lisbon in June", "embedding": [0.9, 0.1]}))

past = storage.as_of(tag="before-trip")
print(storage.get_record("trip").content, "| then:", past.get_record("trip").content)
# → Lisbon in June | then: Lisbon in May
try:
    past.save([MemoryRecord(content="nope")])
except PermissionError:
    print("the past is read-only")
# → the past is read-only
```

## LlamaIndex

`TiramemsuChatStore` is an `AsyncDBChatStore`, the short-term history of
`Memory.from_defaults(chat_store=...)`. Every message is a node. Deletes are retractions
with a reason, and archiving supersedes the message's status from `active` to
`archived`. `TiramemsuMemoryBlock` is a long-term memory block. It stores the messages
LlamaIndex flushes from short-term memory, and recalls them with one hybrid recall (words
plus vectors) whose hits name their source, confidence, confirmations and recording time.

```python
import asyncio
from llama_index.core.llms import ChatMessage
from llama_index.core.memory import Memory
from tiramemsu import Database
from tiramemsu_memory.llamaindex import TiramemsuChatStore, TiramemsuMemoryBlock

db = Database("agent.tiramemsu", text_index=True)
facts = TiramemsuMemoryBlock(db, name="facts", scope="/agent", priority=1, tokenizer_fn=str.split)
memory = Memory.from_defaults(
    session_id="s7",
    chat_store=TiramemsuChatStore(db),
    memory_blocks=[facts],
    token_limit=40,
    chat_history_token_ratio=0.5,
    token_flush_size=8,
    tokenizer_fn=str.split,  # count words, to make the flush predictable here
)

async def main():
    for role, text in [
        ("user", "Ana is vegetarian and lives in Lisbon"),
        ("assistant", "Noted, I will remember that"),
        ("user", "Book her a window seat for May"),
        ("assistant", "Booked seat 3A on the May flight"),
    ]:
        await memory.aput(ChatMessage(role=role, content=text))
    print(await facts.aget([ChatMessage(role="user", content="what does Ana eat?")]))

asyncio.run(main())
# → - Ana is vegetarian and lives in Lisbon (source: s7; confidence: none; confirmations: 0; recorded: *)
```

A flushed message becomes a record in the block's scope. Its session and role are layers
on its content statement. A `confidence` in the message's `additional_kwargs` becomes a
`v:confidence` layer. Set `embed_fn` to a LlamaIndex `BaseEmbedding`, or to a callable
from texts to vectors, to add vector recall. Pass `writer=` to send flushed messages
somewhere else instead, such as an extraction step, and the block stores nothing itself.
`atruncate` drops the lowest-ranked hits first.

Deleted messages stay in history:

```python
import asyncio
from llama_index.core.llms import ChatMessage
from tiramemsu_memory.llamaindex import TiramemsuChatStore

chat = TiramemsuChatStore("chat.tiramemsu")

async def main():
    await chat.add_messages("s1", [ChatMessage(role="user", content=t) for t in ("hello", "my card is 4242", "thanks")])
    await chat.delete_message("s1", 2)  # the id is the message's position, from 1
    print([m.content for m in await chat.get_messages("s1")])

asyncio.run(main())
# → ['hello', 'thanks']
rows = chat.db.history().sparql("""
  SELECT ?text ?why WHERE {
    ?m <urn:tiramemsu:memory:chat/content> ?text ~ ?s . ?s tm:txRetracted ?t . ?t sys:reason ?why }""")
print([(str(r["text"]), str(r["why"])) for r in rows])
# → [('my card is 4242', 'delete_message s1 2')]
```

A retraction keeps the text. To make data erasable, keep it out of these adapters, or
crypto-shred it with the `tiramemsu` package (`sys:sensitive` predicates and
`erase_subject`). The adapters themselves do not erase.

## The record encoding

Both adapters share `tiramemsu_memory.records`, so one file can hold a crew's memory and
an agent's, and plain SPARQL reads both.

| Statement | Meaning |
|---|---|
| `<urn:tiramemsu:memory:record:<id>>` | The record node (the id percent-encoded) |
| `m:content`, `m:scope`, `m:importance`, `m:source`, `m:private`, `m:createdAt` | One statement each |
| `m:category` | One statement per category |
| `<urn:tiramemsu:memory:meta/<key>>` | One statement per metadata entry: strings, numbers, booleans and dates as themselves, anything else as one `rdf:JSON` literal |
| graph `<urn:tiramemsu:memory:scope:/a/b>` | Every statement of a record in scope `/a/b`. A prefix covers its sub-scopes, so `/project` covers `/project/alpha` and not `/projects` |
| `v:confidence`, `<urn:tiramemsu:memory:layer/<name>>` | Layers on the content statement |
| `m:lastAccessed` (volatile) | Last access, in epoch milliseconds |

`m:` stands for `urn:tiramemsu:memory:`.

## Differences from the frameworks' own stores

- **Times** are kept to the millisecond and read back in UTC. The CrewAI adapter returns
  naive UTC, as CrewAI does.
- **Vectors** attach to the content statement. A vector sent with unchanged content is
  ignored. Changed content without a new vector stays unembedded, and `unembedded()`
  lists it.
- **Evidence** comes back under `metadata["tiramemsu"]`. That key is refused on save and
  dropped on update.
- **`last_accessed`** is volatile, so an as-of backend reads the creation time instead.
- **Private records** are stored with their `private` flag. CrewAI's own recall filters
  them, as it does with LanceDB.
- **Size:** a record is several statements, so writes cost more than one LanceDB row.
  `save` writes a whole batch in one transaction.

## Async

The async methods run the synchronous call in a worker thread. The binding releases the
GIL, so the event loop keeps running. Writes queue on tiramemsu's single writer.

## Development

```sh
python -m venv .venv && . .venv/bin/activate
pip install -e "../../bindings/python" -e ".[test]"   # or the tiramemsu wheel from PyPI
python -m pytest
mypy
```

The tests run real CrewAI and LlamaIndex objects, with stand-in embedders and LlamaIndex's
`MockLLM`, against real files. Nothing calls a model provider.

## License

MIT OR Apache-2.0
