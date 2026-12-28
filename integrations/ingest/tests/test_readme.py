"""The README's examples run, and its model wrappers type-check."""

from __future__ import annotations

import io
import os
import re
from contextlib import redirect_stdout
from pathlib import Path

import pytest

README = Path(__file__).resolve().parent.parent / "README.md"
BLOCKS = re.findall(r"```python\n(.*?)```", README.read_text(encoding="utf-8"), re.S)
RUNNABLE = [b for b in BLOCKS if not b.startswith("# wrapper:")]
WRAPPERS = [b for b in BLOCKS if b.startswith("# wrapper:")]


def test_readme_examples_run_in_order(tmp_path: Path) -> None:
    assert len(RUNNABLE) >= 5
    namespace: dict[str, object] = {"__name__": "__readme__"}
    cwd = os.getcwd()
    os.chdir(tmp_path)
    try:
        for i, block in enumerate(RUNNABLE):
            out = io.StringIO()
            with redirect_stdout(out):
                exec(compile(block, f"README block {i}", "exec"), namespace)
            expected = re.findall(r"^# → (.*)$", block, re.M)
            lines = out.getvalue().splitlines()
            assert len(lines) == len(expected), (i, lines, expected)
            for line, pattern in zip(lines, expected):
                assert re.fullmatch(re.escape(pattern).replace(r"\*", ".*"), line), (i, line, pattern)
    finally:
        os.chdir(cwd)


@pytest.mark.parametrize("block", WRAPPERS, ids=[b.split("\n", 1)[0][11:] for b in WRAPPERS])
def test_wrapper_type_checks(block: str, tmp_path: Path) -> None:
    from mypy import api

    src = tmp_path / "wrapper.py"
    src.write_text(block)
    out, err, status = api.run([str(src), "--strict", "--ignore-missing-imports", "--no-incremental",
                                "--cache-dir", str(tmp_path / ".mypy_cache")])
    assert status == 0, out + err


def test_four_wrappers() -> None:
    assert sorted(b.split("\n", 1)[0][11:] for b in WRAPPERS) == ["anthropic", "litellm", "ollama", "openai"]
