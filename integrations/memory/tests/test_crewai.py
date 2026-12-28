from __future__ import annotations

import asyncio
from datetime import datetime, timedelta
from pathlib import Path
from typing import Any, Iterator

import pytest
from crewai import Memory
from crewai.memory.storage.backend import EmbeddingDimensionMismatchError, StorageBackend
from crewai.memory.storage.lancedb_storage import LanceDBStorage
from crewai.memory.types import MemoryRecord
from tiramemsu import Database

from tiramemsu_memory.crewai import TiramemsuStorage, register, unregister
from tiramemsu_memory.records import P_CONTENT, record_iri

from .conftest import latest, topic_embed


@pytest.fixture
def storage(db: Database) -> TiramemsuStorage:
    return TiramemsuStorage(db, dimensions=4, author="crew")


def rec(id: str, content: str, **kw: Any) -> MemoryRecord:
    kw.setdefault("embedding", topic_embed([content])[0])
    kw.setdefault("created_at", datetime(2026, 12, 1, 12, 0, 0))
    return MemoryRecord(id=id, content=content, **kw)


def test_crewai_dimension_error(db: Database) -> None:
    storage = TiramemsuStorage(db, dimensions=3072)
    with pytest.raises(EmbeddingDimensionMismatchError):
        storage.save([rec("r", "x", embedding=[0.0] * 1536)])


# @tg: verifies:: [[openspec:crewai-memory#StorageBackend protocol#Protocol conformance]]
def test_protocol_conformance(db: Database, storage: TiramemsuStorage) -> None:
    assert isinstance(storage, StorageBackend)
    memory = Memory(storage=storage, embedder=topic_embed)
    saved = memory.remember(
        "Ana prefers window seats on Lisbon flights",
        scope="/travel",
        categories=["pref"],
        importance=0.7,
        source="ana",
    )
    assert saved is not None
    memory.remember("The team budget is fixed", scope="/work", categories=["budget"], importance=0.4)
    matches = memory.recall("which seat on the lisbon flight", depth="shallow", limit=3)
    assert matches and matches[0].record.id == saved.id
    evidence = matches[0].record.metadata["tiramemsu"]
    assert evidence["eid"] == db.now().triples(s=record_iri(saved.id), p=P_CONTENT)[0].eid
    assert memory.list_scopes("/") == ["/travel", "/work"]
    assert memory.list_categories() == {"budget": 1, "pref": 1}
    info = memory.info("/travel")
    assert info.record_count == 1 and info.categories == ["pref"]
    updated = memory.update(saved.id, importance=0.9)
    assert updated.importance == 0.9 and storage.get_record(saved.id).importance == 0.9  # type: ignore[union-attr]
    assert memory.forget(record_ids=[saved.id]) == 1
    assert storage.get_record(saved.id) is None
    assert storage.count() == 1
    memory.reset()
    assert storage.count() == 0
    # everything is still in the history view
    assert len(db.history().triples(p=P_CONTENT)) >= 2
    memory.close() if hasattr(memory, "close") else None


def test_listing_and_scopes(storage: TiramemsuStorage) -> None:
    storage.save(
        [
            rec("a", "Lisbon", scope="/trips/2027/may", created_at=datetime(2026, 1, 1)),
            rec("b", "seat", scope="/trips/2027", created_at=datetime(2026, 1, 2)),
            rec("c", "food", scope="/people", created_at=datetime(2026, 1, 3)),
        ]
    )
    assert [r.id for r in storage.list_records()] == ["c", "b", "a"]
    assert [r.id for r in storage.list_records(limit=1, offset=1)] == ["b"]
    assert storage.list_scopes("/") == ["/people", "/trips"]
    assert storage.list_scopes("/trips") == ["/trips/2027"]
    assert storage.list_scopes("/trips/2027") == ["/trips/2027/may"]
    info = storage.get_scope_info("/trips")
    assert info.record_count == 2 and info.child_scopes == ["/trips/2027"]
    assert info.oldest_record == datetime(2026, 1, 1) and info.newest_record == datetime(2026, 1, 2)
    assert storage.count("/trips") == 2


