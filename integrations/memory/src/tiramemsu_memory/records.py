"""The record encoding every framework adapter in this package shares.

A record is the node ``urn:tiramemsu:memory:record:<id>`` with one statement per field
under the vocabulary ``urn:tiramemsu:memory:``; every statement of a record is a member
of the named graph of its scope, ``urn:tiramemsu:memory:scope:<path>``. Removing memory
is a retraction in a transaction that records ``sys:reason`` and ``sys:author``; a change
is a supersede. Vectors come from the caller; this module never calls a model.
"""

from __future__ import annotations

import json
from dataclasses import dataclass, field, replace
from datetime import date, datetime, timezone
from typing import Any, Callable, Dict, Iterable, List, Mapping, Optional, Sequence, Tuple
from urllib.parse import quote, unquote

from tiramemsu import Database, Iri, Literal, Stmt, TiramemsuError, TxBuilder

BASE = "urn:tiramemsu:memory:"
RECORD = BASE + "record:"
SCOPE = BASE + "scope:"
META = BASE + "meta/"
LAYER = BASE + "layer/"

P_CONTENT = Iri(BASE + "content")
P_SCOPE = Iri(BASE + "scope")
P_CATEGORY = Iri(BASE + "category")
P_IMPORTANCE = Iri(BASE + "importance")
P_SOURCE = Iri(BASE + "source")
P_PRIVATE = Iri(BASE + "private")
P_CREATED = Iri(BASE + "createdAt")
K_LAST_ACCESSED = Iri(BASE + "lastAccessed")

SYS_AUTHOR = Iri("urn:tiramemsu:sys:author")
SYS_REASON = Iri("urn:tiramemsu:sys:reason")
SYS_IN_GRAPH = Iri("urn:tiramemsu:sys:inGraph")
V_CONFIDENCE = Iri("urn:tiramemsu:v:confidence")
RDF_JSON = "http://www.w3.org/1999/02/22-rdf-syntax-ns#JSON"
XSD = "http://www.w3.org/2001/XMLSchema#"

DEFAULT_MODEL = BASE + "embedding:default"
EVIDENCE_KEY = "tiramemsu"
"""The metadata key under which search results carry the store's evidence; refused on save."""

_SINGLE = (P_CONTENT, P_SCOPE, P_IMPORTANCE, P_SOURCE, P_PRIVATE, P_CREATED)


def enc(label: str) -> str:
    """Percent-encode every byte outside ``A-Z a-z 0-9 . _ ~ -``."""
    return quote(label, safe="")


def dec(label: str) -> str:
    return unquote(label)


# ----------------------------------------------------------------------- names


def record_iri(record_id: str) -> Iri:
    return Iri(RECORD + enc(record_id))


def record_id_of(node: Any) -> Optional[str]:
    value = node.value if isinstance(node, Iri) else None
    if value is None or not value.startswith(RECORD):
        return None
    return dec(value[len(RECORD) :])


def norm_scope(scope: Optional[str]) -> str:
    """``"a//b/"`` → ``"/a/b"``; empty or ``None`` → ``"/"``."""
    parts = [p for p in (scope or "").split("/") if p]
    return "/" + "/".join(parts)


# @tg: implements:: [[openspec:framework-memory#Scopes are named graphs]]
def scope_graph(scope: str) -> Iri:
    parts = [p for p in norm_scope(scope).split("/") if p]
    return Iri(SCOPE + "/" + "/".join(enc(p) for p in parts))


def scope_of_graph(graph: Any) -> Optional[str]:
    value = graph.value if isinstance(graph, Iri) else None
    if value is None or not value.startswith(SCOPE):
        return None
    return "/" + "/".join(dec(p) for p in value[len(SCOPE) :].split("/") if p)


def in_scope(path: str, prefix: Optional[str]) -> bool:
    """Whether *path* equals *prefix* or lies below it: ``/project`` covers
    ``/project/alpha`` and not ``/projects``."""
    if prefix is None:
        return True
    p = norm_scope(prefix)
    return p == "/" or path == p or path.startswith(p + "/")


# ---------------------------------------------------------------------- values


def to_term(value: Any) -> Any:
    """Strings, numbers, booleans and dates are literals of their own type; anything
    else is one ``rdf:JSON`` literal."""
    if isinstance(value, (str, bool, int, float, datetime, date)):
        return value
    return Literal(json.dumps(value, sort_keys=True, separators=(",", ":")), RDF_JSON)


