"""Every template and demo, run against the packages built from this repository.

Python programs run with the interpreter this test runs under, which must have
the workspace `tiramemsu` installed (`maturin develop` in bindings/python); the
inline metadata is ignored. Node.js templates are copied to a fresh directory,
their `@tiramemsu/node` dependency is pointed at bindings/node, and they are
started with `npm install --offline` and `npm start`. Each run happens in a
fresh directory with model credentials removed from the environment and its
stdout is compared with the checked-in `expected.txt`.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
QUICKSTARTS, DEMOS = ROOT / "quickstarts", ROOT / "demos"
NODE_PACKAGE = ROOT / "bindings" / "node"
CREDENTIALS = re.compile(r"(API_KEY|_TOKEN|_SECRET)$|^(OPENAI|ANTHROPIC|COHERE|MISTRAL|GEMINI|GOOGLE)_")
# A sitecustomize that makes any socket fail: the Python side of "runs offline".
NO_SOCKETS = "import socket\ndef _refuse(*a, **k):\n    raise OSError('network access during a template run')\nsocket.socket = _refuse  # type: ignore\nsocket.create_connection = _refuse  # type: ignore\n"

PYTHON = {
    "assistant": QUICKSTARTS / "assistant" / "assistant.py",
    "sanctions-screening": QUICKSTARTS / "sanctions-screening" / "screening.py",
    "demo rewind": DEMOS / "rewind" / "demo.py",
    "demo branch-and-review": DEMOS / "branch-and-review" / "demo.py",
    "demo provable-erasure": DEMOS / "provable-erasure" / "demo.py",
    "demo stale-answer": DEMOS / "stale-answer" / "demo.py",
}
NODE = {
    "assistant (Node.js)": (QUICKSTARTS / "assistant" / "node", QUICKSTARTS / "assistant" / "expected.txt"),
    "research-notes": (QUICKSTARTS / "research-notes", QUICKSTARTS / "research-notes" / "expected.txt"),
}


def clean_env(tmp: Path) -> dict[str, str]:
    """The environment without model credentials, and with sockets refused in Python."""
    env = {k: v for k, v in os.environ.items() if not CREDENTIALS.search(k)}
    guard = tmp / "_guard"
    guard.mkdir(exist_ok=True)
    (guard / "sitecustomize.py").write_text(NO_SOCKETS)
    env["PYTHONPATH"] = os.pathsep.join([str(guard), env.get("PYTHONPATH", "")]).rstrip(os.pathsep)
    return env


def run_python(name: str, program: Path, tmp: Path) -> str:
    work = tmp / "run"
    work.mkdir()
    r = subprocess.run([sys.executable, str(program)], cwd=work, env=clean_env(tmp),
                       capture_output=True, text=True, timeout=120)
    assert r.returncode == 0, f"{name} failed:\n{r.stderr}"
    return r.stdout


def run_node(name: str, template: Path, tmp: Path) -> str:
    npm = shutil.which("npm")
    assert npm, "npm is needed to run the Node.js templates"
    work = tmp / "run"
    shutil.copytree(template, work, ignore=shutil.ignore_patterns("node_modules", "*.db*"))
    pkg = json.loads((work / "package.json").read_text())
    pkg["dependencies"]["@tiramemsu/node"] = f"file:{NODE_PACKAGE}"
    (work / "package.json").write_text(json.dumps(pkg, indent=2))
    env = clean_env(tmp)
    install = subprocess.run([npm, "install", "--offline", "--no-audit", "--no-fund"], cwd=work, env=env,
                             capture_output=True, text=True, timeout=300)
    assert install.returncode == 0, f"{name}: npm install failed:\n{install.stderr}"
    r = subprocess.run([npm, "start", "--silent"], cwd=work, env=env, capture_output=True, text=True, timeout=120)
    assert r.returncode == 0, f"{name} failed:\n{r.stderr}"
    return r.stdout


def assert_transcript(name: str, out: str, expected: Path) -> None:
    want = expected.read_text(encoding="utf-8")
    assert out == want, f"{name}: output differs from {expected.relative_to(ROOT)}\n--- got\n{out}--- want\n{want}"


# @tg: implements:: [[openspec:quickstart-templates#Templates run in CI against workspace packages]]
def check(name: str, tmp: Path) -> str:
    """Runs one template or demo and compares it with its transcript; returns the output."""
    if name in PYTHON:
        out = run_python(name, PYTHON[name], tmp)
        assert_transcript(name, out, PYTHON[name].parent / "expected.txt")
    else:
        template, expected = NODE[name]
        out = run_node(name, template, tmp)
        assert_transcript(name, out, expected)
    return out


# @tg: verifies:: [[openspec:quickstart-templates#Templates run in CI against workspace packages#A binding change breaks a template]] {level: e2e}
@pytest.mark.parametrize("name", [*PYTHON, *NODE])
def test_every_template_and_demo_matches_its_transcript(name: str, tmp_path: Path) -> None:
    check(name, tmp_path)


# @tg: verifies:: [[openspec:quickstart-templates#Four use-case templates#Assistant correction and rewind]] {level: e2e}
def test_assistant_corrects_and_rewinds(tmp_path: Path) -> None:
    out = check("assistant", tmp_path)
    assert "superseded by" in out and "3 now: ada lives in Porto" in out
    assert "4 as of tx 1: ada lives in Lisbon" in out
    assert re.search(r"^6 recall 'Porto': statement \d+ .*\(source: .*, confidence 0\.9\)$", out, re.M)


# @tg: verifies:: [[openspec:quickstart-templates#Four use-case templates#Assistant in both languages]] {level: e2e}
def test_assistant_prints_the_same_in_python_and_node(tmp_path: Path) -> None:
    (tmp_path / "py").mkdir()
    (tmp_path / "js").mkdir()
    assert check("assistant", tmp_path / "py") == check("assistant (Node.js)", tmp_path / "js")


# @tg: verifies:: [[openspec:quickstart-templates#Four use-case templates#Sanctions screening with both clocks]] {level: e2e}
def test_sanctions_screening_uses_both_clocks(tmp_path: Path) -> None:
    out = check("sanctions-screening", tmp_path)
    assert re.search(r"^6 as of tx \d+, valid on 3 March: halcyon clear$", out, re.M)
    assert "7 now, valid on 3 March: halcyon blocked" in out
    assert "9 look-back: pay1042 paid halcyon" in out and "pay0977" not in out.split("9 look-back")[1]
    assert "12 pay1077 to halcyon refused: ConstraintViolated by sanctions" in out
    assert "13 payments recorded: 2" in out  # the refused payment left no statement


# @tg: verifies:: [[openspec:quickstart-templates#Four use-case templates#Research notes cite and go stale]] {level: e2e}
def test_research_notes_cite_and_go_stale(tmp_path: Path) -> None:
    out = check("research-notes", tmp_path)
    assert re.search(r"^2 recall #1: statement \d+ \(\S+, p\. \d+, confidence", out, re.M)
    assert re.search(r"^3 answer: .* cites statements \d+", out, re.M)
    assert "is stale (supportRetracted)" in out
    assert re.search(r"^5 signed bundle of the answer: \d+ statements, valid true$", out, re.M)


# @tg: verifies:: [[openspec:quickstart-templates#Templates run offline without keys#Embeddings are deterministic]] {level: e2e}
def test_research_notes_rank_the_same_twice(tmp_path: Path) -> None:
    (tmp_path / "a").mkdir()
    (tmp_path / "b").mkdir()
    ranking = [[line for line in check("research-notes", tmp_path / d).splitlines() if line.startswith("2 recall")]
               for d in ("a", "b")]
    assert ranking[0] == ranking[1] and len(ranking[0]) == 3


# @tg: verifies:: [[openspec:quickstart-templates#Templates run in CI against workspace packages#Transcript is stable across runs]] {level: e2e}
def test_a_transcript_is_the_same_a_second_later(tmp_path: Path) -> None:
    (tmp_path / "first").mkdir()
    (tmp_path / "second").mkdir()
    first = check("assistant", tmp_path / "first")
    time.sleep(1.1)
    assert check("assistant", tmp_path / "second") == first


# @tg: verifies:: [[openspec:quickstart-templates#Templates run offline without keys#No network during the run]] {level: e2e}
def test_templates_run_without_network_or_keys(tmp_path: Path) -> None:
    # Every run above already happens without credentials and with Python sockets
    # refused; CI runs this whole module in a network namespace on Linux too. Here,
    # a program that opens a socket must fail under the same guard.
    rogue = tmp_path / "rogue.py"
    rogue.write_text("import socket\nsocket.create_connection(('example.org', 443))\n")
    (tmp_path / "run").mkdir()
    r = subprocess.run([sys.executable, str(rogue)], cwd=tmp_path / "run", env=clean_env(tmp_path),
                       capture_output=True, text=True, timeout=60)
    assert r.returncode != 0 and "network access during a template run" in r.stderr
    assert not any(CREDENTIALS.search(k) for k in clean_env(tmp_path))
    (tmp_path / "s").mkdir()
    check("sanctions-screening", tmp_path / "s")


# @tg: verifies:: [[openspec:hero-demos#Demo scripts#Rewind includes vectors]] {level: e2e}
def test_rewind_includes_vectors(tmp_path: Path) -> None:
    out = check("demo rewind", tmp_path)
    then, now = re.findall(r"^3 vector recall .*: statement (\d+) .* similarity ([\d.]+)$", out, re.M)
    assert then[0] != now[0] and then[1] != now[1]


# @tg: verifies:: [[openspec:hero-demos#Demo scripts#Branch and review]] {level: e2e}
def test_branch_and_review(tmp_path: Path) -> None:
    out = check("demo branch-and-review", tmp_path)
    assert "4 preview: clean False" in out and "5 merge request" in out
    assert "applied True" in out and "release date 2027-02-01" in out
    assert out.splitlines()[-1] == "8 history: 2027-01-22 from tx 6, live"


# @tg: verifies:: [[openspec:hero-demos#Demo scripts#Provable erasure]] {level: e2e}
def test_provable_erasure(tmp_path: Path) -> None:
    out = check("demo provable-erasure", tmp_path)
    assert "now reads sys:Erased" in out and "8 vector recall near ada's bio: 0 hits" in out
    assert out.rstrip().endswith(": 0 matches")


# @tg: verifies:: [[openspec:hero-demos#Demo scripts#Stale answer]] {level: e2e}
def test_stale_answer(tmp_path: Path) -> None:
    out = check("demo stale-answer", tmp_path)
    assert "is stale (supportRetracted)" in out and "5 refresh: ['250']" in out


def test_every_demo_runs_in_under_ten_seconds(tmp_path: Path) -> None:
    for name in [n for n in PYTHON if n.startswith("demo ")]:
        (tmp_path / name).mkdir()
        start = time.monotonic()
        check(name, tmp_path / name)
        assert time.monotonic() - start < 10, name


# @tg: verifies:: [[openspec:hero-demos#Poisoned-memory demo waits for taint trace#Listed, not shipped]] {level: unit}
def test_poisoned_memory_is_listed_not_shipped() -> None:
    assert not (DEMOS / "poisoned-memory").exists()
    readme = (DEMOS / "README.md").read_text(encoding="utf-8")
    planned = readme.split("Planned:")[1]
    assert "poisoned-memory" in planned and "taint-trace" in planned


def test_readmes_list_every_template_and_demo() -> None:
    index = (QUICKSTARTS / "README.md").read_text(encoding="utf-8")
    for d in QUICKSTARTS.iterdir():
        if d.is_dir() and d.name != "tests":
            assert f"[{d.name}]({d.name}/)" in index, d.name
    demos = (DEMOS / "README.md").read_text(encoding="utf-8")
    for d in DEMOS.iterdir():
        if d.is_dir():
            assert f"[{d.name}]({d.name}/)" in demos, d.name
