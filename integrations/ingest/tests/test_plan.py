"""Entity resolution, planning by rule, conflicts, layers and idempotence."""

from __future__ import annotations

from datetime import datetime, timezone
from typing import Any

import pytest
from tiramemsu import Database, Iri, Stmt, TxId

from conftest import LABEL, SYS, V, VOCAB, ScriptedModel, conversation, fact, stub_embed
from tiramemsu_ingest import Layers, ingest

L = Layers()


def label_node(db: Database, label: str) -> Any:
    with db.transact() as tx:
        n = tx.new_node()
        tx.assert_(n, LABEL, label)
    return db.now().triples(p=LABEL, o=label)[0].s


def ingest_one(db: Database, cid: str, text: str, *facts: dict[str, Any], **kw: Any) -> Any:
    return ingest(db, conversation(cid, text), llm=ScriptedModel({cid: list(facts)}), vocabulary=VOCAB, **kw)


# @tg: verifies:: [[openspec:memory-ingest#Entities are resolved against memory#Existing entity reused]]
def test_existing_entity_reused(db: Database, story: dict[str, Any]) -> None:
    n1 = label_node(db, "Ana Silva")
    plan = ingest_one(db, "s1", "Ana Silva works at Globex.", fact("Ana Silva", "worksAt", "Globex", "Ana Silva works at Globex"))
    [item] = plan.by_kind("assert")
    assert item.subject.node == n1 and item.object.node == story["globex"]
    assert not [op for op in plan.ops if op["op"] == "newNode"]


def test_existing_entity_by_vector(db: Database, story: dict[str, Any]) -> None:
    first = ingest_one(db, "s1", "Bruno Costa lives in Braga.", fact("Bruno Costa", "livesIn", "Braga", "Bruno Costa lives in Braga"), embed=stub_embed)
    first.apply()
    bruno = db.now().triples(p=LABEL, o="Bruno Costa")[0].s
    again = ingest_one(db, "s2", "costa bruno knows Alice.", fact("costa bruno", "knows", "Alice", "costa bruno knows Alice"), embed=stub_embed)
    [item] = again.by_kind("assert")
    assert item.subject.node == bruno and item.subject.score == pytest.approx(1.0)


# @tg: verifies:: [[openspec:memory-ingest#Entities are resolved against memory#Two close matches]]
def test_two_close_matches(db: Database, story: dict[str, Any]) -> None:
    silva = label_node(db, "Ana Silva")
    sousa = label_node(db, "Ana Sousa")
    plan = ingest_one(db, "s1", "Ana lives in Lisbon.", fact("Ana", "livesIn", "Lisbon", "Ana lives in Lisbon"))
    [item] = plan.items
    assert item.kind == "ambiguous" and item.role == "subject"
    assert {m.node for m in item.matches} == {silva, sousa}
    assert all(m.score == pytest.approx(0.5) for m in item.matches)
    assert plan.ops == []
    plan.resolve(item, sousa)
    assert item.kind == "assert" and item.subject.node == sousa
    assert any(op["op"] == "assert" and op["s"] == {"node": sousa.n} for op in plan.ops)


# @tg: verifies:: [[openspec:memory-ingest#Each candidate is planned by rule#New fact]]
def test_new_fact(db: Database, story: dict[str, Any]) -> None:
    ana = label_node(db, "Ana")
    plan = ingest_one(db, "s1", "Ana works at Globex.", fact("Ana", "worksAt", "Globex", "Ana works at Globex"))
    [item] = plan.items
    assert item.kind == "assert"
    worksat = [op for op in plan.ops if op.get("p") == {"iri": V + "worksAt"}]
    assert worksat == [{"op": "assert", "s": {"node": ana.n}, "p": {"iri": V + "worksAt"}, "o": {"node": story["globex"].n},
                        "onExisting": "return", "as": worksat[0]["as"]}]


