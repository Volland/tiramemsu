"""TiramemsuStore past views: as_of and history."""

from __future__ import annotations

import pytest
from tiramemsu import Database

from tiramemsu_langgraph import TiramemsuStore

NS = ("memories", "u1")


# @tg: verifies:: [[openspec:langgraph-store#Past values are readable#As of a tag]]
def test_as_of_a_tag(store: TiramemsuStore, db: Database) -> None:
    store.put(NS, "k1", {"food": "tea"})
    with db.transact() as tx:
        tx.tag("before")
    store.put(NS, "k1", {"food": "coffee"})
    past = store.as_of("before")
    assert past.read_only
    old = past.get(NS, "k1")
    assert old is not None and old.value == {"food": "tea"}
    now = store.get(NS, "k1")
    assert now is not None and now.value == {"food": "coffee"}
    with pytest.raises(PermissionError):
        past.put(NS, "k1", {"food": "juice"})
    assert past.search(NS)[0].value == {"food": "tea"}
    instant = store.as_of(old.updated_at)
    item = instant.get(NS, "k1")
    assert item is not None and item.value == {"food": "tea"}


# @tg: verifies:: [[openspec:langgraph-store#Past values are readable#History of an item]]
def test_history_of_an_item(store: TiramemsuStore) -> None:
    store.put(NS, "k1", {"food": "tea", "city": "Lviv"})
    with store.provenance(author="agent7", reason="user moved"):
        store.put(NS, "k1", {"food": "tea", "city": "Kyiv"})
    with store.provenance(reason="user asked"):
        store.delete(NS, "k1")
    h = store.history(NS, "k1")
    assert [e.kind for e in h] == ["put", "put", "delete"]
    assert h[0].value == {"food": "tea", "city": "Lviv"}
    assert h[1].value == {"food": "tea", "city": "Kyiv"}
    assert (h[1].author, h[1].reason) == ("agent7", "user moved")
    assert h[2].value is None and h[2].reason == "user asked" and h[2].author == "app"
    assert h[0].t < h[1].t < h[2].t and h[0].at <= h[1].at <= h[2].at
    assert store.history(NS, "never") == []


def test_item_times(store: TiramemsuStore) -> None:
    store.put(NS, "k1", {"a": 1})
    first = store.get(NS, "k1")
    store.put(NS, "k1", {"a": 2})
    second = store.get(NS, "k1")
    assert first is not None and second is not None
    assert second.created_at == first.created_at
    assert second.updated_at >= first.updated_at
