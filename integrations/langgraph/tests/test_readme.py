"""Every ```python block of the README runs, each in a fresh directory."""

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
    assert len(BLOCKS) >= 6


@pytest.mark.parametrize("index", range(len(BLOCKS)))
def test_readme_block_runs(index: int, tmp_path: Path) -> None:
    cwd = os.getcwd()
    os.chdir(tmp_path)
    out = io.StringIO()
    try:
        with contextlib.redirect_stdout(out):
            exec(compile(BLOCKS[index], f"README block {index}", "exec"), {"__name__": "__readme__"})
    finally:
        os.chdir(cwd)
    # A block that prints states its output in comments: check those lines.
    expected = [
        line for line in re.findall(r"^# (.*)$", BLOCKS[index], re.M)
        if re.match(r"^\d+ (put|delete) ", line)
    ]
    if expected:
        assert out.getvalue().splitlines() == expected
