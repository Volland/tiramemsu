# @tg: implements:: [[openspec:hero-demos#Demo scripts]]
"""Branch and review: a sub-agent works in a fork, a reviewer merges, and undoes.

The team memory and a planner agent's fork both change the release date. The
merge-back preview reports the conflict and a digest, the planner files a merge
request, the reviewer approves the digest of the resolution they chose, the
merge applies, and undoing it restores the team's earlier date. Every step stays
in history.
"""

from pathlib import Path

from tiramemsu import Database, Iri

V, SYS = "urn:tiramemsu:v:", "urn:tiramemsu:sys:"
release, date = Iri(V + "release"), Iri(V + "date")

for leftover in [*Path(".").glob("team.db*"), *Path(".").glob("planner.db*")]:
    leftover.unlink()
team = Database("team.db")


def dates(db: Database) -> str:
    return ", ".join(sorted(str(t.o) for t in db.now().triples(s=release, p=date)))


with team.transact() as tx:
    tx.assert_(date, Iri(SYS + "cardinality"), Iri(SYS + "one"))
    tx.assert_(release, date, "2027-01-15")
print(f"1 team memory: release date {dates(team)}, one value at a time, tx {tx.report.t}")

fork = team.fork("planner.db", label="planner")
planner = Database("planner.db")
with planner.transact() as tx:
    tx.supersede(2, o="2027-02-01")
print(f"2 planner fork at tx {fork['forkT']}: moves the date to {dates(planner)}")
with team.transact() as tx:
    tx.supersede(2, o="2027-01-22")
print(f"3 team meanwhile: moves the date to {dates(team)}")

preview = team.preview_merge_back("planner.db")
open_conflicts = [c["kind"] for c in preview["conflicts"] if not c["resolved"]]
print(f"4 preview: clean {preview['clean']}, unresolved conflicts {open_conflicts} on release date,"
      f" digest {len(preview['digest'])} hex digits, nothing written")
request = team.request_merge_back("planner.db", note="the vendor slipped two weeks")
print(f"5 merge request from {request['label']}: {request['note']!r}, reasons {[r['kind'] for r in request['reviewReasons']]}")

review = team.preview_merge_back("planner.db", on_conflict="prefer_child")
merged = team.merge_back("planner.db", on_conflict="prefer_child", expect=review["digest"])
print(f"6 reviewer approves the planner's date with that preview's digest: applied {merged['applied']},"
      f" tx {merged['mergeT']}, release date {dates(team)}")

undone = team.undo_merge_back(fork["uuid"], merged["mergeT"])
print(f"7 undo the merge: {undone['retractedTotal']} retracted, {undone['restoredTotal']} restored, tx {undone['undoT']},"
      f" release date {dates(team)}")
for row in team.history().triples(s=release, p=date):
    state = "live" if row.t_ret is None else f"until tx {row.t_ret} ({row.ret_kind})"
    print(f"8 history: {row.o} from tx {row.t_add}, {state}")
