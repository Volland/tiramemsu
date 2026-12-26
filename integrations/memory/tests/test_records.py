from __future__ import annotations

from datetime import datetime, timezone

import pytest
from tiramemsu import Database, Iri

from tiramemsu_memory import DimensionError, Record, RecordStore, norm_scope, record_iri, scope_graph
from tiramemsu_memory.records import (
    EVIDENCE_KEY,
    P_CATEGORY,
    P_CONTENT,
    SYS_AUTHOR,
        in_scope,
    scope_of_graph,
)

from .conftest import latest, topic_embed


def ana(**kw: object) -> Record:
    fields: dict = dict(
        id="r1",
        content="Ana prefers window seats",
        scope="/travel",
        categories=["pref", "seat"],
        importance=0.7,
        metadata={"trip": "lisbon", "tags": ["a"]},
        created_at=datetime(2026, 12, 26, 9, 30, 0, 125000, tzinfo=timezone.utc),
        source="s1",
    )
    fields.update(kw)
    return Record(**fields)  # type: ignore[arg-type]


def retractions(db: Database, node: Iri) -> set:
    """``(t, reason, author)`` of every transaction that retracted a statement of *node*."""
    rows = db.history().sparql(
        f"""SELECT ?tr ?why ?who WHERE {{ <{node.value}> ?p ?o ~ ?r . ?r tm:txRetracted ?tr .
          OPTIONAL {{ ?tr sys:reason ?why }} OPTIONAL {{ ?tr sys:author ?who }} }}"""
    )
    return {(row["tr"].n, str(row.get("why")), str(row.get("who"))) for row in rows}


def test_names_and_scopes() -> None:
    assert norm_scope("a//b/") == "/a/b"
    assert norm_scope(None) == "/"
    assert scope_of_graph(scope_graph("/team/a b")) == "/team/a b"
    assert scope_graph("/team/a b").value.endswith("/team/a%20b")
    assert record_iri("x/y").value.endswith("record:x%2Fy")
    assert in_scope("/project/alpha", "/project") and not in_scope("/projects", "/project")


# @tg: verifies:: [[openspec:framework-memory#Records are nodes with statements#Round trip]]
def test_round_trip(store: RecordStore) -> None:
    store.save([ana()])
    rec = store.get("r1")
    assert rec is not None
    assert rec.content == "Ana prefers window seats"
    assert rec.scope == "/travel"
    assert rec.categories == ["pref", "seat"]
    assert rec.importance == 0.7
    assert rec.metadata == {"trip": "lisbon", "tags": ["a"]}
    assert rec.source == "s1" and rec.private is False
    assert rec.created_at == datetime(2026, 12, 26, 9, 30, 0, 125000, tzinfo=timezone.utc)


def test_metadata_types_round_trip(store: RecordStore) -> None:
    meta = {"n": 3, "x": 1.5, "flag": True, "none": None, "obj": {"k": [1, 2]}, "when": datetime(2026, 1, 2, tzinfo=timezone.utc)}
    store.save([ana(metadata=meta)])
    rec = store.get("r1")
    assert rec is not None and rec.metadata == meta


# @tg: verifies:: [[openspec:framework-memory#Records are nodes with statements#One statement per field]]
def test_one_statement_per_field(db: Database, store: RecordStore) -> None:
    store.save([ana()])
    rows = db.now().sparql(
        """PREFIX m: <urn:tiramemsu:memory:>
        SELECT ?content ?cat ?trip WHERE {
          <urn:tiramemsu:memory:record:r1> m:content ?content ; m:category ?cat ; <urn:tiramemsu:memory:meta/trip> ?trip }"""
    )
    got = sorted((str(r["content"]), str(r["cat"]), str(r["trip"])) for r in rows)
    assert got == [
        ("Ana prefers window seats", "pref", "lisbon"),
        ("Ana prefers window seats", "seat", "lisbon"),
    ]
    assert len(db.now().triples(s=record_iri("r1"), p=P_CATEGORY)) == 2
    # every statement of the record is a member of the scope graph
    members = set(db.now().graph_members(scope_graph("/travel")))
    assert {st.eid for st in db.now().triples(s=record_iri("r1"))} <= members