def from_term(term: Any) -> Any:
    if isinstance(term, Literal):
        dt = term.datatype
        if dt == RDF_JSON:
            return json.loads(term.lex)
        if dt in (XSD + "double", XSD + "float", XSD + "decimal"):
            return float(term.lex)
        if dt in (XSD + "integer", XSD + "long", XSD + "int", XSD + "short"):
            return int(term.lex)
        if dt == XSD + "boolean":
            return term.lex in ("true", "1")
        return term.lex
    return term


def _key(value: Any) -> Tuple[str, str]:
    """Compare by type and value: ``1``, ``1.0`` and ``True`` differ."""
    if isinstance(value, datetime):
        return ("datetime", utc(value).isoformat(timespec="milliseconds"))
    if isinstance(value, (bool, int, float, str, date)):
        return (type(value).__name__, repr(value))
    return ("json", json.dumps(value, sort_keys=True, separators=(",", ":")))


def utc(value: datetime) -> datetime:
    """A naive time is taken as UTC (the store reads it back that way)."""
    return value.replace(tzinfo=timezone.utc) if value.tzinfo is None else value.astimezone(timezone.utc)


def ms_to_datetime(ms: int) -> datetime:
    return datetime.fromtimestamp(ms / 1000, tz=timezone.utc)


# --------------------------------------------------------------------- records


@dataclass
class Record:
    """A framework memory record, independent of the framework.

    ``confidence`` and ``layers`` are layers on the content statement, written when the
    record is created; ``last_accessed`` is a volatile value of the record node.
    Times are kept to the millisecond and read back in UTC."""

    id: str
    content: str
    scope: str = "/"
    categories: List[str] = field(default_factory=list)
    metadata: Dict[str, Any] = field(default_factory=dict)
    importance: Optional[float] = None
    created_at: Optional[datetime] = None
    source: Optional[str] = None
    private: bool = False
    embedding: Optional[List[float]] = None
    confidence: Optional[float] = None
    layers: Dict[str, Any] = field(default_factory=dict)
    last_accessed: Optional[datetime] = None
    eid: Optional[int] = None
    """The content statement's eid, when read from the store."""


# @tg: implements:: [[openspec:framework-memory#Results carry evidence]]
@dataclass(frozen=True)
class Evidence:
    """The store's evidence for one hit, as the store reported it. ``score`` is what the
    store ranked by: the similarity for a vector search, the fused score for a recall."""

    eid: int
    score: float
    similarity: Optional[float]
    lexical: Optional[float]
    confidence: Optional[float]
    confirmations: int
    authors: int
    t_add: int
    added_at: int

    def as_dict(self) -> Dict[str, Any]:
        return {
            "eid": self.eid,
            "score": self.score,
            "similarity": self.similarity,
            "lexical": self.lexical,
            "confidence": self.confidence,
            "confirmations": self.confirmations,
            "authors": self.authors,
            "tAdd": self.t_add,
            "addedAt": self.added_at,
        }


class DimensionError(ValueError):
    """A vector's length differs from the embedding model's dimensions."""

    def __init__(self, expected: int, got: int) -> None:
        self.expected = expected
        self.got = got
        super().__init__(f"the embedding has {got} components, the model has {expected} dimensions")


def _undefined_model(error: TiramemsuError) -> bool:
    return "not a defined embedding model" in str(error)


def open_db(db: "Database | str") -> Database:
    return Database(db, text_index=True) if isinstance(db, str) else db


# @tg: implements:: [[openspec:framework-memory#Records are nodes with statements]]
def _fields(record: Record) -> List[Tuple[Iri, Any]]:
    out: List[Tuple[Iri, Any]] = [
        (P_CONTENT, record.content),
        (P_SCOPE, norm_scope(record.scope)),
        (P_PRIVATE, bool(record.private)),
    ]
    out += [(P_CATEGORY, c) for c in record.categories]
    if record.importance is not None:
        out.append((P_IMPORTANCE, float(record.importance)))
    if record.source is not None:
        out.append((P_SOURCE, record.source))
    if record.created_at is not None:
        out.append((P_CREATED, record.created_at))
    out += [(Iri(META + enc(k)), to_term(v)) for k, v in record.metadata.items()]
    return out


# ----------------------------------------------------------------------- store


@dataclass
class _Plan:
    ops: Callable[[TxBuilder], None]
    statements: bool
    """Whether the plan writes statements (else only volatile values)."""
    vector: bool
    """Whether the plan stores a vector."""


