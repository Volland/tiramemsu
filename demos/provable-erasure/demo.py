# @tg: implements:: [[openspec:hero-demos#Demo scripts]]
"""Provable erasure: forget a person without deleting a row.

Ada's email is sensitive, so it is sealed with Ada's own key when it is
written. Erasing Ada destroys that key: every statement and every point in
history stays, the sealed values read as sys:Erased, Ada's embeddings are gone,
bundles withhold what was sealed, and the file holds no plaintext.
"""

from pathlib import Path

from tiramemsu import Database, Iri

V, SYS = "urn:tiramemsu:v:", "urn:tiramemsu:sys:"
MODEL = "urn:example:models:toy"
ada, email = Iri(V + "ada"), Iri(V + "email")
SECRETS = [b"ada@example.org", b"ada@acme.example"]

for leftover in Path(".").glob("erase.db*"):
    leftover.unlink()
db = Database("erase.db", sealing=True, text_index=True)


def ada_email() -> str:
    [row] = db.now().triples(s=ada, p=email)
    return row.o.value.replace(SYS, "sys:") if isinstance(row.o, Iri) else str(row.o)


with db.transact() as tx:
    tx.assert_(email, Iri(SYS + "sensitive"), True)
    tx.define_embedding_model(MODEL, 2)
    tx.assert_(ada, email, "ada@example.org")
    job = tx.assert_(ada, Iri(V + "worksAt"), Iri(V + "acme"))
    tx.assert_(job, email, "ada@acme.example")
    bio = tx.assert_(ada, Iri(V + "bio"), "climbs in Sintra at weekends")
    tx.set_embedding(bio, MODEL, [1.0, 0.0])
print(f"1 v:email is sensitive; ada's email {ada_email()!r} is sealed with ada's key, tx {tx.report.t}")
job_eid = db.now().triples(s=ada, p=Iri(V + "worksAt"))[0].eid
print(f"2 bundle of ada worksAt acme (statement {job_eid}) withholds sealed statements {db.now().bundle(job_eid)['withheld']}")
print(f"3 vector recall near ada's bio: {len(db.now().vector_search(MODEL, [1.0, 0.0]).hits)} hit")

with db.transact() as tx:
    tx.meta(Iri(SYS + "reason"), "erasure request 2026-114")
    tx.erase_subject(ada)
print(f"4 erase ada, reason 'erasure request 2026-114', tx {tx.report.t}")
print(f"5 ada's email now reads {ada_email()}; statements about ada: {len(db.now().triples(s=ada))}, as before")
print(f"6 ada's key: live {db.seal_key_status(ada)[0]['live']}")
print(f"7 text recall 'ada@example.org': {len(db.now().text_search('ada@example.org', mode='phrase'))} hits")
print(f"8 vector recall near ada's bio: {len(db.now().vector_search(MODEL, [1.0, 0.0]).hits)} hits")
print(f"9 bundle of statement {job_eid} still withholds {db.now().bundle(job_eid)['withheld']}")
found = sum(f.read_bytes().count(s) for f in Path(".").glob("erase.db*") for s in SECRETS)
files = sorted(f.name for f in Path(".").glob("erase.db*"))
print(f"10 byte scan of {', '.join(files)} for both email addresses: {found} matches")
