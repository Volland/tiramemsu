# @tg: implements:: [[openspec:quickstart-templates#One-line start]]
# @tg: implements:: [[openspec:quickstart-templates#Templates use only shipped features]] {confidence: partial}
# /// script
# requires-python = ">=3.9"
# dependencies = ["tiramemsu==0.17.*"]
# ///
"""Sanctions screening with two clocks and rules stored beside the facts.

The cast and dates of the sanctions long read (article/sanctions-audit/), with
the screening policy written in Datalog instead of ELPI. A payment released on
3 March is clear on what was known then, the designation recorded on 5 March
(valid from 1 March) makes the look-back flag it, and a stored guard refuses the
next payment at commit. Run it with `uv run screening.py`; it writes
`screening.db` in the current directory.
"""
# @tg: implements:: [[openspec:quickstart-templates#Four use-case templates]]

from pathlib import Path
from typing import Any

from tiramemsu import Database, Iri, Stmt, TiramemsuError, TxId, View

V, SYS = "urn:tiramemsu:v:", "urn:tiramemsu:sys:"
author, source, reason = Iri(SYS + "author"), Iri(SYS + "source"), Iri(SYS + "reason")


def v(local: str) -> Iri:
    return Iri(V + local)


def name(term: Any) -> str:
    return term.value.removeprefix(V) if isinstance(term, Iri) else str(term)


for leftover in Path(".").glob("screening.db*"):
    leftover.unlink()
db = Database("screening.db")

# region: owners
# The registry feed: Vale owns 55% of Brightwater, Brightwater 60% of Halcyon,
# Vale exactly 50% of Corvid. A share is a layer on the ownership statement.
with db.transact() as tx:
    tx.meta(author, v("registry-feed"))
    tx.meta(source, "filing-7731")
    for owner, owned, share in [("vale", "brightwater", 55), ("brightwater", "halcyon", 60), ("vale", "corvid", 50)]:
        own = tx.assert_(v(owner), v("owns"), v(owned), valid_from="2025-06-01")
        tx.assert_(own, v("share"), share, valid_from="2025-06-01")
print(f"1 registry feed: three ownership statements with shares, tx {tx.report.t}")
# endregion

# region: rules
# The policy is data: a party is blocked if it is designated, or if a blocked
# party owns more than half of it. The look-back is a warning over history.
SCREENING = """% screening policy v1
blocked(X) :- v:designatedBy(X, _).
blocked(Y) :- v:owns(X, Y) @ E, v:share(E, P), P > 50, blocked(X).
constraint lookback warn :- v:paidTo(Pay, B), blocked(B).
"""
# The guard refuses a payment recorded after we knew its payee was blocked. An
# enforced constraint may not use a recursive relation, so it follows two
# ownership hops; and it looks only forward, so the sanctions feed's own write,
# which turns an earlier payment into a violation, is not refused.
GUARD = """% payment guard v1
listed(X, T) :- v:designatedBy(X, _) @ D, added(D, T).
owned1(Y, T) :- v:owns(X, Y) @ E, v:share(E, P), P > 50, listed(X, T).
owned2(Z, T) :- v:owns(Y, Z) @ E, v:share(E, P), P > 50, owned1(Y, T).
known(B, T) :- listed(B, T).
known(B, T) :- owned1(B, T).
known(B, T) :- owned2(B, T).
constraint sanctions error :-
  v:paidTo(Pay, B) @ E, added(E, TE), known(B, TK),
  tx_instant(TE, ME), tx_instant(TK, MK), ME > MK.
"""
with db.transact() as tx:
    tx.meta(author, v("compliance"))
    tx.meta(reason, "screening policy v1")
    tx.store_program(V + "screening", SCREENING)
    tx.store_program(V + "guard", GUARD)
    tx.enforce(V + "guard")
print(f"2 compliance: screening policy and payment guard stored, guard enforced, tx {tx.report.t}")
# endregion


def screen(view: View, party: str) -> str:
    rows = view.datalog(f"blocked(v:{party})", stored=V + "screening")["rows"]
    return "blocked" if rows else "clear"


def pay(payment: str, payee: str, day: str, next_day: str) -> int:
    with db.transact() as tx:
        tx.meta(author, v("payments"))
        tx.meta(reason, "screened clear")
        tx.assert_(v(payment), v("paidTo"), v(payee), valid_from=day, valid_to=next_day)
    assert tx.report is not None
    return tx.report.t


# region: decision
pay("pay0977", "halcyon", "2026-02-10", "2026-02-11")
march_3 = "2026-03-03T10:00:00Z"
print(f"3 screen halcyon on 3 March: {screen(db.now().valid_at(march_3), 'halcyon')}")
release = pay("pay1042", "halcyon", "2026-03-03", "2026-03-04")
print(f"4 pay1042 to halcyon released, tx {release}")
# endregion

# region: listing
with db.transact() as tx:
    tx.meta(author, v("sanctions-feed"))
    tx.meta(source, "eu-list-2026-041")
    tx.assert_(v("vale"), v("designatedBy"), v("eu-list"), valid_from="2026-03-01")
print(f"5 sanctions feed: vale designated, valid from 1 March, recorded at tx {tx.report.t}")
# endregion

# region: clocks
print(f"6 as of tx {release}, valid on 3 March: halcyon {screen(db.as_of(tx=release).valid_at(march_3), 'halcyon')}")
print(f"7 now, valid on 3 March: halcyon {screen(db.now().valid_at(march_3), 'halcyon')}")
print(f"8 now, valid on 15 February: halcyon {screen(db.now().valid_at('2026-02-15'), 'halcyon')}")
# endregion

# region: lookback
[lookback] = db.check(stored=V + "screening")["violated"]
[found] = lookback["violations"]
print(f"9 look-back: {name(found['bindings']['Pay'])} paid {name(found['bindings']['B'])}"
      f" while it was blocked, evidence {found['eids']}")
for eid in found["eids"]:
    [st] = [t for t in db.history().triples() if t.eid == eid]
    print(f"10 evidence {eid}: {name(st.s) if not isinstance(st.s, Stmt) else f'statement {st.s.eid}'}"
          f" {name(st.p)} {name(st.o)}")
before = len(db.as_of(tx=release).check(stored=V + "screening")["violated"])
print(f"11 the same look-back as of tx {release}: {before} violations")
# endregion

# region: guard
try:
    pay("pay1077", "halcyon", "2026-03-20", "2026-03-21")
except TiramemsuError as refused:
    [why] = refused.violations
    cited = [e for e in why["eids"] if e != why["bindings"]["E"].eid]  # leave out the refused payment
    print(f"12 pay1077 to halcyon refused: {refused.code} by {refused.constraint}, evidence {cited}")
print(f"13 payments recorded: {len(db.now().triples(p=v('paidTo')))}")
ok = pay("pay1078", "supplier", "2026-03-20", "2026-03-21")
print(f"14 pay1078 to an unrelated supplier committed, tx {ok}")
# endregion

# region: record
rule = db.as_of(tx=release).program_info(stored=V + "screening")
who = {name(t.p): name(t.o) for t in db.now().triples(s=TxId(release))}
print(f"15 decision record for tx {release}: {who['urn:tiramemsu:sys:author']}, {who['urn:tiramemsu:sys:reason']!r},"
      f" rule {rule['text'].splitlines()[0]!r} with {rule['rules']} rules")
# endregion
