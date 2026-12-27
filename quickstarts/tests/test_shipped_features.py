"""Templates and demos call only what the published Python and Node.js packages
ship and what a template may use: no ELPI (the packages leave it out) and no
leases (no template needs them; the design keeps them for a later template)."""

from __future__ import annotations

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
FORBIDDEN = re.compile(
    r"\b(elpi\w*|store_elpi_program|storeElpiProgram|enforce_elpi|enforceElpi|"
    r"claim_lease|claimLease|release_lease|releaseLease|prune_leases|pruneLeases|leases)\s*\(",
    re.I,
)


def sources(root: Path) -> list[Path]:
    found = []
    for base in (root / "quickstarts", root / "demos"):
        for p in base.rglob("*"):
            if p.suffix in {".py", ".mjs", ".js", ".ts", ".jsonl"} and "tests" not in p.parts and "node_modules" not in p.parts:
                found.append(p)
    return found


def forbidden_calls(paths: list[Path]) -> list[str]:
    hits = []
    for p in paths:
        for n, line in enumerate(p.read_text(encoding="utf-8").splitlines(), 1):
            if FORBIDDEN.search(line) or '"call": "claim_lease"' in line or '"call": "elpi_' in line:
                hits.append(f"{p}:{n}: {line.strip()}")
    return hits


# @tg: verifies:: [[openspec:quickstart-templates#Templates use only shipped features#Lease use waits for the bindings]] {level: unit}
def test_no_template_calls_elpi_or_leases() -> None:
    assert sources(ROOT), "no template sources found"
    assert forbidden_calls(sources(ROOT)) == []


def test_a_template_calling_claim_lease_is_caught(tmp_path: Path) -> None:
    t = tmp_path / "quickstarts" / "teams"
    t.mkdir(parents=True)
    (t / "team.py").write_text("with db.transact() as tx:\n    tx.claim_lease(task, key, holder, ttl_ms=1000)\n")
    (tmp_path / "demos").mkdir()
    assert len(forbidden_calls(sources(tmp_path))) == 1