# @tg: verifies:: [[openspec:memory-ingest#Each candidate is planned by rule#Same fact from a new source]]
def test_same_fact_from_new_source(db: Database, story: dict[str, Any]) -> None:
    ingest_one(db, "s1", "Ana works at Globex.", fact("Ana", "worksAt", "Globex", "Ana works at Globex")).apply()
    live = db.now().triples(p=Iri(V + "worksAt"), o=story["globex"])
    ana_stmt = [st for st in live if st.s != story["alice"]][0]
    plan = ingest_one(db, "s2", "Yes, Ana works at Globex.", fact("Ana", "worksAt", "Globex", "Ana works at Globex", confidence=0.7))
    [item] = plan.items
    assert item.kind == "confirm" and item.target.eid == ana_stmt.eid
    assert [op["op"] for op in plan.ops if op["op"] not in ("meta",)] == ["confirm"]
    assert plan.preview is not None and plan.preview.superseded == [] and plan.preview.retracted == []
    plan.apply()
    assert len(db.now().triples(p=Iri(V + "worksAt"), o=story["globex"])) == len(live)
    tx = db.now().triples(s=Stmt(ana_stmt.eid), p=Iri(SYS + "confirmedBy"))[0].o
    assert [r.o for r in db.now().triples(s=tx, p=Iri(SYS + "source"))] == ["s2"]


# @tg: verifies:: [[openspec:memory-ingest#Each candidate is planned by rule#Inference with premises]]
def test_inference_with_premises(db: Database, story: dict[str, Any]) -> None:
    with db.transact() as tx:
        ana = tx.new_node()
        tx.assert_(ana, LABEL, "Ana")
        e5 = tx.assert_(ana, Iri(V + "worksAt"), story["globex"])
        e9 = tx.assert_(story["globex"], Iri(V + "livesIn"), "Lisbon")
    report_ids = tx.report.results  # type: ignore[union-attr]
    del e5, e9
    eids = [r["eid"] for r in report_ids if isinstance(r, dict) and r.get("new") and "eid" in r]
    ana_n = db.now().triples(p=LABEL, o="Ana")[0].s
    works = db.now().triples(s=ana_n, p=Iri(V + "worksAt"))[0].eid
    globex_in = db.now().triples(s=story["globex"], p=Iri(V + "livesIn"))[0].eid
    assert {works, globex_in} <= set(eids)
    plan = ingest_one(db, "s1", "Ana lives in Lisbon, where Globex is.",
                      fact("Ana", "livesIn", "Lisbon", "Ana lives in Lisbon", premises=[works, globex_in]))
    [item] = [i for i in plan.items if i.kind != "rejected"]
    assert item.kind == "derive"
    [op] = [op for op in plan.ops if op["op"] == "derive"]
    assert op["support"] == [works, globex_in]
    assert "Known facts" in plan.run_record["model_calls"][0]["request"]["messages"][0]["content"]
    assert f"[{works}]" in plan.run_record["model_calls"][0]["request"]["messages"][0]["content"]
    plan.apply()
    with db.transact() as tx:
        tx.retract(works)
    assert db.now().triples(s=ana_n, p=Iri(V + "livesIn")) == []


def _porto(db: Database) -> Any:
    ingest_one(db, "s1", "Ana lives in Porto.", fact("Ana", "livesIn", "Porto", "Ana lives in Porto", confidence=0.8)).apply()
    ana = db.now().triples(p=LABEL, o="Ana")[0].s
    return ana, db.now().triples(s=ana, p=Iri(V + "livesIn"))[0]


# @tg: verifies:: [[openspec:memory-ingest#Conflicts are surfaced#Moved city]]
def test_moved_city(db: Database, story: dict[str, Any]) -> None:
    ana, porto = _porto(db)
    plan = ingest_one(db, "s7", "Ana lives in Lisbon now.", fact("Ana", "livesIn", "Lisbon", "Ana lives in Lisbon"))
    [item] = plan.items
    assert item.kind == "conflict" and item.unresolved
    [shown] = item.conflicting
    assert shown["eid"] == porto.eid and shown["o"] == "Porto" and shown["confidence"] == 0.8
    assert shown["source"].startswith(L.source_base + "s1/") and shown["quote"] == "Ana lives in Porto"
    assert item.candidate.quote == "Ana lives in Lisbon"
    assert not [op for op in plan.ops if op.get("p") == {"iri": V + "livesIn"} or op["op"] == "supersede"]
    assert plan.ops == []


