# langgraph-store Specification

## Purpose

`TiramemsuStore` is a LangGraph `BaseStore` over a tiramemsu file: namespaced items become statements in named graphs, so every earlier value stays readable, deletes are retractions, and search is hybrid recall with evidence.

## Requirements

### Requirement: Package implements BaseStore
The `tiramemsu-langgraph` package SHALL provide a `BaseStore` subclass that implements `batch` and `abatch` for `GetOp`, `PutOp`, `SearchOp` and `ListNamespacesOp`, so the inherited `get`, `put`, `delete`, `search`, `list_namespaces` and their async variants work. It SHALL reach the database only through the public `tiramemsu` API and SHALL be usable as the `store` of a compiled LangGraph graph.

#### Scenario: Graph node reads and writes
- **WHEN** a compiled graph with the store runs a node that puts `("memories", "u1"), "k1", {"food": "tea"}` and a later node gets it
- **THEN** the later node receives an item with that namespace, key and value

#### Scenario: Async variants
- **WHEN** `aput` then `aget` are awaited for the same item
- **THEN** `aget` returns the value `aput` wrote, and the event loop was not blocked by the native call

### Requirement: Namespaces are named graphs
Each namespace SHALL map to one named graph by a reversible encoding of its labels, and every statement of an item SHALL be a member of its namespace's graph. `list_namespaces` SHALL return the namespaces that hold at least one live item, filtered by `prefix`, `suffix` (with `*` wildcards) and `max_depth`, then cut by `offset` and `limit`.

#### Scenario: Round trip of labels
- **WHEN** an item is put in namespace `("a b", "ü/x")`
- **THEN** `list_namespaces()` returns `("a b", "ü/x")` exactly

#### Scenario: Prefix and depth
- **WHEN** items exist in `("docs", "u1", "notes")` and `("docs", "u2")`
- **THEN** `list_namespaces(prefix=("docs",), max_depth=2)` returns `("docs", "u1")` and `("docs", "u2")`

#### Scenario: Deleted namespace disappears
- **WHEN** the only item of a namespace is deleted
- **THEN** `list_namespaces()` no longer returns it

### Requirement: Put writes only what changed
A put SHALL store each top-level value field as one statement about the item. For an existing item it SHALL write nothing for an unchanged field, supersede a changed field, retract a removed field and assert an added one, all in one transaction. Nested objects and lists SHALL be stored as JSON literals. `get` SHALL return the value as put, with `created_at` the instant of the item's first put and `updated_at` the instant of its latest change.

#### Scenario: Unchanged put
- **WHEN** the same value is put twice
- **THEN** the second put commits no statement change and `updated_at` is unchanged

#### Scenario: One field changes
- **WHEN** `{"food": "tea", "city": "Lviv"}` is replaced by `{"food": "coffee", "city": "Lviv"}`
- **THEN** only the `food` statement is superseded and the `city` statement keeps its id

#### Scenario: Nested value
- **WHEN** a value with a nested object and a list is put and read back
- **THEN** `get` returns an equal value

### Requirement: Delete retracts with a reason
`delete` and a put whose value is `None` SHALL retract every live statement of the item in one transaction and record `sys:reason` (default `"langgraph delete"`, or the reason of the active provenance block). The item SHALL be absent from `get` and `search` in the now view and SHALL stay readable through the store's past views. No store operation SHALL delete a row.

#### Scenario: Deleted item is gone now and kept in history
- **WHEN** an item is deleted with reason `"user asked"`
- **THEN** `get` returns `None`, `store.as_of(t)` for a transaction before the delete returns the item, and `store.history(ns, key)` ends with a retraction carrying `"user asked"`

#### Scenario: Deleting a missing item
- **WHEN** a key that was never put is deleted
- **THEN** the call succeeds and commits no statement

