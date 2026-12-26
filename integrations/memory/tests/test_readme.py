"""Every ```python block of the README runs, each in a fresh directory, and prints what
its ``# → `` comments say (``*`` matches anything)."""

from __future__ import annotations

import contextlib
import io
import os
import re
from pathlib import Path

import pytest

README = Path(__file__).resolve().parent.parent / "README.md"
BLOCKS = re.findall(r"```python\n(.*?)```", README.read_text(encoding="utf-8"), re.S)


def test_readme_has_examples() -> None:
    assert len(BLOCKS) >= 5


@pytest.mark.parametrize("index", range(len(BLOCKS)))
def test_readme_block_runs(index: int, tmp_path: Path) -> None:
    from tiramemsu_memory.crewai import unregister

    cwd = os.getcwd()
    os.chdir(tmp_path)
    out = io.StringIO()
    try:
        with contextlib.redirect_stdout(out):
            exec(compile(BLOCKS[index], f"README block {index}", "exec"), {"__name__": "__readme__"})
    finally:
        os.chdir(cwd)
        unregister()
    expected = re.findall(r"^# → (.*)$", BLOCKS[index], re.M)
    got = [line for line in out.getvalue().splitlines() if line.strip()]
    assert len(got) == len(expected), (got, expected)
    for line, pattern in zip(got, expected):
        assert re.fullmatch(re.escape(pattern).replace(r"\*", ".*"), line), (line, pattern)
