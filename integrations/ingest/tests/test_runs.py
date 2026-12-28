"""Run records, replay without the model, and observers."""

from __future__ import annotations

import json
import shutil
from pathlib import Path
from typing import Any

import pytest
from tiramemsu import Database

from conftest import VOCAB, ScriptedModel, conversation, fact, seed
from tiramemsu_ingest import MissingResponse, RecordedModel, ingest

FACTS = {"s1": [fact("Ana", "worksAt", "Globex", "Ana works at Globex"),
                fact("Alice", "knows", "Ana", "Alice knows Ana")]}
CONV = conversation("s1", "Ana works at Globex.", "Alice knows Ana.")


# @tg: verifies:: [[openspec:memory-ingest#Runs are recorded for evaluation#Replay reproduces the plan]]
def test_replay_reproduces_the_plan(tmp_path: Path) -> None:
    a_path, b_path = str(tmp_path / "a.tiramemsu"), str(tmp_path / "b.tiramemsu")
    a = Database(a_path)
    seed(a)
    a.close()
    for f in tmp_path.glob("a.tiramemsu*"):
        shutil.copy(f, tmp_path / f.name.replace("a.tiramemsu", "b.tiramemsu", 1))
    a = Database(a_path)
    plan = ingest(a, CONV, llm=ScriptedModel(FACTS), vocabulary=VOCAB)
    record = json.loads(json.dumps(plan.run_record, default=str))
    assert record["model_calls"][0]["hash"] and record["usage"]["output_tokens"] == 10
    assert set(record["timings"]) >= {"extract", "resolve", "plan"}

    model = ScriptedModel(FACTS)
    replay = RecordedModel(record, fallback=model)
    b = Database(b_path)
    again = ingest(b, CONV, llm=replay, vocabulary=VOCAB, run_id=record["run_id"])
    assert again.to_json() == plan.to_json()
    assert model.requests == [] and replay.calls == 1
    with pytest.raises(MissingResponse):
        RecordedModel(record)({"messages": [], "json_schema": {}, "temperature": 0.0})
    a.close()
    b.close()


# @tg: verifies:: [[openspec:memory-ingest#Runs are recorded for evaluation#Observer sees each step]]
def test_observer_sees_each_step(db: Database, story: dict[str, Any]) -> None:
    seen: list[tuple[str, str]] = []
    plan = ingest(db, CONV, llm=ScriptedModel(FACTS), vocabulary=VOCAB,
                  observers=[lambda event, payload: seen.append((event, payload["run_id"]))])
    report = plan.apply()
    assert seen == [(e, plan.run_id) for e in ("extract", "resolve", "plan", "apply")]
    assert plan.run_record["apply"]["t"] == report.t
    assert "apply" in plan.run_record["timings"]
