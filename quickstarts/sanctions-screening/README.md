# Sanctions screening: two clocks and rules beside the facts

<!-- type -->
```sh
uv run https://raw.githubusercontent.com/Volland/tiramemsu/v0.17.0/quickstarts/sanctions-screening/screening.py
```

The story of the long read [What did the system know, and when?](../../article/sanctions-audit/sanctions-audit.md), runnable from the Python package. A payment released on 3 March is clear on what was known then; the designation recorded on 5 March, valid from 1 March, makes the look-back flag it; a stored guard refuses the next payment at commit and leaves no trace. It writes `screening.db` in the current directory, with no network and no key.

Features: valid time and transaction time, as-of and valid-at views, transaction metadata (`sys:author`, `sys:source`, `sys:reason`), stored Datalog programs, `check` for the look-back, an enforced `error` constraint for the guard.

## How it maps to the article

| Article section | Here |
|---|---|
| The cast | the registry feed's ownership statements, shares as layers |
| The rule is data | `SCREENING`, stored with `store_program`; the article writes it in ELPI |
| 3 March: the decision | screen, then release pay1042 with its author and reason |
| 5 March: the list arrives, two clocks | the same question on three views |
| The look-back | the `lookback` warning, checked over the current view and as of the release |
| The guard | `GUARD`, enforced at commit |
| The audit pack (decision record) | the program text as of the release and the release transaction's metadata |

Left out, because they need ELPI, which the Python and Node.js packages do not include: what-if goals with `=>`, rule properties with `pi`, debugging a false positive with an ELPI trace, and the policy change replayed against both rule versions. Run those with the Rust test `crates/tiramemsu/tests/elpi_sanctions.rs`.

Two differences from the article's ELPI guard. An enforced Datalog constraint may not read a recursive relation, so `GUARD` follows ownership two hops deep. And it compares when facts were recorded (`added`, `tx_instant`): it refuses a payment recorded after its payee was known to be blocked, so the sanctions feed's own write, which turns pay1042 into a violation, still commits.

## The owners

<!-- from: quickstarts/sanctions-screening/screening.py#owners -->
```python
# The registry feed: Vale owns 55% of Brightwater, Brightwater 60% of Halcyon,
# Vale exactly 50% of Corvid. A share is a layer on the ownership statement.
with db.transact() as tx:
    tx.meta(author, v("registry-feed"))
    tx.meta(source, "filing-7731")
    for owner, owned, share in [("vale", "brightwater", 55), ("brightwater", "halcyon", 60), ("vale", "corvid", 50)]:
        own = tx.assert_(v(owner), v("owns"), v(owned), valid_from="2025-06-01")
        tx.assert_(own, v("share"), share, valid_from="2025-06-01")
print(f"1 registry feed: three ownership statements with shares, tx {tx.report.t}")
```

## The rules

<!-- from: quickstarts/sanctions-screening/screening.py#rules -->
```python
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
```

## The decision and the listing

<!-- from: quickstarts/sanctions-screening/screening.py#decision -->
```python
pay("pay0977", "halcyon", "2026-02-10", "2026-02-11")
march_3 = "2026-03-03T10:00:00Z"
print(f"3 screen halcyon on 3 March: {screen(db.now().valid_at(march_3), 'halcyon')}")
release = pay("pay1042", "halcyon", "2026-03-03", "2026-03-04")
print(f"4 pay1042 to halcyon released, tx {release}")
```

<!-- from: quickstarts/sanctions-screening/screening.py#listing -->
```python
with db.transact() as tx:
    tx.meta(author, v("sanctions-feed"))
    tx.meta(source, "eu-list-2026-041")
    tx.assert_(v("vale"), v("designatedBy"), v("eu-list"), valid_from="2026-03-01")
print(f"5 sanctions feed: vale designated, valid from 1 March, recorded at tx {tx.report.t}")
```

## Two clocks, three answers

<!-- from: quickstarts/sanctions-screening/screening.py#clocks -->
```python
print(f"6 as of tx {release}, valid on 3 March: halcyon {screen(db.as_of(tx=release).valid_at(march_3), 'halcyon')}")
print(f"7 now, valid on 3 March: halcyon {screen(db.now().valid_at(march_3), 'halcyon')}")
print(f"8 now, valid on 15 February: halcyon {screen(db.now().valid_at('2026-02-15'), 'halcyon')}")
```

## The look-back

<!-- from: quickstarts/sanctions-screening/screening.py#lookback -->
```python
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
```

## The guard

<!-- from: quickstarts/sanctions-screening/screening.py#guard -->
```python
try:
    pay("pay1077", "halcyon", "2026-03-20", "2026-03-21")
except TiramemsuError as refused:
    [why] = refused.violations
    cited = [e for e in why["eids"] if e != why["bindings"]["E"].eid]  # leave out the refused payment
    print(f"12 pay1077 to halcyon refused: {refused.code} by {refused.constraint}, evidence {cited}")
print(f"13 payments recorded: {len(db.now().triples(p=v('paidTo')))}")
ok = pay("pay1078", "supplier", "2026-03-20", "2026-03-21")
print(f"14 pay1078 to an unrelated supplier committed, tx {ok}")
```

## The decision record

<!-- from: quickstarts/sanctions-screening/screening.py#record -->
```python
rule = db.as_of(tx=release).program_info(stored=V + "screening")
who = {name(t.p): name(t.o) for t in db.now().triples(s=TxId(release))}
print(f"15 decision record for tx {release}: {who['urn:tiramemsu:sys:author']}, {who['urn:tiramemsu:sys:reason']!r},"
      f" rule {rule['text'].splitlines()[0]!r} with {rule['rules']} rules")
```

## What it prints

<!-- from: quickstarts/sanctions-screening/expected.txt -->
```text
1 registry feed: three ownership statements with shares, tx 1
2 compliance: screening policy and payment guard stored, guard enforced, tx 2
3 screen halcyon on 3 March: clear
4 pay1042 to halcyon released, tx 4
5 sanctions feed: vale designated, valid from 1 March, recorded at tx 5
6 as of tx 4, valid on 3 March: halcyon clear
7 now, valid on 3 March: halcyon blocked
8 now, valid on 15 February: halcyon clear
9 look-back: pay1042 paid halcyon while it was blocked, evidence [3, 4, 5, 6, 19, 22]
10 evidence 3: vale owns brightwater
10 evidence 4: statement 3 share 55
10 evidence 5: brightwater owns halcyon
10 evidence 6: statement 5 share 60
10 evidence 19: pay1042 paidTo halcyon
10 evidence 22: vale designatedBy eu-list
11 the same look-back as of tx 4: 0 violations
12 pay1077 to halcyon refused: ConstraintViolated by sanctions, evidence [3, 4, 5, 6, 22]
13 payments recorded: 2
14 pay1078 to an unrelated supplier committed, tx 6
15 decision record for tx 4: payments, 'screened clear', rule '% screening policy v1' with 2 rules
```

Line 13 counts the payments after the refusal: the refused payment left no statement.
