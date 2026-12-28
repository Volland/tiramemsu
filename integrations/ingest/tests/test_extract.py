"""Sources, extraction and validation."""

from __future__ import annotations

import socket
from datetime import datetime, timezone
from typing import Any

import pytest
from tiramemsu import Database, Iri, TiramemsuError

from conftest import V, VOCAB, ScriptedModel, conversation, fact, stub_embed
from tiramemsu_ingest import Conversation, Document, Message, Predicate, Vocabulary, chunks, ingest, resolve_time


def test_smoke_seeded_store(db: Database, story: dict[str, Any]) -> None:
    rows = db.now().triples(s=story["alice"], p=Iri(V + "worksAt"))
    assert sorted((r.o.n, r.valid_to is None) for r in rows) == [(story["acme"].n, False), (story["globex"].n, True)]
    assert len(db.history().triples(s=story["alice"], p=Iri(V + "worksAt"))) == 3


def test_conversation_chunks_by_message_count() -> None:
    conv = Conversation("c", [Message(f"m{i}", f"text {i}") for i in range(45)])
    parts = chunks([conv], max_messages=20)
    assert [len(c.messages) for c in parts] == [20, 20, 5]
    assert [c.index for c in parts] == [0, 1, 2]


def test_document_chunks_break_at_paragraphs() -> None:
    text = ("a" * 60 + "\n\n") * 5
    parts = chunks([Document("doc:1", text)], max_chars=100)
    assert all(len(c.text) <= 100 for c in parts)
    paragraphs = [p for c in parts for p in c.text.split("\n\n") if p.strip()]
    assert paragraphs == ["a" * 60] * 5


def test_vocabulary_reads_cardinality_from_schema(db: Database, story: dict[str, Any]) -> None:
    vocab = VOCAB.with_schema(db.now())
    assert vocab.find(V + "livesIn").cardinality == "one"  # type: ignore[union-attr]
    assert vocab.find("Works At").cardinality is None  # type: ignore[union-attr]
    assert vocab.find(V + "knows").cardinality == "many"  # type: ignore[union-attr]


def test_reserved_predicate_refused_in_vocabulary() -> None:
    with pytest.raises(ValueError, match="reserved"):
        Predicate("urn:tiramemsu:sys:author", "author")


@pytest.mark.parametrize(
    "expr,start,end",
    [
        ("since last March", datetime(2026, 3, 1), None),
        ("yesterday", datetime(2026, 6, 9), datetime(2026, 6, 10)),
        ("last month", datetime(2026, 5, 1), datetime(2026, 6, 1)),
        ("in June", datetime(2026, 6, 1), datetime(2026, 7, 1)),
        ("until 2025", None, datetime(2025, 1, 1)),
        ("two years ago", datetime(2024, 1, 1), datetime(2025, 1, 1)),
        ("since September 2023", datetime(2023, 9, 1), None),
        ("last week", datetime(2026, 6, 1), datetime(2026, 6, 8)),
    ],
)
def test_time_expressions(expr: str, start: Any, end: Any) -> None:
    got = resolve_time(expr, datetime(2026, 6, 10, 9, tzinfo=timezone.utc))
    assert got is not None
    utc = lambda t: None if t is None else t.replace(tzinfo=timezone.utc)  # noqa: E731
    assert (got.start, got.end) == (utc(start), utc(end))


def test_time_expression_not_understood() -> None:
    assert resolve_time("when the moon was full", datetime(2026, 6, 10)) is None


# @tg: verifies:: [[openspec:memory-ingest#The caller supplies the model#Scripted model, no network]]
def test_scripted_model_no_network(db: Database, story: dict[str, Any]) -> None:
    with pytest.raises(Exception):
        socket.socket(socket.AF_INET, socket.SOCK_STREAM).connect(("example.com", 80))
    conv = Conversation(
        "s1",
        [Message(f"m{i}", f"Ana mentioned item {i}.", timestamp=datetime(2026, 6, 10)) for i in range(25)]
        + [Message("m99", "Ana works at Globex.", timestamp=datetime(2026, 6, 10))],
    )
    model = ScriptedModel({"s1": [fact("Ana", "worksAt", "Globex", "Ana works at Globex")]})
    plan = ingest(db, conv, llm=model, vocabulary=VOCAB, max_messages=20)
    assert len(model.requests) == 2
    assert len(plan.run_record["model_calls"]) == 2
    assert [c["request"] for c in plan.run_record["model_calls"]] == model.requests
    assert plan.by_kind("assert")


