"""TiramemsuStore thread forks: a thread's writes go to a fork until it is closed."""

from __future__ import annotations

from pathlib import Path
from typing import Any, TypedDict

from langgraph.config import get_store
from langgraph.graph import END, START, StateGraph
from tiramemsu import Database

from tiramemsu_langgraph import ForkConfig, TiramemsuStore

NS = ("memories", "shared")


class S(TypedDict, total=False):
    op: str
    found: Any


def node(state: S) -> S:
    store = get_store()
    if state["op"] == "put":
        store.put(NS, "k1", {"food": "tea"})
        return {}
    if state["op"] == "delete":
        store.delete(NS, "k0")
        return {}
    item = store.get(NS, "k1")
    return {"found": None if item is None else item.value}


def graph(store: TiramemsuStore) -> Any:
    g = StateGraph(S)
    g.add_node("node", node)
    g.add_edge(START, "node")
    g.add_edge("node", END)
    return g.compile(store=store)


def run(app: Any, thread: str, op: str) -> Any:
    return app.invoke({"op": op}, {"configurable": {"thread_id": thread}}).get("found")


# @tg: verifies:: [[openspec:langgraph-store#Threads can write to a fork#Isolated thread]]
def test_isolated_thread(db: Database, tmp_path: Path) -> None:
    store = TiramemsuStore(db, thread_forks=ForkConfig(str(tmp_path / "forks")))
    app = graph(store)
    run(app, "t1", "put")
    assert store.thread_fork("t1") is not None
    assert run(app, "t1", "get") == {"food": "tea"}
    assert run(app, "t2", "get") is None
    assert store.get(NS, "k1") is None  # outside a run: the parent file
    assert store.thread_fork("t2") is None  # reads never fork


# @tg: verifies:: [[openspec:langgraph-store#Threads can write to a fork#Close merges]]
def test_close_merges(db: Database, tmp_path: Path) -> None:
    store = TiramemsuStore(db, author="app", thread_forks=ForkConfig(str(tmp_path / "forks")))
    app = graph(store)
    run(app, "t1", "put")
    report = store.close_thread("t1")
    assert report is not None and report["merged"] is True and report["request"] is None
    item = store.get(NS, "k1")
    assert item is not None and item.value == {"food": "tea"}
    assert run(app, "t2", "get") == {"food": "tea"}
    assert store.close_thread("never-wrote") is None


def test_unclean_close_records_a_request(db: Database, tmp_path: Path) -> None:
    store = TiramemsuStore(db, thread_forks=ForkConfig(str(tmp_path / "forks")))
    store.put(NS, "k0", {"food": "parent fact"})
    run(graph(store), "t1", "delete")  # retracting the parent's statements needs review
    report = store.close_thread("t1", note="review me")
    assert report is not None and report["merged"] is False
    assert report["request"] is not None
    assert store.get(NS, "k0") is not None
    assert any(r.get("note") == "review me" for r in db.merge_requests())
