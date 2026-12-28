"""Shared write and read helpers: the diff of a node's live statements against the
statements it should have, and opening a database with the text index on."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any

from tiramemsu import Database, Iri, Ref, SparqlSelectResult, Statement, TxBuilder, View

from ._names import SYS_AUTHOR, SYS_REASON, SYS_SOURCE
from ._terms import term_key


@dataclass
class NodeDiff:
    """What one write does to one node: statements to assert, to supersede and to
    retract.  Empty when the node already has exactly the statements it should."""

    subject: str
    adds: list[tuple[str, Any]] = field(default_factory=list)
    supersedes: list[tuple[int, Any]] = field(default_factory=list)
    retracts: list[int] = field(default_factory=list)

    def empty(self) -> bool:
        return not (self.adds or self.supersedes or self.retracts)


def node_diff(subject: str, live: list[Statement], desired: dict[str, Any]) -> NodeDiff:
    """Diff the *live* single-valued statements of *subject* against *desired*
    (predicate IRI to term): an unchanged value writes nothing, a changed one is
    superseded, a missing one asserted and an unwanted one retracted."""
    diff = NodeDiff(subject)
    by_p: dict[str, list[Statement]] = {}
    for st in live:
        if isinstance(st.p, Iri):
            by_p.setdefault(st.p.value, []).append(st)
    for p, term in desired.items():
        current = by_p.pop(p, [])
        if not current:
            diff.adds.append((p, term))
            continue
        first, extra = current[0], current[1:]
        diff.retracts.extend(st.eid for st in extra)
        if term_key(first.o) != term_key(term):
            diff.supersedes.append((first.eid, term))
    for rest in by_p.values():
        diff.retracts.extend(st.eid for st in rest)
    return diff


def apply_diff(tx: TxBuilder, diff: NodeDiff, graph: str | None = None) -> list[Ref]:
    """Write *diff* in *tx*; every new statement joins *graph* when one is given
    (a superseded statement loses its memberships, so they are added again).
    Returns the refs of the statements written."""
    written: list[Ref] = []
    s = Iri(diff.subject)
    for eid in diff.retracts:
        tx.retract(eid)
    for eid, term in diff.supersedes:
        written.append(tx.supersede(eid, o=term))
    for p, term in diff.adds:
        written.append(tx.assert_(s, Iri(p), term))
    if graph is not None:
        for ref in written:
            tx.add_to_graph(ref, Iri(graph))
    return written


def write_meta(
    tx: TxBuilder, author: str | None, source: str | None, reason: str | None
) -> None:
    """``sys:author``, ``sys:source`` and ``sys:reason`` of the transaction."""
    if author is not None:
        tx.meta(Iri(SYS_AUTHOR), Iri(author))
    if source is not None:
        tx.meta(Iri(SYS_SOURCE), Iri(source))
    if reason is not None:
        tx.meta(Iri(SYS_REASON), reason)


def open_db(db: Database | str) -> tuple[Database, str | None]:
    """The database and its path when given one; the text index is always on."""
    if isinstance(db, str):
        return Database(db, text_index=True), db
    db.enable_text_index()
    return db, None


def file_id(db: Database) -> str:
    """The identity of the file behind *db*, equal for two handles on one file."""
    return str(db.identity()["uuid"])


def select(view: View, query: str) -> list[dict[str, Any]]:
    """The rows of a SPARQL SELECT on *view*."""
    result = view.sparql(query)
    if not isinstance(result, SparqlSelectResult):
        raise TypeError("expected a SELECT result")
    return list(result)