# @tg: verifies:: [[openspec:framework-memory#Scopes are named graphs#Prefix covers sub-scopes]]
def test_prefix_covers_sub_scopes(store: RecordStore) -> None:
    v = topic_embed(["lisbon"])[0]
    store.save(
        [
            ana(id="a", scope="/project", embedding=v),
            ana(id="b", scope="/project/alpha", embedding=v),
            ana(id="c", scope="/projects", embedding=v),
        ]
    )
    assert sorted(r.id for r in store.records("/project")) == ["a", "b"]
    assert len(store.records("/project")) == 2
    assert sorted(r.id for r, _ in store.search(v, scope_prefix="/project")) == ["a", "b"]
    assert len(store.records()) == 3


def test_scope_change_moves_memberships(db: Database, store: RecordStore) -> None:
    store.save([ana()])
    assert store.update(ana(scope="/archive"))
    live = {st.eid for st in db.now().triples(s=record_iri("r1"))}
    assert live <= set(db.now().graph_members(scope_graph("/archive")))
    assert scope_graph("/travel") not in db.now().graphs()
    assert store.records("/travel") == []


# @tg: verifies:: [[openspec:framework-memory#Deletes are retractions with a reason#Forgotten record stays in history]]
def test_forgotten_record_stays_in_history(db: Database, store: RecordStore) -> None:
    store.save([ana()])
    before = latest(db)
    assert store.delete(["r1"], "delete record_ids=['r1']") == 1
    t = latest(db)
    assert store.get("r1") is None
    past = store.as_of(tx=before).get("r1")
    assert past is not None and past.content == "Ana prefers window seats"
    gone = db.history().triples(s=record_iri("r1"), p=P_CONTENT)
    assert gone and gone[0].t_ret == t
    assert retractions(db, record_iri("r1")) == {(t, "delete record_ids=['r1']", "app")}
    assert store.delete(["r1"], "again") == 0 and latest(db) == t


# @tg: verifies:: [[openspec:framework-memory#Deletes are retractions with a reason#Reset of a scope]]
def test_reset_of_a_scope(db: Database, store: RecordStore) -> None:
    store.save([ana(id="a"), ana(id="b", scope="/travel/2027"), ana(id="c", scope="/work")])
    ids = [r.id for r in store.records("/travel")]
    store.delete(ids, "reset /travel")
    t = latest(db)
    assert retractions(db, record_iri("a")) == {(t, "reset /travel", "app")}
    assert retractions(db, record_iri("c")) == set()
    assert [r.id for r in store.records()] == ["c"]
    retracted = {st.s for st in db.history().triples(p=P_CONTENT) if st.t_ret == t}
    assert retracted == {record_iri("a"), record_iri("b")}


# @tg: verifies:: [[openspec:framework-memory#Embeddings are supplied by the caller#No vector, no embedding]]
def test_no_vector_no_embedding(store: RecordStore) -> None:
    store.save([ana(id="with", embedding=topic_embed(["seat"])[0]), ana(id="without")])
    hits = store.search(topic_embed(["seat"])[0])
    assert [r.id for r, _ in hits] == ["with"]
    without = store.get("without")
    assert without is not None and store.unembedded() == [without.eid]


def test_no_model_yet(db: Database) -> None:
    store = RecordStore(db)
    store.save([ana()])
    assert store.search([1.0, 0.0]) == []
    rec = store.get("r1")
    assert rec is not None and store.unembedded() == [rec.eid]


# @tg: verifies:: [[openspec:framework-memory#Embeddings are supplied by the caller#Wrong dimension]]
def test_wrong_dimension(db: Database) -> None:
    store = RecordStore(db, dimensions=3072)
    before = latest(db)
    with pytest.raises(DimensionError) as err:
        store.save([ana(embedding=[0.1] * 1536)])
    assert (err.value.expected, err.value.got) == (3072, 1536)
    assert latest(db) == before
    assert db.now().triples(s=record_iri("r1")) == []