# @tg: verifies:: [[openspec:memory-ingest#Conflicts are surfaced#Caller resolves by supersede]]
def test_caller_resolves_by_supersede(db: Database, story: dict[str, Any]) -> None:
    ana, porto = _porto(db)
    plan = ingest_one(db, "s7", "Ana lives in Lisbon now.", fact("Ana", "livesIn", "Lisbon", "Ana lives in Lisbon"))
    [item] = plan.items
    with pytest.raises(ValueError, match="keep_both is refused"):
        plan.resolve(item, "keep_both")
    june = datetime(2026, 6, 1, tzinfo=timezone.utc)
    plan.resolve(item, "supersede", valid_from=june)
    [op] = [op for op in plan.ops if op["op"] == "supersede"]
    assert op["eid"] == porto.eid and op["patch"]["validFrom"] == int(june.timestamp() * 1000)
    assert op["patch"]["o"] == {"iri": f"{L.entity_base}{plan.run_id}/1"}
    plan.apply()
    [now] = db.now().triples(s=ana, p=Iri(V + "livesIn"))
    assert db.now().triples(s=now.o, p=LABEL)[0].o == "Lisbon" and now.valid_from == int(june.timestamp() * 1000)
    assert [r.o for r in db.now().triples(s=Stmt(now.eid), p=Iri(L.quote))] == ["Ana lives in Lisbon"]
    assert [r.o for r in db.now().triples(s=Stmt(now.eid), p=Iri(L.confidence))] == [0.9]
    history = {(st.o, st.ret_kind) for st in db.history().triples(s=ana, p=Iri(V + "livesIn"))}
    assert (porto.o, "supersede") in history and (now.o, None) in history
    assert db.now().triples(s=porto.o, p=LABEL)[0].o == "Porto"


# @tg: verifies:: [[openspec:memory-ingest#Writes carry source author and confidence#Layers and metadata]]
def test_layers_and_metadata(db: Database, story: dict[str, Any]) -> None:
    plan = ingest_one(db, "s1", "Alice speaks Portuguese.", fact("Alice", "speaks", "Portuguese", "Alice speaks Portuguese", confidence=0.6),
                      author="extractor-1")
    report = plan.apply()
    [st] = db.now().triples(s=story["alice"], p=Iri(V + "speaks"))
    assert [r.o for r in db.now().triples(s=Stmt(st.eid), p=Iri(L.confidence))] == [0.6]
    [src] = db.now().triples(s=Stmt(st.eid), p=Iri(L.source))
    assert src.o == Iri(L.source_base + "s1/m1")
    assert [r.o for r in db.now().triples(s=src.o, p=Iri(L.message_id))] == ["m1"]
    meta = {r.p.value: r.o for r in db.now().triples(s=TxId(report.t))}
    assert meta[SYS + "author"] == "extractor-1"
    assert meta[SYS + "source"] == "s1"
    assert meta[SYS + "reason"] == f"ingest {plan.run_id}"
    assert st.t_add == report.t
    assert db.now().triples(s=Iri(L.confidence), p=Iri(SYS + "subjectType")) != []


# @tg: verifies:: [[openspec:memory-ingest#Writes carry source author and confidence#Conflict review reads them]]
def test_conflict_review_reads_them(db: Database, story: dict[str, Any]) -> None:
    ingest_one(db, "s1", "Bruno works at Acme.", fact("Bruno", "worksAt", "Acme", "Bruno works at Acme", confidence=0.7)).apply()
    plan = ingest_one(db, "s2", "Bruno works at Globex.", fact("Bruno", "worksAt", "Globex", "Bruno works at Globex", confidence=0.9))
    [item] = plan.items
    assert item.kind == "conflict"
    plan.resolve(item, "keep_both")
    plan.apply()
    bruno = db.now().triples(p=LABEL, o="Bruno")[0].s
    [c] = db.now().conflicts(s=bruno, confidence=Iri(L.confidence), source=Iri(L.source))
    seen = {
        v.o.n: (ev.confidence, [s.value for s in ev.source_layer])
        for v in c.values for ev in v.statements
    }
    assert seen == {
        story["acme"].n: (0.7, [L.source_base + "s1/m1"]),
        story["globex"].n: (0.9, [L.source_base + "s2/m1"]),
    }


