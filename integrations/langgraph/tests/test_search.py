"""TiramemsuStore search: hybrid recall over index statements, and filters."""

from __future__ import annotations

from typing import Any

import pytest
from tiramemsu import Database, Iri

from tiramemsu_langgraph import TiramemsuStore
from tiramemsu_langgraph import _names as N

from .conftest import topic_embed

NS = ("memories", "u1")


def index_statements(db: Database, key: str) -> list[Any]:
    return db.now().triples(s=Iri(N.item_iri(NS, key)), p=Iri(N.INDEX))


# @tg: verifies:: [[openspec:langgraph-store#Search is hybrid recall over indexed fields#Semantic hit]]
def test_semantic_hit(db: Database) -> None:
    store = TiramemsuStore(db, index={"dims": 4, "embed": topic_embed, "fields": ["text"]})
    store.put(NS, "drink", {"text": "I drink tea every morning"})
    store.put(NS, "trip", {"text": "Booked flights to Lisbon"})
    hits = store.search(NS, query="beverages")
    assert [h.key for h in hits][0] == "drink"
    assert hits[0].score is not None and hits[0].score > 0
    ev = store.search_with_evidence(NS, query="beverages")
    assert ev[0].item.key == "drink"
    assert ev[0].vector_rank == 1 and ev[0].text_rank is None
    assert ev[0].similarity is not None and ev[0].similarity > 0.9


# @tg: verifies:: [[openspec:langgraph-store#Search is hybrid recall over indexed fields#Text only]]
def test_text_only(db: Database) -> None:
    store = TiramemsuStore(db, index={"fields": ["text"]})
    store.put(NS, "a", {"text": "the cat sleeps on the sofa"})
    store.put(NS, "b", {"text": "rust compiler error"})
    hits = store.search(NS, query="compiler")
    assert [h.key for h in hits] == ["b"]
    ev = store.search_with_evidence(NS, query="compiler")
    assert ev[0].text_rank == 1 and ev[0].vector_rank is None and ev[0].lexical


# @tg: verifies:: [[openspec:langgraph-store#Search is hybrid recall over indexed fields#Item not indexed]]
def test_item_not_indexed(db: Database) -> None:
    store = TiramemsuStore(db, index={"dims": 4, "embed": topic_embed, "fields": ["text"]})
    store.put(NS, "hidden", {"text": "secret tea recipe"}, index=False)
    store.put(NS, "shown", {"text": "tea and coffee"})
    assert index_statements(db, "hidden") == []
    vectors = db.now().vector_search(Iri(N.EMBEDDING + "default"), [1.0, 0.0, 0.0, 0.0], limit=50)
    assert {h.s.value for h in vectors} == {N.item_iri(NS, "shown")}
    item = store.get(NS, "hidden")
    assert item is not None and item.value == {"text": "secret tea recipe"}
    assert {h.key for h in store.search(NS)} == {"hidden", "shown"}
    assert [h.key for h in store.search(NS, query="tea")] == ["shown"]


def test_index_follows_the_value(db: Database) -> None:
    calls: list[list[str]] = []

    def counting(texts: Any) -> list[list[float]]:
        calls.append(list(texts))
        return topic_embed(texts)

    store = TiramemsuStore(db, index={"dims": 4, "embed": counting, "fields": ["text", "tags[*]"]})
    store.put(NS, "a", {"text": "espresso", "tags": ["dog", "trip"]})
    assert sorted(st.o for st in index_statements(db, "a")) == ["dog", "espresso", "trip"]
    calls.clear()
    store.put(NS, "a", {"text": "espresso", "tags": ["dog"]})
    assert calls == []  # nothing new to embed
    assert sorted(st.o for st in index_statements(db, "a")) == ["dog", "espresso"]
    store.put(NS, "a", {"text": "python bug", "tags": ["dog"]}, index=["text"])
    assert sorted(st.o for st in index_statements(db, "a")) == ["python bug"]
    assert calls == [["python bug"]]


def test_whole_value_is_the_default_index(db: Database) -> None:
    store = TiramemsuStore(db, index={"dims": 4, "embed": topic_embed})
    store.put(NS, "a", {"note": "puppy", "n": 1})
    assert [st.o for st in index_statements(db, "a")] == ['{"n": 1, "note": "puppy"}']
    assert [h.key for h in store.search(NS, query="pets")] == ["a"]


def test_search_without_index_lists(store: TiramemsuStore) -> None:
    store.put(NS, "a", {"v": 1})
    store.put(("memories", "u2"), "b", {"v": 2})
    store.put(NS, "a", {"v": 3})
    assert [h.key for h in store.search(("memories",), query="anything")] == ["a", "b"]
    assert [h.key for h in store.search(("memories",), limit=1, offset=1)] == ["b"]
    assert store.search(("nothing",)) == []


# @tg: verifies:: [[openspec:langgraph-store#Filters use LangGraph operators#Range filter]]
def test_range_filter(store: TiramemsuStore) -> None:
    for key, score in [("three", 3), ("five", 5), ("seven", 7)]:
        store.put(NS, key, {"score": score, "kind": "x" if score != 7 else "y"})
    got = store.search(NS, filter={"score": {"$gte": 5}})
    assert sorted(h.key for h in got) == ["five", "seven"]
    assert [h.key for h in store.search(NS, filter={"score": {"$gt": 3, "$lt": 7}})] == ["five"]
    assert sorted(h.key for h in store.search(NS, filter={"kind": "x"})) == ["five", "three"]
    assert [h.key for h in store.search(NS, filter={"kind": {"$ne": "x"}})] == ["seven"]
    assert len(store.search(NS, filter={"score": {"$lte": 7}}, limit=2)) == 2


# @tg: verifies:: [[openspec:langgraph-store#Filters use LangGraph operators#Unknown operator]]
def test_unknown_operator(store: TiramemsuStore, monkeypatch: pytest.MonkeyPatch) -> None:
    store.put(NS, "a", {"score": 1})

    def no_reads(*args: Any) -> Any:
        raise AssertionError("read after a refused filter")

    monkeypatch.setattr(store, "_run", no_reads)
    monkeypatch.setattr(store, "_plan", no_reads)
    with pytest.raises(ValueError, match=r"\$in"):
        store.search(NS, filter={"score": {"$in": [1, 2]}})
