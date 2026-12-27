"""scripts/check-template-docs.sh on small fixture trees."""

from __future__ import annotations

import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "check-template-docs.sh"
PROGRAM = "print('setup')\n# region: hello\nprint('hello')\n# endregion\n"


def tree(tmp: Path, readme: str, program: str = PROGRAM) -> Path:
    t = tmp / "quickstarts" / "demo"
    t.mkdir(parents=True)
    (t / "demo.py").write_text(program)
    (t / "README.md").write_text(readme)
    return tmp


def run(root: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(["bash", str(SCRIPT), str(root)], capture_output=True, text=True, timeout=60)


QUOTED = "# Demo\n\n<!-- type -->\n```sh\npython demo.py\n```\n\n<!-- from: quickstarts/demo/demo.py#hello -->\n```python\nprint('hello')\n```\n"


def test_a_readme_that_quotes_its_region_passes(tmp_path: Path) -> None:
    r = run(tree(tmp_path, QUOTED))
    assert r.returncode == 0, r.stderr


# @tg: verifies:: [[openspec:quickstart-templates#Documentation quotes the tested files#Edited template without README]] {level: integration}
def test_an_edited_template_with_a_stale_readme_fails(tmp_path: Path) -> None:
    r = run(tree(tmp_path, QUOTED, PROGRAM.replace("print('hello')", "print('hello, world')")))
    assert r.returncode != 0
    assert "quickstarts/demo/README.md:9: block differs from quickstarts/demo/demo.py#hello" in r.stderr


# @tg: verifies:: [[openspec:quickstart-templates#Documentation quotes the tested files#Unmarked block]] {level: integration}
def test_an_unmarked_block_fails_unless_it_is_typed(tmp_path: Path) -> None:
    unmarked = QUOTED + "\n```python\nprint('hello')\n```\n"
    r = run(tree(tmp_path, unmarked))
    assert r.returncode != 0
    assert "quickstarts/demo/README.md:13: code block with neither" in r.stderr
    typed = QUOTED + "\n<!-- type -->\n```sh\nanything at all\n```\n"
    assert run(tree(tmp_path / "typed", typed)).returncode == 0


def test_site_blocks_compare_as_text(tmp_path: Path) -> None:
    root = tree(tmp_path, QUOTED)
    (root / "site").mkdir()
    page = '<!-- from: quickstarts/demo/demo.py#hello -->\n<pre><code><span class="k">print</span>(&#x27;hello&#x27;)</code></pre>\n'
    (root / "site" / "index.html").write_text(page)
    assert run(root).returncode == 0
    (root / "site" / "index.html").write_text(page.replace("&#x27;hello", "&#x27;bye"))
    r = run(root)
    assert r.returncode != 0 and "site/index.html:2: block differs" in r.stderr


def test_the_repository_docs_pass() -> None:
    r = run(ROOT)
    assert r.returncode == 0, r.stderr