### Requirement: Search is hybrid recall over indexed fields
With an `IndexConfig`, a put SHALL store one string statement per indexed field path present in the value and, when `embed` is set, its vector computed by the caller's embedder before the write. A search with `query` SHALL run one hybrid recall over the namespace prefix's graphs, rank items by their best hit, and set `score` to the fused score. Without `query` it SHALL list items. A put with `index=False` SHALL store no index statements.

#### Scenario: Semantic hit
- **WHEN** the store has a 4-dimension `IndexConfig` with a test embedder, two items are put, and a query shares no word with the closer item
- **THEN** the closer item is ranked first by its vector hit

#### Scenario: Text only
- **WHEN** the store's index names `fields` but no `embed` and `dims` (allowed by this store, not by LangGraph's), and the query shares a word with one item
- **THEN** search returns that item from the text channel

#### Scenario: Item not indexed
- **WHEN** an item is put with `index=False`
- **THEN** it has no index statement and no vector, and `get` and a search without `query` still return it

### Requirement: Filters use LangGraph operators
A search `filter` SHALL match top-level value fields by equality or by `$eq`, `$ne`, `$gt`, `$gte`, `$lt` and `$lte`, combined with AND, before `offset` and `limit` are applied. An unknown operator SHALL raise `ValueError`.

#### Scenario: Range filter
- **WHEN** items have `score` 3, 5 and 7 and the filter is `{"score": {"$gte": 5}}`
- **THEN** the items with 5 and 7 are returned

#### Scenario: Unknown operator
- **WHEN** the filter uses `$in`
- **THEN** search raises `ValueError` and reads nothing

### Requirement: Writes carry provenance from the application
Every transaction the store writes SHALL carry `sys:author` and `sys:source` from the store's configuration, overridden inside a `provenance(author=, source=, reason=, confidence=)` block. A confidence given there SHALL be written as a `v:confidence` layer on each field statement the put writes. Item values SHALL never be read as provenance.

#### Scenario: Provenance block
- **WHEN** a put runs inside `store.provenance(author="agent7", confidence=0.6)`
- **THEN** its transaction has `sys:author` agent7 and each written field has a `v:confidence` 0.6 layer

#### Scenario: Value keys are data
- **WHEN** a value contains the key `"author"`
- **THEN** it is stored as a field and the transaction's author is the configured one

### Requirement: Past values are readable
`store.as_of(ref)` SHALL return a read-only store whose reads see the file as of a transaction number, tag or instant, and whose writes raise. `store.history(namespace, key)` SHALL return every value change of the item in order, each with its transaction, instant, author and reason.

#### Scenario: As of a tag
- **WHEN** a tag `before` is written, then an item is changed
- **THEN** `store.as_of("before").get(...)` returns the old value and its `put` raises

#### Scenario: History of an item
- **WHEN** an item is put, changed and deleted
- **THEN** `history` returns three entries in order, the last a retraction

### Requirement: TTL is not supported
The store SHALL report `supports_ttl = False`. A put that passes a TTL SHALL raise `NotImplementedError`, as LangGraph's base `put` does for a store without TTL, and a `PutOp` with a TTL given to `batch` directly SHALL raise the same error and write nothing.

#### Scenario: TTL requested
- **WHEN** a put passes `ttl=60`, or `batch` receives a `PutOp` with `ttl=60`
- **THEN** it raises `NotImplementedError` and writes nothing

### Requirement: Threads can write to a fork
When thread forks are enabled, a write made while a graph runs with a `thread_id` SHALL go to a fork of the file labelled from that thread id, created on the thread's first write; reads in that run SHALL use the fork once it exists. `store.close_thread(thread_id)` SHALL merge back only a merge clean under the parent's policy, otherwise record a pending merge request, and return the report.

#### Scenario: Isolated thread
- **WHEN** thread `t1` puts an item and thread `t2` gets the same key before `t1` is closed
- **THEN** `t2` does not see it

#### Scenario: Close merges
- **WHEN** `t1` is closed and its merge is clean
- **THEN** the item is readable from the parent store
