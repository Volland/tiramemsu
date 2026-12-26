"""TiramemsuSaver: checkpoints as statements, store views, deletes and copies."""

from __future__ import annotations

import operator
from pathlib import Path
from typing import Annotated, Any, TypedDict

import pytest
from langgraph.channels.delta import DeltaChannel
from langgraph.checkpoint.base import empty_checkpoint
from langgraph.config import get_store
from langgraph.graph import END, START, StateGraph
from tiramemsu import Database, Iri

from tiramemsu_langgraph import TiramemsuSaver, TiramemsuStore
from tiramemsu_langgraph import _names as N


class Count(TypedDict, total=False):
    n: int
    log: Annotated[list[str], operator.add]


def step(name: str) -> Any:
    def run(state: Count) -> Count:
        return {"n": state.get("n", 0) + 1, "log": [name]}

    return run


def chain(saver: TiramemsuSaver, store: TiramemsuStore | None = None, **compile: Any) -> Any:
    g = StateGraph(Count)
    g.add_node("a", step("a"))
    g.add_node("b", step("b"))
    g.add_edge(START, "a")
    g.add_edge("a", "b")
    g.add_edge("b", END)
    return g.compile(checkpointer=saver, store=store, **compile)


def cfg(thread: str) -> Any:
    return {"configurable": {"thread_id": thread}}


# @tg: verifies:: [[openspec:langgraph-checkpointer#Package implements BaseCheckpointSaver#Resume after interrupt]]
def test_resume_after_interrupt(saver: TiramemsuSaver, path: str) -> None:
    app = chain(saver, interrupt_before=["b"])
    first = app.invoke({"n": 0, "log": []}, cfg("t1"))
    assert first == {"n": 1, "log": ["a"]}
    assert app.get_state(cfg("t1")).next == ("b",)
    # Resume through a second handle on the file, as a restarted process would.
    again = chain(TiramemsuSaver(Database(path)), interrupt_before=["b"])
    assert again.invoke(None, cfg("t1")) == {"n": 2, "log": ["a", "b"]}
    assert again.get_state(cfg("t1")).next == ()


# @tg: verifies:: [[openspec:langgraph-checkpointer#Package implements BaseCheckpointSaver#Replay from an earlier checkpoint]]
def test_replay_from_an_earlier_checkpoint(saver: TiramemsuSaver) -> None:
    app = chain(saver)
    app.invoke({"n": 0, "log": []}, cfg("t1"))
    history = list(app.get_state_history(cfg("t1")))
    after_a = next(s for s in history if s.next == ("b",))
    forked = app.update_state(after_a.config, {"n": 10})
    out = app.invoke(None, forked)
    assert out["n"] == 11
    tuples = list(saver.list(cfg("t1")))
    forked_id = forked["configurable"]["checkpoint_id"]
    update = next(t for t in tuples if t.config["configurable"]["checkpoint_id"] == forked_id)
    assert update.parent_config is not None
    assert update.parent_config["configurable"]["checkpoint_id"] == after_a.config["configurable"]["checkpoint_id"]
    children = [
        t for t in tuples
        if t.parent_config and t.parent_config["configurable"]["checkpoint_id"] == after_a.config["configurable"]["checkpoint_id"]
    ]
    assert len(children) == 2  # the original run's next step and the update


# @tg: verifies:: [[openspec:langgraph-checkpointer#Package implements BaseCheckpointSaver#List with filter and limit]]
def test_list_with_filter_and_limit(saver: TiramemsuSaver) -> None:
    app = chain(saver)
    app.invoke({"n": 0, "log": []}, cfg("t1"))
    app.invoke({"n": 0, "log": []}, cfg("t1"))
    app.invoke({"n": 0, "log": []}, cfg("other"))
    everything = list(saver.list(cfg("t1")))
    assert len(everything) >= 5
    got = list(saver.list(cfg("t1"), filter={"source": "loop"}, limit=2))
    assert len(got) == 2
    assert all(t.metadata["source"] == "loop" for t in got)
    ids = [t.config["configurable"]["checkpoint_id"] for t in got]
    assert ids == sorted(ids, reverse=True)
    loops = [t for t in everything if t.metadata["source"] == "loop"]
    assert ids == [t.config["configurable"]["checkpoint_id"] for t in loops[:2]]
    assert all(t.config["configurable"]["thread_id"] == "t1" for t in everything)


def put(saver: TiramemsuSaver, parent: Any, values: dict[str, Any], versions: dict[str, Any], new: dict[str, Any]) -> Any:
    c = empty_checkpoint()
    c["channel_values"] = values
    c["channel_versions"] = versions
    return saver.put(parent, c, {"source": "loop", "step": 0}, new)


