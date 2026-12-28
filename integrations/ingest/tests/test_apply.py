"""Dry run by default, explicit atomic apply, stale plans, and review in a fork."""

from __future__ import annotations

from pathlib import Path
from typing import Any

import pytest
from tiramemsu import Database, Iri

from conftest import LABEL, V, VOCAB, ScriptedModel, conversation, fact
from tiramemsu_ingest import StalePlan, UnresolvedItems, ingest


def ingest_one(db: Database, cid: str, text: str, *facts: dict[str, Any]) -> Any:
    return ingest(db, conversation(cid, text), llm=ScriptedModel({cid: list(facts)}), vocabulary=VOCAB)


# @tg: verifies:: [[openspec:memory-ingest#Dry run by default#Nothing committed]]
def test_nothing_committed(db: Database, story: dict[str, Any]) -> None:
    t = db.resolve("now")
    events = len(db.now().events())
    plan = ingest_one(db, "s1", "Ana works at Globex.", fact("Ana", "worksAt", "Globex", "Ana works at Globex"))
    assert db.resolve("now") == t and len(db.now().events()) == events
    assert plan.base_t == t
    assert plan.preview is not None and len(plan.preview.asserted) > 0
    assert db.now().triples(p=LABEL, o="Ana") == []


def _conflicted(db: Database) -> Any:
    ingest_one(db, "s1", "Ana lives in Porto.", fact("Ana", "livesIn", "Porto", "Ana lives in Porto")).apply()
    return ingest_one(db, "s2", "Ana lives in Lisbon. Ana speaks Portuguese.",
                      fact("Ana", "livesIn", "Lisbon", "Ana lives in Lisbon"),
                      fact("Ana", "speaks", "Portuguese", "Ana speaks Portuguese"))


# @tg: verifies:: [[openspec:memory-ingest#Apply is explicit and atomic#Unresolved items block apply]]
def test_unresolved_items_block_apply(db: Database, story: dict[str, Any]) -> None:
    plan = _conflicted(db)
    t = db.resolve("now")
    with pytest.raises(UnresolvedItems) as err:
        plan.apply()
    assert [i.kind for i in err.value.items] == ["conflict"]
    assert db.resolve("now") == t


def test_partial_applies_the_rest(db: Database, story: dict[str, Any]) -> None:
    plan = _conflicted(db)
    report = plan.apply(partial=True)
    assert report is not None
    ana = db.now().triples(p=LABEL, o="Ana")[0].s
    assert [st.o for st in db.now().triples(s=ana, p=Iri(V + "speaks"))] == ["Portuguese"]
    assert len(db.now().triples(s=ana, p=Iri(V + "livesIn"))) == 1


# @tg: verifies:: [[openspec:memory-ingest#Apply is explicit and atomic#Memory changed under the plan]]
def test_memory_changed_under_the_plan(db: Database, story: dict[str, Any]) -> None:
    ingest_one(db, "s1", "Ana works at Globex.", fact("Ana", "worksAt", "Globex", "Ana works at Globex")).apply()
    plan = ingest_one(db, "s2", "Ana works at Globex.", fact("Ana", "worksAt", "Globex", "Ana works at Globex"))
    [item] = plan.by_kind("confirm")
    target = item.target.eid
    with db.transact() as tx:
        tx.retract(target)
    t = db.resolve("now")
    with pytest.raises(StalePlan, match=str(target)) as err:
        plan.apply()
    assert err.value.failures[0]["eid"] == target
    assert db.resolve("now") == t


def test_replan_after_stale_plan_uses_the_record(db: Database, story: dict[str, Any]) -> None:
    ingest_one(db, "s1", "Ana works at Globex.", fact("Ana", "worksAt", "Globex", "Ana works at Globex")).apply()
    model = ScriptedModel({"s2": [fact("Ana", "worksAt", "Globex", "Ana works at Globex")]})
    plan = ingest(db, conversation("s2", "Ana works at Globex."), llm=model, vocabulary=VOCAB)
    [item] = plan.by_kind("confirm")
    with db.transact() as tx:
        tx.retract(item.target.eid)
    with pytest.raises(StalePlan):
        plan.apply()
    calls = len(model.requests)
    again = plan.replan()
    # the known facts changed (the retracted statement is gone), yet the model is not called
    assert len(model.requests) == calls
    assert again.run_id != plan.run_id
    assert [i.kind for i in again.items] == ["assert"]
    assert again.apply() is not None
    ana = db.now().triples(p=LABEL, o="Ana")[0].s
    assert [st.o for st in db.now().triples(s=ana, p=Iri(V + "worksAt"))] == [story["globex"]]


def test_into_fork_creates_fork_dir(db: Database, story: dict[str, Any], tmp_path: Path) -> None:
    plan = ingest_one(db, "s9", "Ana works at Globex.", fact("Ana", "worksAt", "Globex", "Ana works at Globex"))
    fork_dir = tmp_path / "forks" / "ingest"
    preview = plan.apply(into_fork="ingest-s9", fork_dir=fork_dir)
    assert preview["insertedTotal"] > 0
    assert Path(plan.fork_path).parent == fork_dir  # type: ignore[arg-type]


def test_unrelated_change_does_not_stale(db: Database, story: dict[str, Any]) -> None:
    plan = ingest_one(db, "s1", "Ana works at Globex.", fact("Ana", "worksAt", "Globex", "Ana works at Globex"))
    with db.transact() as tx:
        tx.assert_(Iri("urn:example:x"), Iri("urn:example:y"), 1)
    assert plan.apply() is not None


# @tg: verifies:: [[openspec:memory-ingest#Apply into a fork for review#Review before merge]]
def test_review_before_merge(db: Database, story: dict[str, Any], tmp_path: Path) -> None:
    plan = ingest_one(db, "s7", "Ana works at Globex.", fact("Ana", "worksAt", "Globex", "Ana works at Globex"))
    t = db.resolve("now")
    preview = plan.apply(into_fork="ingest-s7", fork_dir=tmp_path)
    [fork] = [f for f in db.forks() if f["label"] == "ingest-s7"]
    # Forking records the fork in the parent; that record is its only new transaction.
    assert db.resolve("now") == t + 1 == fork["recordedIn"]
    assert db.now().triples(p=LABEL, o="Ana") == []
    forked = Database(plan.fork_path)  # type: ignore[arg-type]
    try:
        ana = forked.now().triples(p=LABEL, o="Ana")[0].s
        assert [st.o for st in forked.now().triples(s=ana, p=Iri(V + "worksAt"))] == [story["globex"]]
    finally:
        forked.close()
    assert preview["insertedTotal"] > 0
    assert any(row["p"] == V + "worksAt" for row in preview["inserted"])
    again = ingest_one(db, "s8", "Ana speaks Portuguese.", fact("Ana", "speaks", "Portuguese", "Ana speaks Portuguese"))
    second = again.apply(into_fork="ingest-s7", fork_dir=tmp_path)
    assert second["insertedTotal"] > preview["insertedTotal"]
    assert len([f for f in db.forks() if f["label"] == "ingest-s7"]) == 1