def test_delete_by_criteria(db: Database, storage: TiramemsuStorage) -> None:
    storage.save(
        [
            rec("old", "Lisbon", categories=["pref"], created_at=datetime(2025, 1, 1)),
            rec("new", "Lisbon", categories=["pref"], created_at=datetime(2026, 6, 1)),
            rec("other", "seat", categories=["fact"], metadata={"k": 1}, created_at=datetime(2025, 1, 1)),
        ]
    )
    assert storage.delete(older_than=datetime(2026, 1, 1), categories=["pref"]) == 1
    assert sorted(r.id for r in storage.list_records()) == ["new", "other"]
    assert storage.delete(metadata_filter={"k": 1}) == 1
    t = latest(db)
    assert storage.delete(record_ids=["missing"]) == 0 and latest(db) == t


# @tg: verifies:: [[openspec:crewai-memory#StorageBackend protocol#Async mirrors]]
def test_async_mirrors(path: str, tmp_path: Path) -> None:
    sync = TiramemsuStorage(str(tmp_path / "sync.tiramemsu"), dimensions=4, author="crew")
    asyn = TiramemsuStorage(str(tmp_path / "async.tiramemsu"), dimensions=4, author="crew")
    records = [rec("a", "Lisbon in May"), rec("b", "window seat"), rec("c", "vegetarian food")]
    q = topic_embed(["lisbon seat"])[0]

    sync.save(records)
    s_hits = sync.search(q, limit=3)
    s_deleted = sync.delete(record_ids=["b"])

    async def run() -> Any:
        await asyn.asave(records)
        hits = await asyn.asearch(q, limit=3)
        deleted = await asyn.adelete(record_ids=["b"])
        return hits, deleted

    a_hits, a_deleted = asyncio.run(run())

    def strip(hits: Any) -> Any:
        return [(r.id, r.content, round(score, 9)) for r, score in hits]

    assert strip(a_hits) == strip(s_hits) and a_deleted == s_deleted == 1
    assert [r.id for r in asyn.list_records()] == [r.id for r in sync.list_records()] == ["a", "c"]


# @tg: verifies:: [[openspec:crewai-memory#Vector search within a scope#Filters do not lose hits]]
def test_filters_do_not_lose_hits(storage: TiramemsuStorage) -> None:
    q = [1.0, 0.0, 0.0, 0.0]
    records = []
    for i in range(50):
        pref = i in (7, 23, 41)
        # the three pref records are the farthest from the query
        vector = [0.1, 1.0, 0.0, 0.0] if pref else [1.0, 0.01 * i, 0.0, 0.0]
        records.append(rec(f"r{i:02}", f"memory {i}", categories=["pref"] if pref else ["fact"], embedding=vector))
    storage.save(records)
    plain = storage.search(q, limit=50)
    assert [r.id for r, _ in plain][-3:] == ["r07", "r23", "r41"]
    hits = storage.search(q, categories=["pref"], limit=3)
    assert sorted(r.id for r, _ in hits) == ["r07", "r23", "r41"]
    assert storage.search(q, metadata_filter={"nope": 1}, limit=3) == []


# @tg: verifies:: [[openspec:crewai-memory#Vector search within a scope#Score is the store's similarity]]
def test_score_is_the_store_similarity(db: Database, storage: TiramemsuStorage) -> None:
    storage.save([rec("a", "Lisbon in May"), rec("b", "window seat")])
    q = topic_embed(["lisbon"])[0]
    hits = storage.search(q, limit=2, min_score=0.0)
    store_hits = {h.eid: h.similarity for h in db.now().vector_search(storage.records.model, q).hits}
    for record, score in hits:
        assert score == store_hits[record.metadata["tiramemsu"]["eid"]]
        assert record.metadata["tiramemsu"]["similarity"] == score
    best = hits[0][1]
    assert [r.id for r, _ in storage.search(q, min_score=best)] == ["a"]


