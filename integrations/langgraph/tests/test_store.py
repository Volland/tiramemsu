"""TiramemsuStore: items, namespaces, puts, deletes, provenance and TTL."""

from __future__ import annotations

import asyncio
import time
from typing import Any, TypedDict

import pytest
from langgraph.config import get_store
from langgraph.graph import END, START, StateGraph
from langgraph.store.base import PutOp
from tiramemsu import Database, Iri, Stmt

from tiramemsu_langgraph import TiramemsuStore
from tiramemsu_langgraph import _names as N

NS = ("memories", "u1")


def item_statements(db: Database, ns: tuple[str, ...], key: str) -> dict[str, int]:
    return {
        st.p.value: st.eid
        for st in db.now().triples(s=Iri(N.item_iri(ns, key)))
        if isinstance(st.p, Iri)
    }


class S(TypedDict, total=False):
    found: Any


# @tg: verifies:: [[openspec:langgraph-store#Package implements BaseStore#Graph node reads and writes]]
def test_graph_node_reads_and_writes(store: TiramemsuStore) -> None:
    def write(state: S) -> S:
        get_store().put(NS, "k1", {"food": "tea"})
        return {}

    def read(state: S) -> S:
        item = get_store().get(NS, "k1")
        assert item is not None
        return {"found": (item.namespace, item.key, item.value)}

    g = StateGraph(S)
    g.add_node("write", write)
    g.add_node("read", read)
    g.add_edge(START, "write")
    g.add_edge("write", "read")
    g.add_edge("read", END)
    out = g.compile(store=store).invoke({})
    assert out["found"] == (NS, "k1", {"food": "tea"})


# @tg: verifies:: [[openspec:langgraph-store#Package implements BaseStore#Async variants]]
async def test_async_variants(store: TiramemsuStore, monkeypatch: pytest.MonkeyPatch) -> None:
    await store.aput(NS, "k1", {"food": "tea"})
    item = await store.aget(NS, "k1")
    assert item is not None and item.value == {"food": "tea"}

    # The blocking part of a batch runs in a worker thread: slow it down and the
    # event loop still ticks.
    run = store._run

    def slow_run(*args: Any) -> Any:
        time.sleep(0.3)
        return run(*args)

    monkeypatch.setattr(store, "_run", slow_run)
    ticks = 0

    async def ticker() -> None:
        nonlocal ticks
        while True:
            await asyncio.sleep(0.01)
            ticks += 1

    task = asyncio.create_task(ticker())
    item = await store.aget(NS, "k1")
    task.cancel()
    assert item is not None and item.value == {"food": "tea"}
    assert ticks >= 10


# @tg: verifies:: [[openspec:langgraph-store#Namespaces are named graphs#Round trip of labels]]
def test_round_trip_of_labels(store: TiramemsuStore) -> None:
    store.put(("a b", "ü/x"), "k", {"v": 1})
    assert store.list_namespaces() == [("a b", "ü/x")]
    item = store.get(("a b", "ü/x"), "k")
    assert item is not None and item.namespace == ("a b", "ü/x")


# @tg: verifies:: [[openspec:langgraph-store#Namespaces are named graphs#Prefix and depth]]
def test_prefix_and_depth(store: TiramemsuStore) -> None:
    store.put(("docs", "u1", "notes"), "a", {"v": 1})
    store.put(("docs", "u2"), "b", {"v": 2})
    store.put(("other",), "c", {"v": 3})
    assert store.list_namespaces(prefix=("docs",), max_depth=2) == [("docs", "u1"), ("docs", "u2")]
    assert store.list_namespaces(suffix=("notes",)) == [("docs", "u1", "notes")]
    assert store.list_namespaces(prefix=("docs", "*")) == [("docs", "u1", "notes"), ("docs", "u2")]
    assert store.list_namespaces(limit=1, offset=1) == [("docs", "u2")]


# @tg: verifies:: [[openspec:langgraph-store#Namespaces are named graphs#Deleted namespace disappears]]
def test_deleted_namespace_disappears(store: TiramemsuStore) -> None:
    store.put(("a",), "only", {"v": 1})
    store.put(("b",), "x", {"v": 1})
    store.delete(("a",), "only")
    assert store.list_namespaces() == [("b",)]


# @tg: verifies:: [[openspec:langgraph-store#Put writes only what changed#Unchanged put]]
def test_unchanged_put(store: TiramemsuStore, db: Database) -> None:
    value = {"food": "tea", "n": 3, "f": 3.0, "ok": True, "tags": ["a", "b"]}
    store.put(NS, "k1", value)
    before = store.get(NS, "k1")
    t = db.resolve("now")
    store.put(NS, "k1", dict(value))
    assert db.resolve("now") == t
    after = store.get(NS, "k1")
    assert before is not None and after is not None
    assert after.updated_at == before.updated_at


# @tg: verifies:: [[openspec:langgraph-store#Put writes only what changed#One field changes]]
def test_one_field_changes(store: TiramemsuStore, db: Database) -> None:
    store.put(NS, "k1", {"food": "tea", "city": "Lviv"})
    before = item_statements(db, NS, "k1")
    store.put(NS, "k1", {"food": "coffee", "city": "Lviv"})
    after = item_statements(db, NS, "k1")
    food, city = N.field_iri("food"), N.field_iri("city")
    assert after[city] == before[city]
    assert after[food] != before[food]
    t = db.resolve("now")
    changed = [st for st in db.history().triples(s=Iri(N.item_iri(NS, "k1"))) if st.t_ret == t]
    assert [st.eid for st in changed] == [before[food]]
    assert changed[0].ret_kind == "supersede"
    item = store.get(NS, "k1")
    assert item is not None and item.value == {"food": "coffee", "city": "Lviv"}


