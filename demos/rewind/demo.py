# @tg: implements:: [[openspec:hero-demos#Demo scripts]]
"""Rewind: recall as it was before a correction, vectors included.

A fact and its embedding are stored, the fact is corrected, and the same
question asked of the memory before the correction finds the old fact with its
old vector score, while the memory now finds the new one.
"""

from pathlib import Path

from tiramemsu import Database, Iri

V = "urn:tiramemsu:v:"
MODEL, DIMENSIONS = "urn:example:models:hash64", 64


def embed(text: str) -> list[float]:
    """Feature hashing: each lowercased word adds 1 to one of 64 dimensions (FNV-1a)."""
    vector = [0.0] * DIMENSIONS
    for word in "".join(c if c.isalnum() else " " for c in text.lower()).split():
        h = 0x811C9DC5
        for ch in word:
            h = ((h ^ ord(ch)) * 0x01000193) & 0xFFFFFFFF
        vector[h % DIMENSIONS] += 1.0
    norm = sum(x * x for x in vector) ** 0.5 or 1.0
    return [x / norm for x in vector]


for leftover in Path(".").glob("rewind.db*"):
    leftover.unlink()
db = Database("rewind.db", text_index=True)
ada, office = Iri(V + "ada"), Iri(V + "office")

with db.transact() as tx:
    tx.define_embedding_model(MODEL, DIMENSIONS)
    old = tx.assert_(ada, office, "Ada works from the Lisbon office on the river")
    tx.set_embedding(old, MODEL, embed("Ada works from the Lisbon office on the river"))
first = tx.report.t
[fact] = db.now().triples(s=ada, p=office)
print(f"1 remember: statement {fact.eid} 'Ada works from the Lisbon office on the river', embedded, tx {first}")

with db.transact() as tx:
    new = tx.supersede(fact.eid, o="Ada works from the Porto office by the bridge")
    tx.set_embedding(new, MODEL, embed("Ada works from the Porto office by the bridge"))
new_eid = tx.report.superseded[0]["new"]
print(f"2 correct: statement {fact.eid} superseded by {new_eid} 'Ada works from the Porto office by the bridge', embedded, tx {tx.report.t}")

question = embed("is Ada still at the Lisbon office")
for label, view in [(f"as of tx {first}", db.as_of(tx=first)), ("now", db.now())]:
    [hit] = view.vector_search(MODEL, question, limit=1).hits
    print(f"3 vector recall {label}: statement {hit.eid} '{hit.o}', similarity {hit.similarity:.3f}")
for label, view in [(f"as of tx {first}", db.as_of(tx=first)), ("now", db.now())]:
    hits = view.recall("office", model=MODEL, vector=question, limit=3)
    print(f"4 hybrid recall {label}: statements {[h.eid for h in hits]}")
