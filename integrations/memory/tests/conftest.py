from __future__ import annotations

import os
from pathlib import Path
from typing import Iterator, List

import pytest
from tiramemsu import Database

from tiramemsu_memory import RecordStore

# No test may reach a model provider.
os.environ.pop("OPENAI_API_KEY", None)
os.environ.setdefault("CREWAI_DISABLE_TELEMETRY", "true")
os.environ.setdefault("OTEL_SDK_DISABLED", "true")

TOPICS = ("lisbon", "seat", "food", "budget")


def topic_embed(texts: List[str]) -> List[List[float]]:
    """A 4-dimension stand-in embedder: one axis per topic word, plus a small bias."""
    out = []
    for t in texts:
        low = t.lower()
        v = [1.0 if w in low else 0.0 for w in TOPICS]
        out.append([x + 0.05 for x in v])
    return out


@pytest.fixture
def path(tmp_path: Path) -> str:
    return str(tmp_path / "memory.tiramemsu")


@pytest.fixture
def db(path: str) -> Iterator[Database]:
    yield Database(path, text_index=True)


@pytest.fixture
def store(db: Database) -> RecordStore:
    return RecordStore(db, dimensions=4, author="app")


def latest(db: Database) -> int:
    return db.resolve("now")