# @tg: verifies:: [[openspec:langgraph-store#Put writes only what changed#Nested value]]
def test_nested_value(store: TiramemsuStore) -> None:
    value = {
        "profile": {"name": "Ann", "langs": ["uk", "en"], "age": 30},
        "tags": ["a", {"b": [1, 2.5, None, True]}],
        "none": None,
        "big": 2**60,
        "float": 1.0,
        "text": "plain",
    }
    store.put(NS, "k1", value)
    item = store.get(NS, "k1")
    assert item is not None
    assert item.value == value
    assert type(item.value["float"]) is float and type(item.value["big"]) is int


# @tg: verifies:: [[openspec:langgraph-store#Delete retracts with a reason#Deleted item is gone now and kept in history]]
def test_deleted_item_is_gone_now_and_kept_in_history(store: TiramemsuStore, db: Database) -> None:
    store.put(NS, "k1", {"food": "tea"})
    t_before = db.resolve("now")
    with store.provenance(reason="user asked"):
        store.delete(NS, "k1")
    assert store.get(NS, "k1") is None
    assert store.search(NS) == []
    past = store.as_of(t_before).get(NS, "k1")
    assert past is not None and past.value == {"food": "tea"}
    last = store.history(NS, "k1")[-1]
    assert last.kind == "delete" and last.value is None and last.reason == "user asked"
    # Without a block the reason is the default.
    store.put(NS, "k2", {"x": 1})
    store.put(NS, "k2", None)
    assert store.history(NS, "k2")[-1].reason == "langgraph delete"


# @tg: verifies:: [[openspec:langgraph-store#Delete retracts with a reason#Deleting a missing item]]
def test_deleting_a_missing_item(store: TiramemsuStore, db: Database) -> None:
    store.put(NS, "other", {"v": 1})
    t = db.resolve("now")
    store.delete(NS, "never-put")
    assert db.resolve("now") == t


# @tg: verifies:: [[openspec:langgraph-store#Writes carry provenance from the application#Provenance block]]
def test_provenance_block(store: TiramemsuStore, db: Database) -> None:
    with store.provenance(author="agent7", confidence=0.6):
        store.put(NS, "k1", {"food": "tea", "city": "Lviv"})
    rows = list(
        db.now().sparql(
            f"SELECT ?who WHERE {{ <{N.item_iri(NS, 'k1')}> <{N.field_iri('food')}> ?o ~ ?r . "
            "?r tm:txAdded ?t . ?t sys:author ?who }"
        )
    )
    assert [r["who"].value for r in rows] == [N.AGENT + "agent7"]
    stmts = item_statements(db, NS, "k1")
    for f in ("food", "city"):
        layers = db.now().triples(s=Stmt(stmts[N.field_iri(f)]), p=Iri(N.V_CONFIDENCE))
        assert [st.o for st in layers] == [0.6]
    # Outside the block the configured author is back.
    assert store.history(NS, "k1")[-1].author == "agent7"
    store.put(NS, "k1", {"food": "coffee", "city": "Lviv"})
    assert store.history(NS, "k1")[-1].author == "app"


# @tg: verifies:: [[openspec:langgraph-store#Writes carry provenance from the application#Value keys are data]]
def test_value_keys_are_data(store: TiramemsuStore) -> None:
    store.put(NS, "k1", {"author": "mallory", "source": "forged", "food": "tea"})
    item = store.get(NS, "k1")
    assert item is not None and item.value["author"] == "mallory"
    entry = store.history(NS, "k1")[-1]
    assert entry.author == "app" and entry.source == "chat"


# @tg: verifies:: [[openspec:langgraph-store#TTL is not supported#TTL requested]]
def test_ttl_requested(store: TiramemsuStore, db: Database) -> None:
    assert store.supports_ttl is False
    store.put(NS, "seed", {"v": 1})
    t = db.resolve("now")
    with pytest.raises(NotImplementedError):
        store.put(NS, "k1", {"v": 1}, ttl=60)
    with pytest.raises(NotImplementedError):
        store.batch([PutOp(NS, "k1", {"v": 1}, ttl=60)])
    with pytest.raises(NotImplementedError):
        store.batch([PutOp(NS, "k2", {"v": 1}), PutOp(NS, "k1", {"v": 1}, ttl=60)])
    assert db.resolve("now") == t
    assert store.get(NS, "k1") is None and store.get(NS, "k2") is None


def test_invalid_namespaces_are_refused(store: TiramemsuStore) -> None:
    from langgraph.store.base import InvalidNamespaceError

    with pytest.raises(InvalidNamespaceError):
        store.batch([PutOp(("a.b",), "k", {"v": 1})])
    with pytest.raises(InvalidNamespaceError):
        store.put(("langgraph",), "k", {"v": 1})


def test_open_by_path(path: str) -> None:
    s = TiramemsuStore(path)
    s.put(NS, "k", {"v": 1})
    assert s.file() == path
    assert TiramemsuStore(Database(path)).get(NS, "k") is not None
