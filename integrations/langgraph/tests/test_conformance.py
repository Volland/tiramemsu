"""LangGraph's checkpointer conformance suite (``langgraph-checkpoint-conformance``)
against TiramemsuSaver.  No store conformance suite is published."""

from __future__ import annotations

import os
import tempfile
from collections.abc import AsyncIterator

from langgraph.checkpoint.conformance import checkpointer_test, validate
from tiramemsu import Database

from tiramemsu_langgraph import TiramemsuSaver


@checkpointer_test(name="TiramemsuSaver")
async def tiramemsu_saver() -> AsyncIterator[TiramemsuSaver]:
    d = tempfile.mkdtemp()
    yield TiramemsuSaver(Database(os.path.join(d, "c.tiramemsu"), text_index=True))


async def test_checkpointer_conformance() -> None:
    report = await validate(tiramemsu_saver)
    failed = {
        name: [t for t in r.failures] if hasattr(r, "failures") else r
        for name, r in report.results.items()
        if r.detected and not r.passed
    }
    assert report.passed_all_base(), failed
    assert report.passed_all(), failed
    assert report.conformance_level() == "FULL"
