"""Fixtures: a scripted model, a stub embedder and the time-travel story's store."""

from __future__ import annotations

import math
import re
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable, Iterator, Optional

import pytest
from tiramemsu import Database, Iri

from tiramemsu_ingest import Conversation, Message, ModelRequest, ModelResponse, Predicate, Vocabulary

V = "urn:example:v:"
LABEL = Iri("http://www.w3.org/2000/01/rdf-schema#label")
SYS = "urn:tiramemsu:sys:"


class ScriptedModel:
    """A model whose answers are scripted per source: the facts listed under a source id
    answer every request about that source. Every request is kept."""

    def __init__(self, facts: Optional[dict[str, list[dict[str, Any]]]] = None,
                 answer: Optional[Callable[[ModelRequest], ModelResponse]] = None) -> None:
        self.facts = facts or {}
        self.answer = answer
        self.requests: list[ModelRequest] = []

    def __call__(self, request: ModelRequest) -> ModelResponse:
        self.requests.append(request)
        if self.answer is not None:
            return self.answer(request)
        user = request["messages"][-1]["content"]
        m = re.match(r"(?:Conversation|Document) (\S+?):?(?: |\n)", user)
        key = m.group(1) if m else ""
        return {"json": {"facts": self.facts.get(key, [])}, "usage": {"input_tokens": len(user) // 4, "output_tokens": 10}}


def stub_embed(texts: list[str]) -> list[list[float]]:
    """Eight-dimensional bag of words: the same words give the same vector."""
    out = []
    for t in texts:
        v = [0.0] * 8
        for w in re.findall(r"\w+", t.casefold()):
            v[sum(map(ord, w)) % 8] += 1.0
        n = math.sqrt(sum(x * x for x in v)) or 1.0
        out.append([x / n for x in v])
    return out


def fact(subject: str, predicate: str, obj: Any, quote: str, confidence: float = 0.9, **kw: Any) -> dict[str, Any]:
    return {"subject": subject, "predicate": V + predicate, "object": obj, "confidence": confidence, "quote": quote, **kw}


def conversation(cid: str, *texts: str, when: Optional[datetime] = datetime(2026, 6, 10, 9, 0, tzinfo=timezone.utc)) -> Conversation:
    return Conversation(cid, [Message(f"m{i + 1}", t, speaker="Ana", timestamp=when) for i, t in enumerate(texts)])


VOCAB = Vocabulary(
    [
        Predicate(V + "worksAt", "works at"),
        Predicate(V + "livesIn", "lives in"),
        Predicate(V + "knows", "knows", cardinality="many"),
        Predicate(V + "age", "age", kind="literal"),
        Predicate(V + "speaks", "speaks", kind="literal"),
    ]
)


def seed(db: Database) -> dict[str, Any]:
    """The time-travel story: Alice at Acme from 2020, corrected to end in 2024, then at
    Globex from March 2024; ``livesIn`` is declared cardinality one."""
    with db.transact() as tx:
        tx.assert_(Iri(V + "livesIn"), Iri(SYS + "cardinality"), Iri(SYS + "one"))
        alice = tx.new_node()
        tx.assert_(alice, LABEL, "Alice")
        acme = tx.new_node()
        tx.assert_(acme, LABEL, "Acme")
        globex = tx.new_node()
        tx.assert_(globex, LABEL, "Globex")
        job = tx.assert_(alice, Iri(V + "worksAt"), acme, valid_from=datetime(2020, 1, 1, tzinfo=timezone.utc))
    v = db.now()
    alice_n = v.triples(p=LABEL, o="Alice")[0].s
    acme_n = v.triples(p=LABEL, o="Acme")[0].s
    globex_n = v.triples(p=LABEL, o="Globex")[0].s
    old = v.triples(s=alice_n, p=Iri(V + "worksAt"))[0]
    with db.transact() as tx:
        tx.supersede(old.eid, valid_to=datetime(2024, 3, 1, tzinfo=timezone.utc))
        tx.assert_(alice_n, Iri(V + "worksAt"), globex_n, valid_from=datetime(2024, 3, 1, tzinfo=timezone.utc))
    del job
    return {"alice": alice_n, "acme": acme_n, "globex": globex_n}


@pytest.fixture
def path(tmp_path: Path) -> str:
    return str(tmp_path / "memory.tiramemsu")


@pytest.fixture
def db(path: str) -> Iterator[Database]:
    d = Database(path)
    yield d
    d.close()


@pytest.fixture
def story(db: Database) -> dict[str, Any]:
    return seed(db)
