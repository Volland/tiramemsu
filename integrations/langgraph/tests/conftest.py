from __future__ import annotations

from collections.abc import Sequence
from pathlib import Path

import pytest
from tiramemsu import Database

from tiramemsu_langgraph import TiramemsuSaver, TiramemsuStore

# A 4-dimension embedder by topic: drink, travel, code, pets.  Words of one topic
# share no letters with the queries that test "semantic" hits.
TOPICS = [
    {"tea", "coffee", "drink", "beverage", "beverages", "espresso", "juice"},
    {"flight", "flights", "lisbon", "travel", "trip", "hotel"},
    {"python", "rust", "code", "compiler", "bug"},
    {"cat", "dog", "pet", "pets", "puppy"},
]


def topic_embed(texts: Sequence[str]) -> list[list[float]]:
    out = []
    for text in texts:
        words = {w.strip(".,!?\"'{}:[]").lower() for w in text.split()}
        vec = [float(len(words & topic)) for topic in TOPICS]
        out.append(vec if any(vec) else [0.01, 0.01, 0.01, 0.01])
    return out


@pytest.fixture
def path(tmp_path: Path) -> str:
    return str(tmp_path / "memory.tiramemsu")


@pytest.fixture
def db(path: str) -> Database:
    return Database(path, text_index=True)


@pytest.fixture
def store(db: Database) -> TiramemsuStore:
    return TiramemsuStore(db, author="app", source="chat")


@pytest.fixture
def saver(db: Database) -> TiramemsuSaver:
    return TiramemsuSaver(db, author="app", source="graph")