# @tg: verifies:: [[openspec:langgraph-checkpointer#Checkpoints are statements in one transaction#Unchanged channel]]
def test_unchanged_channel(saver: TiramemsuSaver, db: Database) -> None:
    base = {"configurable": {"thread_id": "t1", "checkpoint_ns": ""}}
    t0 = db.resolve("now")
    c1 = put(saver, base, {"a": 1, "b": "big"}, {"a": 1, "b": 1}, {"a": 1, "b": 1})
    assert db.resolve("now") == t0 + 1  # one transaction per put
    c2 = put(saver, c1, {"a": 2, "b": "big"}, {"a": 2, "b": 1}, {"a": 2})
    blobs_b = [
        st for st in db.now().triples(p=Iri(N.P_CHANNEL), o="b") if st.s.value.startswith(N.BLOB)
    ]
    blobs_a = [
        st for st in db.now().triples(p=Iri(N.P_CHANNEL), o="a") if st.s.value.startswith(N.BLOB)
    ]
    assert len(blobs_b) == 1 and len(blobs_a) == 2
    for conf, a in [(c1, 1), (c2, 2)]:
        tup = saver.get_tuple(conf)
        assert tup is not None and tup.checkpoint["channel_values"] == {"a": a, "b": "big"}


# @tg: verifies:: [[openspec:langgraph-checkpointer#Checkpoints are statements in one transaction#Pending writes survive]]
def test_pending_writes_survive(saver: TiramemsuSaver, path: str) -> None:
    base = {"configurable": {"thread_id": "t1", "checkpoint_ns": ""}}
    c1 = put(saver, base, {"a": 1}, {"a": 1}, {"a": 1})
    saver.put_writes(c1, [("a", 2), ("log", "x")], task_id="task-b", task_path="~b")
    saver.put_writes(c1, [("a", 3)], task_id="task-a", task_path="~a")
    saver.put_writes(c1, [("a", 99)], task_id="task-a", task_path="~a")  # already stored: kept
    reopened = TiramemsuSaver(Database(path))
    tup = reopened.get_tuple(c1)
    assert tup is not None
    assert tup.pending_writes == [("task-a", "a", 3), ("task-b", "a", 2), ("task-b", "log", "x")]


# @tg: verifies:: [[openspec:langgraph-checkpointer#A checkpoint reads the store as it was#Memory at a past step]]
def test_memory_at_a_past_step(db: Database) -> None:
    store = TiramemsuStore(db)
    saver = TiramemsuSaver(db)

    class S(TypedDict, total=False):
        done: bool

    def remember(state: S) -> S:
        get_store().put(("mem",), "k1", {"food": "tea"})
        return {"done": True}

    g = StateGraph(S)
    g.add_node("remember", remember)
    g.add_edge(START, "remember")
    g.add_edge("remember", END)
    app = g.compile(checkpointer=saver, store=store)
    # "sync" durability writes each checkpoint before the next step runs; with the
    # default "async" a checkpoint may commit after the next node's store writes.
    app.invoke({"done": False}, cfg("t1"), durability="sync")
    history = list(app.get_state_history(cfg("t1")))
    c1 = next(s for s in history if s.next == ("remember",))  # before the node ran
    c2 = next(s for s in history if s.next == ())  # after it
    assert saver.store_view(c1.config, store).get(("mem",), "k1") is None
    seen = saver.store_view(c2.config, store).get(("mem",), "k1")
    assert seen is not None and seen.value == {"food": "tea"}
    assert saver.store_view(c2.config).get(("mem",), "k1") is not None
    t = saver.tag(c1.config, "before-remember")
    assert store.as_of("before-remember").get(("mem",), "k1") is None
    assert t == saver.checkpoint_tx(c1.config)


# @tg: verifies:: [[openspec:langgraph-checkpointer#A checkpoint reads the store as it was#Different files]]
def test_different_files(tmp_path: Path) -> None:
    a, b = str(tmp_path / "store.tiramemsu"), str(tmp_path / "saver.tiramemsu")
    store = TiramemsuStore(a)
    saver = TiramemsuSaver(b)
    chain(saver).invoke({"n": 0, "log": []}, cfg("t1"))
    with pytest.raises(ValueError) as err:
        saver.store_view(cfg("t1"), store)
    assert a in str(err.value) and b in str(err.value)