# @tg: verifies:: [[openspec:framework-memory#Results carry evidence#Evidence on a hit]]
def test_evidence_on_a_hit(db: Database, store: RecordStore) -> None:
    store.save([ana(embedding=topic_embed(["seat"])[0])])
    added = latest(db)
    rec = store.get("r1")
    assert rec is not None and rec.eid is not None
    with db.transact() as tx:
        tx.meta(SYS_AUTHOR, "bob")
        tx.confirm(rec.eid)
    [(hit, ev)] = store.search(topic_embed(["seat"])[0])
    same = db.now().vector_search(store.model, topic_embed(["seat"])[0]).hits[0]
    assert ev.eid == rec.eid and ev.similarity == same.similarity == ev.score
    assert (ev.confirmations, ev.authors, ev.t_add) == (1, 2, added)
    assert ev.confidence is None
    assert ev.as_dict()["tAdd"] == added


def test_evidence_key_refused(store: RecordStore) -> None:
    with pytest.raises(ValueError):
        store.save([ana(metadata={EVIDENCE_KEY: {}})])


# @tg: verifies:: [[openspec:framework-memory#Past views are read-only#Read the past, refuse writes]]
def test_read_the_past_refuse_writes(db: Database, store: RecordStore) -> None:
    store.save([ana(content="Lisbon in May", embedding=topic_embed(["lisbon"])[0])])
    store.tag("before-trip")
    assert store.update(ana(content="Lisbon in June", embedding=topic_embed(["lisbon june"])[0]))
    past = store.as_of(tag="before-trip")
    [(rec, _)] = past.search(topic_embed(["lisbon"])[0])
    assert rec.content == "Lisbon in May"
    t = latest(db)
    for write in (
        lambda: past.save([ana(id="new")]),
        lambda: past.update(ana()),
        lambda: past.delete(["r1"], "x"),
        lambda: past.touch(["r1"], datetime.now(timezone.utc)),
        lambda: past.tag("x"),
    ):
        with pytest.raises(PermissionError):
            write()
    assert latest(db) == t
    now = store.get("r1")
    assert now is not None and now.content == "Lisbon in June"


def test_update_unknown_id(store: RecordStore, db: Database) -> None:
    before = latest(db)
    with pytest.raises(KeyError):
        store.update(ana(id="nope"))
    assert latest(db) == before


def test_layers_and_confidence(db: Database, store: RecordStore) -> None:
    store.save([ana(confidence=0.9, layers={"session": "s7", "role": "user"})])
    rec = store.get("r1", layers=True)
    assert rec is not None and rec.confidence == 0.9 and rec.layers == {"session": "s7", "role": "user"}
    store.delete(["r1"], "delete")
    # the layers went with the content statement
    assert all(st.t_ret is not None for st in db.history().triples(s=Iri("urn:tiramemsu:memory:record:r1")))


def test_a_thousand_scopes(store: RecordStore) -> None:
    """A prefix over 1 000 sub-scopes passes 1 000 graphs to one exact search."""
    import time

    store.save(
        [
            Record(id=f"r{i}", content=f"note {i}", scope=f"/users/u{i}", embedding=[1.0, i / 1000, 0.0, 0.0])
            for i in range(1000)
        ]
    )
    start = time.perf_counter()
    hits = store.search([1.0, 0.0, 0.0, 0.0], scope_prefix="/users", limit=5)
    elapsed = time.perf_counter() - start
    assert [r.id for r, _ in hits] == ["r0", "r1", "r2", "r3", "r4"]
    assert [r.id for r, _ in store.search([1.0, 0.0, 0.0, 0.0], scope_prefix="/users/u7", limit=5)] == ["r7"]
    assert elapsed < 5.0, elapsed
    print(f"search over 1000 scope graphs: {elapsed * 1000:.1f} ms")