# @tg: verifies:: [[openspec:crewai-memory#Update supersedes#Content change keeps the old value]]
def test_content_change_keeps_the_old_value(db: Database, storage: TiramemsuStorage) -> None:
    storage.save([rec("trip", "Lisbon in May", embedding=[1.0, 0.0, 0.0, 0.0])])
    old_eid = db.now().triples(s=record_iri("trip"), p=P_CONTENT)[0].eid
    current = storage.get_record("trip")
    assert current is not None
    storage.update(current.model_copy(update={"content": "Lisbon in June", "embedding": [0.0, 1.0, 0.0, 0.0]}))
    assert storage.get_record("trip").content == "Lisbon in June"  # type: ignore[union-attr]
    history = {st.eid: st for st in db.history().triples(s=record_iri("trip"), p=P_CONTENT)}
    assert history[old_eid].o == "Lisbon in May" and history[old_eid].ret_kind == "supersede"
    new_eid = db.now().triples(s=record_iri("trip"), p=P_CONTENT)[0].eid
    hits = db.history().vector_search(storage.records.model, [0.0, 1.0, 0.0, 0.0]).hits
    assert hits[0].eid == new_eid and hits[0].similarity == pytest.approx(1.0)
    old_hit = db.history().vector_search(storage.records.model, [1.0, 0.0, 0.0, 0.0]).hits[0]
    assert old_hit.eid == old_eid  # the old statement keeps its own vector
    # a content change without a vector leaves the new content unembedded
    storage.update(storage.get_record("trip").model_copy(update={"content": "Lisbon in July"}))  # type: ignore[union-attr]
    july = db.now().triples(s=record_iri("trip"), p=P_CONTENT)[0].eid
    assert storage.unembedded() == [july]


def test_update_unknown_id(storage: TiramemsuStorage) -> None:
    with pytest.raises(KeyError):
        storage.update(rec("ghost", "nothing"))


# @tg: verifies:: [[openspec:crewai-memory#Update supersedes#No change, no transaction]]
def test_no_change_no_transaction(db: Database, storage: TiramemsuStorage) -> None:
    storage.save([rec("a", "Lisbon in May", categories=["pref"], metadata={"k": [1]})])
    before = latest(db)
    same = storage.get_record("a")
    assert same is not None
    storage.update(same)
    storage.save([same])
    assert latest(db) == before


# @tg: verifies:: [[openspec:crewai-memory#Access time is volatile#Touch without history]]
def test_touch_without_history(db: Database, storage: TiramemsuStorage) -> None:
    storage.save([rec("a", "Lisbon in May")])
    fresh = storage.get_record("a")
    assert fresh is not None and fresh.last_accessed == fresh.created_at
    events = len(db.now().events())
    history = len(db.history().triples())
    later = datetime(2026, 12, 20, 8, 0, 0)
    storage.update(fresh.model_copy(update={"last_accessed": later}))
    assert storage.get_record("a").last_accessed == later  # type: ignore[union-attr]
    storage.touch_records(["a"])
    assert storage.get_record("a").last_accessed > later  # type: ignore[union-attr,operator]
    assert len(db.now().events()) == events and len(db.history().triples()) == history
    # an as-of view has no volatile values: it reads the creation time
    assert storage.as_of(tx=latest(db)).get_record("a").last_accessed == fresh.created_at  # type: ignore[union-attr]


@pytest.fixture
def registered() -> Iterator[None]:
    register(dimensions=4)
    yield
    unregister()


# @tg: verifies:: [[openspec:crewai-memory#Storage spec string#String selects the backend]]
def test_string_selects_the_backend(
    registered: None, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.chdir(tmp_path)
    monkeypatch.setenv("CREWAI_STORAGE_DIR", str(tmp_path / "crewai"))
    memory = Memory(storage="tiramemsu:./crew.db", embedder=topic_embed)
    backend = memory._storage
    assert isinstance(backend, TiramemsuStorage)
    memory.remember("Ana likes Lisbon", scope="/t", categories=["pref"], importance=0.5)
    assert (tmp_path / "crew.db").exists() and backend.count() == 1
    other = Memory(storage="lancedb", embedder=topic_embed)
    assert isinstance(other._storage, LanceDBStorage)


def test_past_backend_refuses_writes(db: Database, storage: TiramemsuStorage) -> None:
    storage.save([rec("a", "Lisbon in May")])
    past = storage.as_of(tx=latest(db))
    assert past.read_only and past.count() == 1
    t = latest(db)
    for write in (
        lambda: past.save([rec("b", "x")]),
        lambda: past.update(rec("a", "y")),
        lambda: past.delete(record_ids=["a"]),
        lambda: past.reset(),
        lambda: past.touch_records(["a"]),
    ):
        with pytest.raises(PermissionError):
            write()
    assert latest(db) == t
    assert past.list_records()[0].created_at == datetime(2026, 12, 1, 12, 0, 0)
    assert past.get_record("a").created_at <= datetime.utcnow() + timedelta(days=1)  # type: ignore[union-attr]