class RecordStore:
    """Records over one tiramemsu file, or over an as-of view of it (read-only).

    *model* names the embedding model (an IRI) and *dimensions* its size; without
    *dimensions* the first vector written sets it. *author* goes on every transaction
    as ``sys:author``; *reason_prefix* starts every ``sys:reason``."""

    def __init__(
        self,
        db: "Database | str",
        *,
        model: str = DEFAULT_MODEL,
        dimensions: Optional[int] = None,
        author: Optional[str] = None,
        reason_prefix: str = "",
    ) -> None:
        self.db = open_db(db)
        self.model = model
        self.dimensions = dimensions
        self.author = author
        self.reason_prefix = reason_prefix
        self._as_of: Optional[Dict[str, Any]] = None

    # ------------------------------------------------------------------ views

    @property
    def read_only(self) -> bool:
        return self._as_of is not None

    # @tg: implements:: [[openspec:framework-memory#Past views are read-only]]
    def as_of(self, *, tx: Optional[int] = None, tag: Optional[str] = None) -> "RecordStore":
        """A read-only copy over the as-of view at transaction *tx* or tag *tag*."""
        if (tx is None) == (tag is None):
            raise ValueError("give exactly one of tx and tag")
        copy = RecordStore(
            self.db,
            model=self.model,
            dimensions=self.dimensions,
            author=self.author,
            reason_prefix=self.reason_prefix,
        )
        copy._as_of = {"tx": tx} if tx is not None else {"tag": tag}
        return copy

    def view(self) -> Any:
        return self.db.as_of(**self._as_of) if self._as_of is not None else self.db.now()

    def check_writable(self) -> None:
        if self._as_of is not None:
            raise PermissionError(f"this memory reads the past ({self._as_of}); it refuses writes")

    # ------------------------------------------------------------------ reads

    def _decode(self, view: Any, node: Iri, *, layers: bool = False) -> Optional[Record]:
        sts = view.triples(s=node)
        content = [s for s in sts if s.p == P_CONTENT]
        if not content:
            return None
        rid = record_id_of(node)
        assert rid is not None
        rec = Record(id=rid, content=str(content[0].o), eid=content[0].eid)
        for st in sorted(sts, key=lambda s: s.eid):
            p = st.p.value
            value = from_term(st.o)
            if st.p == P_SCOPE:
                rec.scope = str(value)
            elif st.p == P_CATEGORY:
                rec.categories.append(str(value))
            elif st.p == P_IMPORTANCE:
                rec.importance = float(value)
            elif st.p == P_SOURCE:
                rec.source = str(value)
            elif st.p == P_PRIVATE:
                rec.private = bool(value)
            elif st.p == P_CREATED:
                rec.created_at = value if isinstance(value, datetime) else None
            elif p.startswith(META):
                rec.metadata[dec(p[len(META) :])] = value
        if layers:
            for st in view.triples(s=Stmt(content[0].eid)):
                if st.p == V_CONFIDENCE:
                    rec.confidence = float(from_term(st.o))
                elif st.p.value.startswith(LAYER):
                    rec.layers[dec(st.p.value[len(LAYER) :])] = from_term(st.o)
        if self._as_of is None:
            seen = view.values(node, K_LAST_ACCESSED)
            if seen:
                rec.last_accessed = ms_to_datetime(int(from_term(seen[0])))
        return rec

    def get(self, record_id: str, *, layers: bool = False) -> Optional[Record]:
        return self._decode(self.view(), record_iri(record_id), layers=layers)

    def records(self, scope_prefix: Optional[str] = None) -> List[Record]:
        """The live records in the scope prefix, newest first by creation time, then id."""
        view = self.view()
        out = []
        for st in view.triples(p=P_SCOPE):
            if in_scope(str(st.o), scope_prefix):
                rec = self._decode(view, st.s)
                if rec is not None:
                    out.append(rec)
        floor = datetime.min.replace(tzinfo=timezone.utc)
        out.sort(key=lambda r: r.id)
        out.sort(key=lambda r: utc(r.created_at) if r.created_at else floor, reverse=True)
        return out

    def scopes(self) -> List[str]:
        """Every scope path that holds a live record."""
        return sorted({str(st.o) for st in self.view().triples(p=P_SCOPE)})

    def _graphs(self, view: Any, scope_prefix: Optional[str]) -> Optional[List[Iri]]:
        if scope_prefix is None or norm_scope(scope_prefix) == "/":
            return None
        out = []
        for g in view.graphs():
            path = scope_of_graph(g)
            if path is not None and in_scope(path, scope_prefix):
                out.append(g)
        return out

    def search(
        self,
        vector: Sequence[float],
        *,
        scope_prefix: Optional[str] = None,
        limit: int = 10,
        min_score: float = 0.0,
        accept: Optional[Callable[[Record], bool]] = None,
    ) -> List[Tuple[Record, Evidence]]:
        """Exact vector search over content statements in the scope's graphs. Filters
        that are not store filters (*accept*) over-fetch: the request grows until
        *limit* records pass or every candidate was seen, so the result equals a
        filtered exact search."""
        if not vector or limit <= 0:
            return []
        view = self.view()
        graphs = self._graphs(view, scope_prefix)
        if graphs == []:
            return []
        k = limit * 4
        cache: Dict[int, Optional[Record]] = {}
        while True:
            try:
                result = view.vector_search(
                    self.model, list(vector), limit=k, graphs=graphs, predicates=[P_CONTENT]
                )
            except TiramemsuError as e:
                if _undefined_model(e):
                    return []
                raise
            out: List[Tuple[Record, Evidence]] = []
            below = False
            for h in result.hits:
                if h.similarity < min_score:
                    below = True
                    break
                if h.eid not in cache:
                    cache[h.eid] = self._decode(view, h.s)
                rec = cache[h.eid]
                if rec is None or (accept is not None and not accept(rec)):
                    continue
                ev = h.evidence
                out.append(
                    (
                        rec,
                        Evidence(
                            eid=h.eid,
                            score=h.similarity,
                            similarity=h.similarity,
                            lexical=None,
                            confidence=ev.confidence,
                            confirmations=ev.confirmations,
                            authors=ev.authors,
                            t_add=ev.t_add,
                            added_at=ev.added_at,
                        ),
                    )
                )
                if len(out) == limit:
                    return out
            if below or len(result.hits) < k:
                return out
            k *= 2

    def recall(
        self,
        text: Optional[str],
        vector: Optional[Sequence[float]] = None,
        *,
        scope_prefix: Optional[str] = None,
        limit: int = 5,
    ) -> List[Tuple[Record, Evidence]]:
        """One hybrid recall (any word of *text*, and *vector* when given) over content
        statements in the scope's graphs, in the store's fused order."""
        view = self.view()
        graphs = self._graphs(view, scope_prefix)
        if graphs == [] or (not text and not vector):
            return []
        try:
            hits = view.recall(
                text or None,
                model=self.model if vector else None,
                vector=list(vector) if vector else None,
                mode="any",
                limit=limit,
                graphs=graphs,
                predicates=[P_CONTENT],
            )
        except TiramemsuError as e:
            if not (vector and _undefined_model(e)):
                raise
            hits = view.recall(text, mode="any", limit=limit, graphs=graphs, predicates=[P_CONTENT])
        out = []
        for h in hits:
            if h.via is not None:
                continue
            rec = self._decode(view, h.s, layers=True)
            if rec is None:
                continue
            ev = h.evidence
            out.append(
                (
                    rec,
                    Evidence(
                        eid=h.eid,
                        score=h.score,
                        similarity=h.similarity,
                        lexical=h.lexical,
                        confidence=ev.confidence,
                        confirmations=ev.confirmations,
                        authors=ev.authors,
                        t_add=ev.t_add,
                        added_at=ev.added_at,
                    ),
                )
            )
        return out

    def unembedded(self) -> List[int]:
        """The content statements with no vector under the model, in eid order."""
        view = self.view()
        content = {st.eid for st in view.triples(p=P_CONTENT)}
        try:
            missing = set(view.unembedded(self.model))
        except TiramemsuError as e:
            if not _undefined_model(e):
                raise
            missing = content
        return sorted(content & missing)

    # ----------------------------------------------------------------- writes

    # @tg: implements:: [[openspec:framework-memory#Embeddings are supplied by the caller]]
    def _vectors(self, records: Iterable[Record]) -> bool:
        """Check every vector's length before any transaction; true when there is one."""
        any_vector = False
        for rec in records:
            if rec.embedding:
                if self.dimensions is None:
                    self.dimensions = len(rec.embedding)
                if len(rec.embedding) != self.dimensions:
                    raise DimensionError(self.dimensions, len(rec.embedding))
                any_vector = True
        return any_vector

    def _meta(self, tx: TxBuilder, reason: Optional[str]) -> None:
        if self.author is not None:
            tx.meta(SYS_AUTHOR, self.author)
        if reason is not None:
            tx.meta(SYS_REASON, self.reason_prefix + reason)

    def _assert_record(self, tx: TxBuilder, rec: Record) -> None:
        node = record_iri(rec.id)
        graph = scope_graph(rec.scope)
        content: Any = None
        for p, o in _fields(rec):
            ref = tx.assert_(node, p, o)
            tx.add_to_graph(ref, graph)
            if p == P_CONTENT:
                content = ref
        if rec.confidence is not None:
            tx.assert_(content, V_CONFIDENCE, float(rec.confidence))
        for name, value in rec.layers.items():
            if value is not None:
                tx.assert_(content, Iri(LAYER + enc(name)), to_term(value))
        if rec.embedding:
            tx.set_embedding(content, self.model, [float(x) for x in rec.embedding])

    def _plan_update(self, view: Any, rec: Record) -> Optional[_Plan]:
        """The ops that turn the live record into *rec*, or ``None`` when nothing
        changed. Raises ``KeyError`` for an unknown record."""
        node = record_iri(rec.id)
        live = view.triples(s=node)
        if not any(s.p == P_CONTENT for s in live):
            raise KeyError(rec.id)
        old_scope = next((str(s.o) for s in live if s.p == P_SCOPE), "/")
        new_scope = norm_scope(rec.scope)
        graph = scope_graph(new_scope)
        moved = old_scope != new_scope

        by_p: Dict[str, List[Any]] = {}
        for st in live:
            by_p.setdefault(st.p.value, []).append(st)
        want: Dict[str, List[Any]] = {}
        preds: Dict[str, Iri] = {}
        for pred, o in _fields(rec):
            want.setdefault(pred.value, []).append(o)
            preds[pred.value] = pred

        supersede: List[Tuple[Any, Any]] = []
        retract: List[int] = []
        add: List[Tuple[Iri, Any]] = []
        keep: List[int] = []
        singles = {x.value for x in _SINGLE}
        for pk in sorted(set(by_p) | set(want)):
            have = by_p.get(pk, [])
            desired = want.get(pk, [])
            single = pk in singles or pk.startswith(META)
            if single and len(have) == 1 and len(desired) == 1:
                if _key(from_term(have[0].o)) != _key(from_term(desired[0])):
                    supersede.append((have[0], desired[0]))
                else:
                    keep.append(have[0].eid)
                continue
            have_keys = {_key(from_term(s.o)): s for s in have}
            want_keys = {_key(from_term(o)): o for o in desired}
            retract += [s.eid for k, s in have_keys.items() if k not in want_keys]
            keep += [s.eid for k, s in have_keys.items() if k in want_keys]
            add += [(preds[pk], o) for k, o in want_keys.items() if k not in have_keys]

        content_changed = any(st.p == P_CONTENT for st, _ in supersede)
        vector = rec.embedding if content_changed and rec.embedding else None
        touched: Optional[int] = None
        if rec.last_accessed is not None and self._as_of is None:
            # A record never touched reads its creation time as last access.
            seen = view.values(node, K_LAST_ACCESSED)
            created = next((from_term(s.o) for s in live if s.p == P_CREATED), None)
            if seen:
                current: Optional[int] = int(from_term(seen[0]))
            elif isinstance(created, datetime):
                current = int(utc(created).timestamp() * 1000)
            else:
                current = None
            stamp = int(utc(rec.last_accessed).timestamp() * 1000)
            if current != stamp:
                touched = stamp
        statement_change = bool(supersede or retract or add or moved)
        if not statement_change and touched is None:
            return None
        memberships: List[int] = []
        if moved:
            for eid in keep:
                memberships += [m.eid for m in view.triples(s=Stmt(eid), p=SYS_IN_GRAPH)]

        def ops(tx: TxBuilder) -> None:
            for eid in retract:
                tx.retract(eid)
            for st, o in supersede:
                ref = tx.supersede(st.eid, o=o)
                tx.add_to_graph(ref, graph)
                if st.p == P_CONTENT and vector:
                    tx.set_embedding(ref, self.model, [float(x) for x in vector])
            for p, o in add:
                ref = tx.assert_(node, p, o)
                tx.add_to_graph(ref, graph)
            for m in memberships:
                tx.retract(m)
            if moved:
                for eid in keep:
                    tx.add_to_graph(eid, graph)
            if touched is not None:
                tx.set_volatile(node, K_LAST_ACCESSED, touched)

        return _Plan(ops, statement_change, bool(vector))

    def save(self, records: Sequence[Record]) -> None:
        """Write *records* in one transaction: a new id is asserted with its scope-graph
        memberships, an existing one is updated as by :meth:`update`."""
        self.check_writable()
        for rec in records:
            if EVIDENCE_KEY in rec.metadata:
                raise ValueError(f"metadata key {EVIDENCE_KEY!r} is reserved for the store's evidence")
        if not records:
            return
        self._vectors(records)
        view = self.db.now()
        new: List[Record] = []
        changes: List[_Plan] = []
        for rec in records:
            if view.triples(s=record_iri(rec.id), p=P_CONTENT):
                change = self._plan_update(view, rec)
                if change is not None:
                    changes.append(change)
            else:
                new.append(rec)
        if not new and not changes:
            return
        with self.db.transact() as tx:
            if new or any(c.statements for c in changes):
                self._meta(tx, None)
            if any(r.embedding for r in new) or any(c.vector for c in changes):
                assert self.dimensions is not None
                tx.define_embedding_model(self.model, self.dimensions)
            for rec in new:
                self._assert_record(tx, rec)
            for change in changes:
                change.ops(tx)

    def update(self, rec: Record) -> bool:
        """Supersede each changed field, retract removed values, assert new ones, move
        memberships when the scope changed, and set ``last_accessed`` as a volatile
        value. Commits nothing when nothing changed (returns false); raises
        ``KeyError`` for an unknown id. A vector replaces the content's only when the
        content changes; changed content without one stays unembedded."""
        self.check_writable()
        rec = replace(rec, metadata={k: v for k, v in rec.metadata.items() if k != EVIDENCE_KEY})
        self._vectors([rec])
        plan = self._plan_update(self.db.now(), rec)
        if plan is None:
            return False
        with self.db.transact() as tx:
            if plan.statements:
                self._meta(tx, None)
            if plan.vector:
                assert self.dimensions is not None
                tx.define_embedding_model(self.model, self.dimensions)
            plan.ops(tx)
        return True

    # @tg: implements:: [[openspec:framework-memory#Deletes are retractions with a reason]]
    def delete(self, record_ids: Sequence[str], reason: str) -> int:
        """Retract every live statement of the records in one transaction whose
        ``sys:reason`` is *reason*; layers, memberships and vectors go with them.
        Returns how many records were live; commits nothing for none."""
        self.check_writable()
        view = self.db.now()
        live = [i for i in dict.fromkeys(record_ids) if view.triples(s=record_iri(i), p=P_CONTENT)]
        if not live:
            return 0
        with self.db.transact() as tx:
            self._meta(tx, reason)
            for rid in live:
                node = record_iri(rid)
                tx.retract_matching(s=node)
                if view.values(node, K_LAST_ACCESSED):
                    tx.clear_volatile(node, K_LAST_ACCESSED)
        return len(live)

    def touch(self, record_ids: Sequence[str], when: datetime) -> None:
        """Set ``last_accessed`` of the live records as a volatile value: no statement,
        no event, no history."""
        self.check_writable()
        view = self.db.now()
        live = [i for i in dict.fromkeys(record_ids) if view.triples(s=record_iri(i), p=P_CONTENT)]
        if not live:
            return
        stamp = int(utc(when).timestamp() * 1000)
        with self.db.transact() as tx:
            for rid in live:
                tx.set_volatile(record_iri(rid), K_LAST_ACCESSED, stamp)

    def tag(self, name: str) -> None:
        """Name the latest transaction, for ``as_of(tag=name)``."""
        self.check_writable()
        with self.db.transact() as tx:
            tx.tag(name)


def describe(op: str, criteria: Mapping[str, Any]) -> str:
    """``delete record_ids=['a'] scope=/x``: the operation and its non-empty criteria."""
    parts = [op]
    for k, v in criteria.items():
        if v is None or v == [] or v == {}:
            continue
        if isinstance(v, datetime):
            v = utc(v).isoformat(timespec="milliseconds")
        parts.append(f"{k}={v}")
    return " ".join(parts)


__all__ = [
    "BASE",
    "DEFAULT_MODEL",
    "EVIDENCE_KEY",
    "DimensionError",
    "Evidence",
    "Record",
    "RecordStore",
    "describe",
    "in_scope",
    "norm_scope",
    "record_iri",
    "scope_graph",
    "scope_of_graph",
]
