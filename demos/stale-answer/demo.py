# @tg: implements:: [[openspec:hero-demos#Demo scripts]]
"""Stale answer: a saved answer flags itself when its evidence changes.

An answer is saved with the statements it rests on. When one of them is
superseded, the next check reports the answer stale and names the event, and a
refresh gives the new answer.
"""

from pathlib import Path

from tiramemsu import Database, Iri

V = "urn:tiramemsu:v:"
for leftover in Path(".").glob("answers.db*"):
    leftover.unlink()
db = Database("answers.db")

with db.transact() as tx:
    tx.assert_(Iri(V + "api"), Iri(V + "rateLimit"), 100)
    tx.assert_(Iri(V + "api"), Iri(V + "region"), "eu-west")
print(f"1 remember: api rateLimit 100 (statement 1), api region eu-west (statement 2), tx {tx.report.t}")

QUERY = "PREFIX v: <urn:tiramemsu:v:> SELECT ?limit WHERE { v:api v:rateLimit ?limit }"
saved = db.save_answer("rate-limit", QUERY)
print(f"2 save answer 'rate-limit': {[str(r['limit']) for r in saved.result]}, rests on statements {saved.dependencies}, {saved.status}")

with db.transact() as tx:
    tx.supersede(1, o=250)
print(f"3 correct: rateLimit 100 -> 250, statement 1 superseded by {tx.report.superseded[0]['new']}, tx {tx.report.t}")

for inv in db.check_saved_answers():
    event = inv.event or {}
    print(f"4 check: '{inv.name}' is {inv.status} ({inv.cause}) at tx {inv.t}, event {event.get('kind')} of statement {event.get('eid')}")
refreshed = db.refresh_answer("rate-limit")
print(f"5 refresh: {[str(r['limit']) for r in refreshed.result]}, rests on statements {refreshed.dependencies}, {refreshed.status}")
print(f"6 check again: {len(db.check_saved_answers())} new invalidations")