def test_declared_many_is_not_a_conflict(db: Database, story: dict[str, Any]) -> None:
    ingest_one(db, "s1", "Ana knows Bruno.", fact("Ana", "knows", "Bruno", "Ana knows Bruno")).apply()
    plan = ingest_one(db, "s2", "Ana knows Carla.", fact("Ana", "knows", "Carla", "Ana knows Carla"))
    assert [i.kind for i in plan.items] == ["assert"]


def test_new_nodes_shared_within_a_plan(db: Database, story: dict[str, Any]) -> None:
    plan = ingest_one(db, "s1", "Dora lives in Faro. Dora knows Alice.",
                      fact("Dora", "livesIn", "Faro", "Dora lives in Faro"),
                      fact("dora", "knows", "Alice", "Dora knows Alice"))
    assert [op["op"] for op in plan.ops].count("newNode") == 2
    assert len([op for op in plan.ops if op.get("o") == "Dora"]) == 1
    plan.apply()
    assert len(db.now().triples(p=LABEL, o="Dora")) == 1


def test_skip_and_resolve_all(db: Database, story: dict[str, Any]) -> None:
    _porto(db)
    plan = ingest_one(db, "s7", "Ana lives in Lisbon. Ana speaks Portuguese.",
                      fact("Ana", "livesIn", "Lisbon", "Ana lives in Lisbon"),
                      fact("Ana", "speaks", "Portuguese", "Ana speaks Portuguese"))
    plan.resolve_all(lambda item: "skip" if item.kind == "conflict" else None)
    assert plan.unresolved == []
    assert not [op for op in plan.ops if op["op"] == "supersede"]
    assert [op for op in plan.ops if op.get("p") == {"iri": V + "speaks"}]


# @tg: verifies:: [[openspec:memory-ingest#Re-ingesting a source is idempotent#Same conversation twice]]
def test_same_conversation_twice(db: Database, story: dict[str, Any]) -> None:
    facts = {"s1": [fact("Ana", "worksAt", "Globex", "Ana works at Globex"),
                    fact("Ana", "speaks", "Portuguese", "she speaks Portuguese"),
                    fact("Alice", "knows", "Ana", "Alice knows Ana")]}
    conv = conversation("s1", "Ana works at Globex and she speaks Portuguese.", "Alice knows Ana.")
    first = ingest(db, conv, llm=ScriptedModel(facts), vocabulary=VOCAB)
    assert [i.kind for i in first.items] == ["assert"] * 3
    first.apply()
    t = db.resolve("now")
    second = ingest(db, conv, llm=ScriptedModel(facts), vocabulary=VOCAB)
    assert [i.kind for i in second.items] == ["already_recorded"] * 3
    assert second.ops == [] and second.preview is None
    assert second.apply() is None and db.resolve("now") == t


def test_reingest_after_supersede_plans_nothing(db: Database, story: dict[str, Any]) -> None:
    """A value this source gave stays recorded after a later source superseded it."""
    porto = {"s1": [fact("Ana", "livesIn", "Porto", "Ana lives in Porto")]}
    s1 = conversation("s1", "Ana lives in Porto.")
    ingest(db, s1, llm=ScriptedModel(porto), vocabulary=VOCAB).apply()
    moved = ingest(db, conversation("s2", "Ana lives in Lisbon."), vocabulary=VOCAB,
                   llm=ScriptedModel({"s2": [fact("Ana", "livesIn", "Lisbon", "Ana lives in Lisbon")]}))
    [conflict] = moved.unresolved
    moved.resolve(conflict, "supersede")
    moved.apply()
    t = db.resolve("now")
    again = ingest(db, s1, llm=ScriptedModel(porto), vocabulary=VOCAB)
    assert [i.kind for i in again.items] == ["already_recorded"], again.to_json()
    assert "since superseded" in (again.items[0].reason or "")
    assert again.ops == [] and again.apply() is None and db.resolve("now") == t
    # another source saying Porto is still a conflict with the live Lisbon
    other = ingest(db, conversation("s3", "Ana lives in Porto."), vocabulary=VOCAB,
                   llm=ScriptedModel({"s3": [fact("Ana", "livesIn", "Porto", "Ana lives in Porto")]}))
    assert [i.kind for i in other.items] == ["conflict"]
