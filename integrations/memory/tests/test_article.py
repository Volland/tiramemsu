"""The Python in the site article runs and prints what its ``# → `` comments say."""

from __future__ import annotations

import contextlib
import html
import io
import os
import re
from pathlib import Path

import pytest

ARTICLE = Path(__file__).resolve().parents[3] / "site" / "articles" / "framework-memory.html"
BLOCKS = (
    [html.unescape(b) for b in re.findall(r'<pre><code class="language-python">(.*?)</code></pre>', ARTICLE.read_text(encoding="utf-8"), re.S)]
    if ARTICLE.exists()
    else []
)


@pytest.mark.skipif(not ARTICLE.exists(), reason="outside the repository")
def test_article_has_examples() -> None:
    assert len(BLOCKS) == 2


@pytest.mark.parametrize("index", range(len(BLOCKS)))
def test_article_block_runs(index: int, tmp_path: Path) -> None:
    cwd = os.getcwd()
    os.chdir(tmp_path)
    out = io.StringIO()
    try:
        with contextlib.redirect_stdout(out):
            exec(compile(BLOCKS[index], f"article block {index}", "exec"), {"__name__": "__article__"})
    finally:
        os.chdir(cwd)
    expected = re.findall(r"^# → (.*)$", BLOCKS[index], re.M)
    got = [line for line in out.getvalue().splitlines() if line.strip()]
    assert len(got) == len(expected), (got, expected)
    for line, pattern in zip(got, expected):
        assert re.fullmatch(re.escape(pattern).replace(r"\*", ".*"), line), (line, pattern)