# @tg: verifies:: [[openspec:memory-ingest#The caller supplies the model#No embedding callable]]
def test_no_embedding_callable(db: Database, story: dict[str, Any]) -> None:
    model = ScriptedModel({"s1": [fact("Bruno", "livesIn", "Braga", "Bruno lives in Braga")]})
    plan = ingest(db, conversation("s1", "Bruno lives in Braga."), llm=model, vocabulary=VOCAB)
    assert plan.resolver.embed is None
    assert not [op for op in plan.ops if op["op"] in ("setEmbedding", "defineEmbeddingModel")]
    plan.apply()
    with pytest.raises(TiramemsuError, match="not a defined embedding model"):
        db.now().vector_search("urn:tiramemsu:ingest:embedding:labels", [1.0] * 8)

    with_embed = ingest(db, conversation("s2", "Carla lives in Coimbra."),
                        llm=ScriptedModel({"s2": [fact("Carla", "livesIn", "Coimbra", "Carla lives in Coimbra")]}),
                        vocabulary=VOCAB, embed=stub_embed)
    assert [op["op"] for op in with_embed.ops].count("setEmbedding") == 2


# @tg: verifies:: [[openspec:memory-ingest#Candidate facts are validated#Unknown predicate]]
def test_unknown_predicate(db: Database, story: dict[str, Any]) -> None:
    model = ScriptedModel({"s1": [
        {"subject": "Ana", "predicate": "v:favouriteColour", "object": "green", "confidence": 0.8, "quote": "Ana loves green"},
    ]})
    plan = ingest(db, conversation("s1", "Ana loves green."), llm=model, vocabulary=VOCAB)
    [item] = plan.items
    assert item.kind == "rejected" and item.reason == "predicate not in vocabulary"
    assert plan.ops == [] and plan.preview is None


# @tg: verifies:: [[openspec:memory-ingest#Candidate facts are validated#Quote not in source]]
def test_quote_not_in_source(db: Database, story: dict[str, Any]) -> None:
    model = ScriptedModel({"s1": [fact("Ana", "worksAt", "Globex", "Ana joined Globex in 2019")]})
    plan = ingest(db, conversation("s1", "Ana works at Globex."), llm=model, vocabulary=VOCAB)
    assert [(i.kind, i.reason) for i in plan.items] == [("rejected", "evidence not found")]
    assert plan.ops == []


def test_other_checks_reject(db: Database, story: dict[str, Any]) -> None:
    model = ScriptedModel({"s1": [
        fact("Ana", "worksAt", "Globex", "Ana works at Globex", confidence=1.5),
        {"subject": "Ana", "predicate": "urn:tiramemsu:sys:author", "object": "x", "confidence": 1, "quote": "Ana works at Globex"},
        fact("Ana", "worksAt", "urn:tiramemsu:sys:Erased", "Ana works at Globex"),
        fact("", "worksAt", "Globex", "Ana works at Globex"),
        fact("Ana", "worksAt", "Globex", "Ana works at Globex", premises=[99999]),
        "not a fact",
    ]})
    plan = ingest(db, conversation("s1", "Ana works at Globex."), llm=model, vocabulary=VOCAB)
    assert [i.reason for i in plan.items] == [
        "confidence out of range", "reserved namespace", "reserved namespace",
        "missing subject", "premise not live", "not an object",
    ]
    bad = ingest(db, conversation("s2", "x"), llm=ScriptedModel(answer=lambda r: {"text": "no json here"}), vocabulary=VOCAB)
    assert bad.items[0].kind == "rejected" and bad.items[0].reason.startswith("malformed model response")


# @tg: verifies:: [[openspec:memory-ingest#Relative time is resolved against the source#Since last March]]
def test_since_last_march(db: Database, story: dict[str, Any]) -> None:
    model = ScriptedModel({"s1": [fact("Ana", "worksAt", "Globex", "Ana has worked at Globex since last March",
                                       time_expression="since last March", valid_from="2025-03-01")]})
    conv = conversation("s1", "Ana has worked at Globex since last March.",
                        when=datetime(2026, 6, 10, 12, tzinfo=timezone.utc))
    plan = ingest(db, conv, llm=model, vocabulary=VOCAB)
    [item] = [i for i in plan.items if i.kind == "assert"]
    shown = item.as_dict()["candidate"]
    assert shown["timeExpression"] == "since last March"
    assert shown["validFrom"] == "2026-03-01T00:00:00Z" and shown["validTo"] is None
    [op] = [op for op in plan.ops if op["op"] == "assert" and op["p"] == {"iri": V + "worksAt"}]
    assert op["validFrom"] == int(datetime(2026, 3, 1, tzinfo=timezone.utc).timestamp() * 1000)
    assert "validTo" not in op


def test_relative_time_without_timestamp(db: Database, story: dict[str, Any]) -> None:
    model = ScriptedModel({"s1": [fact("Ana", "worksAt", "Globex", "Ana works at Globex since last March",
                                       time_expression="since last March")]})
    plan = ingest(db, conversation("s1", "Ana works at Globex since last March.", when=None), llm=model, vocabulary=VOCAB)
    [item] = plan.by_kind("assert")
    assert item.candidate is not None
    assert item.candidate.valid_from is None and item.candidate.valid_to is None
    assert item.candidate.time_note == "no source timestamp"
