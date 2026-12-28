"""scripts/check-demo-tapes.sh: tapes parse and name the demo they type."""

from __future__ import annotations

import shutil
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "check-demo-tapes.sh"
pytestmark = pytest.mark.skipif(shutil.which("vhs") is None, reason="vhs is not installed")


def run(root: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(["bash", str(SCRIPT), str(root)], capture_output=True, text=True, timeout=60)


def test_the_repository_tapes_pass() -> None:
    r = run(ROOT)
    assert r.returncode == 0, r.stderr


def test_a_tape_naming_a_missing_file_fails(tmp_path: Path) -> None:
    demo = tmp_path / "demos" / "rewind"
    demo.mkdir(parents=True)
    tape = (ROOT / "demos" / "rewind" / "demo.tape").read_text()
    (demo / "demo.tape").write_text(tape)
    (demo / "demo.py").write_text("print('1 step')\n")
    assert run(tmp_path).returncode == 0
    (demo / "demo.tape").write_text(tape.replace('Type "python demo.py"', 'Type "python rewind.py"'))
    r = run(tmp_path)
    assert r.returncode != 0 and "types python rewind.py, which is not in demos/rewind" in r.stderr