# @tg: verifies:: [[openspec:langgraph-checkpointer#Thread deletion retracts#Deleted thread]]
def test_deleted_thread(saver: TiramemsuSaver, db: Database) -> None:
    app = chain(saver)
    app.invoke({"n": 0, "log": []}, cfg("t1"))
    app.invoke({"n": 0, "log": []}, cfg("t2"))
    saver.delete_thread("t1")
    assert list(saver.list(cfg("t1"))) == []
    assert saver.get_tuple(cfg("t1")) is None
    assert len(list(saver.list(cfg("t2")))) > 0
    rows = list(
        db.history().sparql(
            f"SELECT ?c ?why WHERE {{ ?c <{N.P_IN_THREAD}> <{N.thread_iri('t1')}> ~ ?r . "
            f"?c <{N.P_ID}> ?id . ?r tm:txRetracted ?tr . ?tr sys:reason ?why }}"
        )
    )
    assert rows and {r["why"] for r in rows} == {"langgraph delete_thread"}


def add(state: list[str] | None, writes: Any) -> list[str]:
    out = list(state or [])
    for w in writes:
        out.extend(w if isinstance(w, list) else [w])
    return out


class D(TypedDict, total=False):
    items: Annotated[list[str], DeltaChannel(add, snapshot_frequency=1000)]


def delta_graph(saver: TiramemsuSaver) -> Any:
    def node(state: D) -> D:
        return {"items": [f"x{len(state.get('items') or [])}"]}

    g = StateGraph(D)
    g.add_node("node", node)
    g.add_edge(START, "node")
    g.add_edge("node", END)
    return g.compile(checkpointer=saver)


# @tg: verifies:: [[openspec:langgraph-checkpointer#Thread deletion retracts#Prune keeps what the latest needs]]
def test_prune_keeps_what_the_latest_needs(saver: TiramemsuSaver) -> None:
    app = delta_graph(saver)
    for _ in range(4):
        app.invoke({"items": []}, cfg("t1"))
    state = app.get_state(cfg("t1")).values
    assert len(state["items"]) == 4
    before = saver.get_tuple(cfg("t1"))
    assert before is not None and "items" not in before.checkpoint["channel_values"]
    total = len(list(saver.list(cfg("t1"))))
    saver.prune(["t1"], strategy="keep_latest")
    after = saver.get_tuple(cfg("t1"))
    assert after is not None
    assert after.checkpoint == before.checkpoint and after.metadata == before.metadata
    assert app.get_state(cfg("t1")).values == state
    kept = len(list(saver.list(cfg("t1"))))
    assert 1 < kept <= total


def test_prune_without_delta_channels_keeps_one(saver: TiramemsuSaver) -> None:
    app = chain(saver)
    app.invoke({"n": 0, "log": []}, cfg("t1"))
    state = app.get_state(cfg("t1")).values
    saver.prune(["t1"])
    assert len(list(saver.list(cfg("t1")))) == 1
    assert app.get_state(cfg("t1")).values == state
    saver.prune(["t1"], strategy="delete")
    assert list(saver.list(cfg("t1"))) == []


# @tg: verifies:: [[openspec:langgraph-checkpointer#Copying a thread copies its checkpoint tree#Copy then diverge]]
def test_copy_then_diverge(saver: TiramemsuSaver, db: Database) -> None:
    app = chain(saver)
    app.invoke({"n": 0, "log": []}, cfg("t1"))
    t1 = [t.config["configurable"]["checkpoint_id"] for t in saver.list(cfg("t1"))]
    t0 = db.resolve("now")
    saver.copy_thread("t1", "t2")
    assert db.resolve("now") == t0 + 1  # one transaction
    assert [t.config["configurable"]["checkpoint_id"] for t in saver.list(cfg("t2"))] == t1
    assert app.get_state(cfg("t2")).values == app.get_state(cfg("t1")).values
    app.invoke({"n": 100, "log": []}, cfg("t2"))
    assert [t.config["configurable"]["checkpoint_id"] for t in saver.list(cfg("t1"))] == t1
    t2 = [t.config["configurable"]["checkpoint_id"] for t in saver.list(cfg("t2"))]
    assert len(t2) > len(t1) and set(t1) < set(t2)
    parents = {
        t.config["configurable"]["checkpoint_id"]: t.parent_config["configurable"]["checkpoint_id"]
        for t in saver.list(cfg("t2"))
        if t.parent_config
    }
    for t in saver.list(cfg("t1")):
        if t.parent_config:
            assert parents[t.config["configurable"]["checkpoint_id"]] == t.parent_config["configurable"]["checkpoint_id"]


async def test_async_saver(saver: TiramemsuSaver) -> None:
    app = chain(saver)
    out = await app.ainvoke({"n": 0, "log": []}, cfg("t1"))
    assert out == {"n": 2, "log": ["a", "b"]}
    got = [t async for t in saver.alist(cfg("t1"), limit=1)]
    assert len(got) == 1
    tup = await saver.aget_tuple(cfg("t1"))
    assert tup is not None and tup.checkpoint["channel_values"]["n"] == 2
