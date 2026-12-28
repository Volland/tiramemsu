"""Planning by rule, the plan's ops and preview, apply and fork review."""

from __future__ import annotations

import time
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Callable, Iterable, Optional, Sequence, Union

from tiramemsu import Database, Iri, Node, Report, Stmt, TxId, term_to_json, time_to_json

from .model import Candidate, Embed, Rejected
from .resolve import Entity, Match, Resolver
from .sources import iso
from .vocab import SYS, Layers, Vocabulary

WRITE_KINDS = ("assert", "confirm", "derive")
RESOLUTIONS = ("supersede", "keep_both", "skip")
_UNSET: Any = object()

Observer = Callable[[str, dict[str, Any]], None]


class UnresolvedItems(Exception):
    """Apply was called on a plan that still has conflict or ambiguity items."""

    def __init__(self, items: Sequence["Item"]) -> None:
        self.items = list(items)
        super().__init__(f"{len(self.items)} unresolved item(s): " + ", ".join(i.id for i in self.items))


class StalePlan(Exception):
    """Memory changed under the plan so that a planned op no longer holds."""

    def __init__(self, failures: Sequence[dict[str, Any]]) -> None:
        self.failures = list(failures)
        super().__init__(
            "plan is stale: "
            + "; ".join(f"{f['item']}: {f['reason']} (eid {f.get('eid')})" for f in self.failures)
        )


def statement(view: Any, eid: int) -> Optional[tuple[Any, Any, Any]]:
    """``(s, p, o)`` of the live statement *eid* in *view*, or ``None``."""
    rows = list(view.sparql(f"SELECT ?s ?p ?o WHERE {{ ?s ?p ?o ~ <urn:tiramemsu:stmt:{int(eid)}> }}"))
    return (rows[0]["s"], rows[0]["p"], rows[0]["o"]) if rows else None


def _ms(t: Any) -> Optional[int]:
    return None if t is None else int(t.timestamp() * 1000)


def _overlaps(a_from: Optional[int], a_to: Optional[int], b_from: Optional[int], b_to: Optional[int]) -> bool:
    lo = float("-inf")
    hi = float("inf")
    return (a_from if a_from is not None else lo) < (b_to if b_to is not None else hi) and (
        b_from if b_from is not None else lo
    ) < (a_to if a_to is not None else hi)


@dataclass
class Item:
    """One entry of a plan: what happens to one candidate, or why nothing does.

    *kind* is ``assert``, ``confirm``, ``derive``, ``conflict``, ``ambiguous``,
    ``rejected`` or ``already_recorded``. A conflict or ambiguity is written only after
    :meth:`IngestPlan.resolve`; ``resolution`` says how it was resolved.
    """

    id: str
    kind: str
    candidate: Optional[Candidate] = None
    rejected: Optional[Rejected] = None
    reason: Optional[str] = None
    subject: Optional[Entity] = None
    object: Any = None
    target: Any = None
    conflicting: list[dict[str, Any]] = field(default_factory=list)
    matches: list[Match] = field(default_factory=list)
    role: Optional[str] = None
    resolution: Optional[str] = None
    valid_from: Any = _UNSET

    @property
    def unresolved(self) -> bool:
        return self.kind in ("conflict", "ambiguous") and self.resolution is None

    @property
    def writes(self) -> bool:
        if self.resolution == "skip":
            return False
        if self.kind == "conflict":
            return self.resolution in ("supersede", "keep_both")
        return self.kind in WRITE_KINDS

    def as_dict(self) -> dict[str, Any]:
        def ent(e: Any) -> Any:
            if isinstance(e, Entity):
                return {"mention": e.mention, "node": None if e.new else repr(e.node), "label": e.label, "score": round(e.score, 6)}
            return e

        out: dict[str, Any] = {"id": self.id, "kind": self.kind}
        if self.candidate is not None:
            out["candidate"] = self.candidate.as_dict()
        if self.rejected is not None:
            out["rejected"] = self.rejected.as_dict()
        for k in ("reason", "role", "resolution"):
            if getattr(self, k) is not None:
                out[k] = getattr(self, k)
        if self.subject is not None:
            out["subject"] = ent(self.subject)
        if self.object is not None:
            out["object"] = ent(self.object)
        if self.target is not None:
            out["target"] = self.target.eid
        if self.conflicting:
            out["conflicting"] = self.conflicting
        if self.matches:
            out["matches"] = [m.as_dict() for m in self.matches]
        if self.valid_from is not _UNSET:
            out["resolvedValidFrom"] = iso(self.valid_from) if self.valid_from is not None else None
        return out


class _Ops:
    """Bridge op dicts with ``as``/``ref`` names, the format ``Database.transact`` takes."""

    def __init__(self) -> None:
        self.ops: list[dict[str, Any]] = []
        self._n = 0

    def _name(self) -> str:
        self._n += 1
        return f"r{self._n}"

    @staticmethod
    def term(x: Any) -> Any:
        return x if isinstance(x, dict) and "ref" in x else term_to_json(x)

    @staticmethod
    def eid(x: Any) -> Any:
        return x if isinstance(x, dict) else int(x)

    def _named(self, op: dict[str, Any]) -> dict[str, str]:
        name = self._name()
        op["as"] = name
        self.ops.append(op)
        return {"ref": name}

    def assert_(self, s: Any, p: Any, o: Any, vf: Any = None, vt: Any = None) -> dict[str, str]:
        op = {"op": "assert", "s": self.term(s), "p": self.term(p), "o": self.term(o), "onExisting": "return"}
        if vf is not None:
            op["validFrom"] = time_to_json(vf)
        if vt is not None:
            op["validTo"] = time_to_json(vt)
        return self._named(op)

    def derive(self, s: Any, p: Any, o: Any, support: Iterable[int], vf: Any = None, vt: Any = None) -> dict[str, str]:
        op = {"op": "derive", "s": self.term(s), "p": self.term(p), "o": self.term(o), "support": [int(e) for e in support]}
        if vf is not None:
            op["validFrom"] = time_to_json(vf)
        if vt is not None:
            op["validTo"] = time_to_json(vt)
        return self._named(op)

    def new_node(self) -> dict[str, str]:
        return self._named({"op": "newNode"})

    def confirm(self, eid: int) -> None:
        self.ops.append({"op": "confirm", "eid": int(eid)})

    def supersede(self, eid: int, o: Any, vf: Any = _UNSET) -> dict[str, str]:
        patch: dict[str, Any] = {"o": self.term(o)}
        if vf is not _UNSET:
            patch["validFrom"] = None if vf is None else time_to_json(vf)
        return self._named({"op": "supersede", "eid": int(eid), "patch": patch})

    def retract_matching(self, s: Any, p: Any) -> None:
        self.ops.append({"op": "retractMatching", "s": self.term(s), "p": self.term(p)})

    def meta(self, p: Any, o: Any) -> None:
        self._named({"op": "meta", "p": self.term(p), "o": self.term(o)})

    def define_model(self, model: str, dims: int) -> None:
        self.ops.append({"op": "defineEmbeddingModel", "model": model, "dimensions": dims, "metric": "cosine", "encoding": "f32"})

    def set_embedding(self, eid: Any, model: str, vector: Sequence[float]) -> None:
        self.ops.append({"op": "setEmbedding", "eid": self.eid(eid), "model": model, "vector": [float(x) for x in vector]})


Choice = Union[str, Any]


class IngestPlan:
    """The outcome of :func:`tiramemsu_ingest.ingest`: items, the bridge ops they compile
    to, and the preview (the same ops run with ``dry_run``). Nothing is written until
    :meth:`apply`."""

    def __init__(
        self,
        *,
        db: Database,
        run_id: str,
        base_t: int,
        vocabulary: Vocabulary,
        layers: Layers,
        labels: Sequence[str],
        author: str,
        resolver: Resolver,
        embedding_model: str,
        observers: Sequence[Observer],
        record: dict[str, Any],
    ) -> None:
        self._db = db
        self.run_id = run_id
        self.base_t = base_t
        self.vocabulary = vocabulary
        self.layers = layers
        self.labels = list(labels)
        self.author = author
        self.resolver = resolver
        self.embedding_model = embedding_model
        self.observers = list(observers)
        self.items: list[Item] = []
        self._record = record
        self._ops: Optional[list[dict[str, Any]]] = None
        self._preview: Optional[Report] = None
        self.report: Optional[Report] = None
        self.fork_path: Optional[str] = None
        self._rerun: Optional[Callable[[Any], "IngestPlan"]] = None

    # ------------------------------------------------------------------ planning

    def _add(self, kind: str, **kw: Any) -> Item:
        item = Item(id=f"i{len(self.items) + 1}", kind=kind, **kw)
        self.items.append(item)
        return item

    def _plan(self, item: Item) -> None:
        """Resolve the item's mentions, then classify it."""
        c = item.candidate
        assert c is not None
        if item.subject is None:
            r = self.resolver.resolve(c.subject)
            if isinstance(r, list):
                item.kind, item.role, item.matches = "ambiguous", "subject", r
                return
            item.subject = r
        if item.object is None:
            if c.predicate.kind == "entity":
                r = self.resolver.resolve(str(c.object))
                if isinstance(r, list):
                    item.kind, item.role, item.matches = "ambiguous", "object", r
                    return
                item.object = r
            else:
                item.object = c.object
        item.role, item.matches = None, []
        self._classify(item)

    def _key(self, item: Item) -> tuple[Any, ...]:
        s, o = item.subject, item.object
        assert s is not None and item.candidate is not None
        skey = ("new", s.key) if s.new else ("node", repr(s.node))
        if isinstance(o, Entity):
            okey: tuple[Any, ...] = ("new", o.key) if o.new else ("node", repr(o.node))
        else:
            okey = ("lit", type(o).__name__, repr(o))
        return skey, item.candidate.predicate.iri, okey

    def _object_term(self, item: Item) -> Any:
        o = item.object
        if isinstance(o, Entity):
            return None if o.new else o.node
        return o

    def _display(self, view: Any, term: Any) -> Any:
        if isinstance(term, Node):
            for p in self.labels:
                rows = view.triples(s=term, p=Iri(p))
                if rows:
                    return rows[0].o
            return repr(term)
        if isinstance(term, Iri):
            return term.value
        return term

    def _layer(self, view: Any, eid: int, pred: str) -> Any:
        rows = view.triples(s=Stmt(eid), p=Iri(pred))
        if not rows:
            return None
        o = rows[0].o
        return o.value if isinstance(o, Iri) else o

    def _evidence(self, view: Any, st: Any) -> dict[str, Any]:
        return {
            "eid": st.eid,
            "o": self._display(view, st.o),
            "confidence": self._layer(view, st.eid, self.layers.confidence),
            "source": self._layer(view, st.eid, self.layers.source),
            "quote": self._layer(view, st.eid, self.layers.quote),
            "tAdd": st.t_add,
            "validFrom": st.valid_from,
            "validTo": st.valid_to,
        }

    # @tg: implements:: [[openspec:memory-ingest#Re-ingesting a source is idempotent]]
    def _recorded(self, view: Any, st: Any, source_id: str) -> bool:
        """Whether *st* was already recorded from *source_id*: a source layer naming one of
        its source nodes, or an adding or confirming transaction with that ``sys:source``."""
        from urllib.parse import quote

        prefix = self.layers.source_base + quote(source_id, safe="") + "/"
        for row in view.triples(s=Stmt(st.eid), p=Iri(self.layers.source)):
            if isinstance(row.o, Iri) and row.o.value.startswith(prefix):
                return True
        txs = [st.t_add] + [
            r.o.n for r in view.triples(s=Stmt(st.eid), p=Iri(SYS + "confirmedBy")) if isinstance(r.o, TxId)
        ]
        for t in txs:
            for r in view.triples(s=TxId(t), p=Iri(SYS + "source")):
                if r.o == source_id:
                    return True
        return False

    # @tg: implements:: [[openspec:memory-ingest#Each candidate is planned by rule]]
    def _classify(self, item: Item) -> None:
        """Choose the op by rule, never by the model.

        Same live value (overlapping valid time) → ``confirm``, or ``already_recorded``
        when this source recorded it; a different live value on a predicate not declared
        ``many`` → ``conflict``; premises → ``derive``; otherwise ``assert``.
        """
        c = item.candidate
        assert c is not None and item.subject is not None
        view = self._db.now()
        key = self._key(item)
        for other in self.items:
            if other is item:
                break
            if other.writes and other.subject is not None and other.object is not None and self._key(other) == key:
                item.kind, item.reason = "already_recorded", f"planned earlier in this run ({other.id})"
                return
        pred = c.predicate
        vf, vt = _ms(c.valid_from), _ms(c.valid_to)
        live = [] if item.subject.new else [
            st for st in view.triples(s=item.subject.node, p=Iri(pred.iri))
            if _overlaps(vf, vt, st.valid_from, st.valid_to)
        ]
        oterm = self._object_term(item)
        same = [st for st in live if oterm is not None and st.o == oterm]
        if same:
            item.target = same[0]
            if self._recorded(view, same[0], c.origin.source_id):
                item.kind, item.reason = "already_recorded", "already recorded from this source"
            else:
                item.kind = "confirm"
            return
        if oterm is not None and not item.subject.new:
            # The value this source gave may have been superseded or retracted since:
            # it is still recorded from this source, so re-ingesting plans nothing.
            history = self._db.history()
            for st in history.triples(s=item.subject.node, p=Iri(pred.iri)):
                if st.o == oterm and _overlaps(vf, vt, st.valid_from, st.valid_to) and self._recorded(
                    history, st, c.origin.source_id
                ):
                    item.kind = "already_recorded"
                    item.reason = f"recorded from this source as {st.eid}, since superseded or retracted"
                    return
        if live and pred.cardinality != "many":
            self._conflict(item, [self._evidence(view, st) for st in live], live)
            return
        if pred.cardinality == "one":
            for other in self.items:
                if other is item:
                    break
                if (
                    other.writes and other.candidate is not None and other.subject is not None
                    and other.candidate.predicate.iri == pred.iri
                    and self._key(other)[0] == key[0]
                ):
                    self._conflict(item, [{"item": other.id, "o": other.as_dict().get("object")}], [])
                    return
        item.kind = "derive" if c.premises else "assert"

    # @tg: implements:: [[openspec:memory-ingest#Conflicts are surfaced]]
    def _conflict(self, item: Item, evidence: list[dict[str, Any]], live: list[Any]) -> None:
        """A conflict item: the candidate and the live values it disagrees with. No op
        touches the predicate until the caller resolves it."""
        item.kind = "conflict"
        item.conflicting = evidence
        item.target = live[0] if len(live) == 1 else None
        item.reason = "different live value" if live else "different value planned earlier in this run"

    # ---------------------------------------------------------------- resolution

    def resolve(self, item: Union[Item, str], choice: Choice, *, valid_from: Any = _UNSET, target: Optional[int] = None) -> Item:
        """Resolve one item.

        A conflict takes ``"supersede"`` (with the *valid_from* the caller confirms, and
        *target* when several live values disagree), ``"keep_both"`` (refused on a
        cardinality-one predicate) or ``"skip"``. An ambiguity takes one of its match
        nodes (or a :class:`Match`), ``"new"`` or ``"skip"``. Any writing item takes
        ``"skip"``.
        """
        it = self._item(item)
        if choice == "skip":
            it.resolution = "skip"
        elif it.kind == "conflict":
            if choice == "keep_both":
                assert it.candidate is not None
                if it.candidate.predicate.cardinality == "one":
                    raise ValueError(
                        f"keep_both is refused on {it.candidate.predicate.iri}: a cardinality-one "
                        "predicate holds one live value, so asserting the other would retract it"
                    )
                it.resolution = "keep_both"
            elif choice == "supersede":
                if target is not None:
                    view = self._db.now()
                    found = [st for st in view.triples(s=it.subject.node, p=Iri(it.candidate.predicate.iri))  # type: ignore[union-attr]
                             if st.eid == target]
                    if not found:
                        raise ValueError(f"{target} is not a live value of this item")
                    it.target = found[0]
                if it.target is None:
                    raise ValueError("supersede needs target= when several values or none are live")
                it.resolution = "supersede"
                if valid_from is not _UNSET:
                    it.valid_from = valid_from
            else:
                raise ValueError(f"a conflict is resolved by one of {RESOLUTIONS}, got {choice!r}")
        elif it.kind == "ambiguous":
            node: Any
            if choice == "new":
                node = None
            elif isinstance(choice, Match):
                node = choice.node
            else:
                node = choice
            if node is not None and node not in [m.node for m in it.matches]:
                raise ValueError(f"{node!r} is not one of the matches")
            assert it.candidate is not None
            mention = it.candidate.subject if it.role == "subject" else str(it.candidate.object)
            label = next((m.label for m in it.matches if m.node == node), None)
            ent = Entity(mention, node, label, 1.0 if node is not None else 0.0)
            if it.role == "subject":
                it.subject = ent
            else:
                it.object = ent
            self._plan(it)
        else:
            raise ValueError(f"a {it.kind} item takes only 'skip'")
        self._ops = None
        self._preview = None
        return it

    def resolve_all(self, resolver: Callable[[Item], Optional[Union[Choice, tuple[Choice, dict[str, Any]]]]]) -> None:
        """Call *resolver* on every unresolved item; it returns a choice, a
        ``(choice, kwargs)`` pair for :meth:`resolve`, or ``None`` to leave the item."""
        for it in list(self.items):
            if it.unresolved:
                answer = resolver(it)
                if answer is None:
                    continue
                if isinstance(answer, tuple):
                    self.resolve(it, answer[0], **answer[1])
                else:
                    self.resolve(it, answer)

    def _item(self, item: Union[Item, str]) -> Item:
        if isinstance(item, Item):
            return item
        for it in self.items:
            if it.id == item:
                return it
        raise KeyError(item)

    def by_kind(self, kind: str) -> list[Item]:
        return [i for i in self.items if i.kind == kind]

    @property
    def unresolved(self) -> list[Item]:
        return [i for i in self.items if i.unresolved]

    # ---------------------------------------------------------------- ops

    # @tg: implements:: [[openspec:memory-ingest#Writes carry source author and confidence]]
    def _compile(self, items: Sequence[Item]) -> list[dict[str, Any]]:
        """The bridge ops of the writing items, in order.

        Every asserted, derived or superseded statement, and every new node's label,
        gets confidence, source and quote layers; a confirm is attributed by the
        transaction's ``sys:source``. The layer predicates are declared statement-typed
        on first use, source nodes are written once, and the transaction carries
        ``sys:author``, ``sys:source`` and ``sys:reason "ingest <run id>"``.
        """
        writing = [i for i in items if i.writes]
        if not writing:
            return []
        view = self._db.now()
        L = self.layers
        b = _Ops()
        needs_layers = any(i.kind != "confirm" for i in writing)
        if needs_layers:
            for lp in L.statement_layers:
                if not view.triples(s=Iri(lp), p=Iri(SYS + "subjectType")):
                    b.assert_(Iri(lp), Iri(SYS + "subjectType"), Iri(SYS + "STMT"))
        sources: set[str] = set()
        nodes: dict[str, Any] = {}
        # A supersede patch takes a term, not a reference to a node made in the same
        # transaction, so a new entity that becomes a superseding value gets an IRI.
        minted = {
            i.object.key for i in writing
            if i.resolution == "supersede" and isinstance(i.object, Entity) and i.object.new
        }
        model_defined = False

        def source_node(c: Candidate) -> Iri:
            node = c.origin.node(L.source_base)
            if node not in sources:
                sources.add(node)
                if not view.triples(s=Iri(node), p=Iri(L.document)):
                    b.assert_(Iri(node), Iri(L.document), c.origin.source_id)
                    if c.origin.message_id is not None:
                        b.assert_(Iri(node), Iri(L.message_id), c.origin.message_id)
                    else:
                        b.assert_(Iri(node), Iri(L.offsets), f"{c.origin.start}-{c.origin.end}")
                    if c.origin.uri is not None:
                        b.assert_(Iri(node), Iri(L.uri), c.origin.uri)
            return Iri(node)

        def layer(ref: Any, c: Candidate) -> None:
            b.assert_(ref, Iri(L.confidence), c.confidence)
            b.assert_(ref, Iri(L.source), source_node(c))
            b.assert_(ref, Iri(L.quote), c.quote)

        def node_of(e: Entity, c: Candidate) -> Any:
            nonlocal model_defined
            if not e.new:
                return e.node
            if e.key not in nodes:
                ref: Any
                if e.key in minted:
                    ref = Iri(f"{L.entity_base}{self.run_id}/{len(nodes) + 1}")
                else:
                    ref = b.new_node()
                nodes[e.key] = ref
                label = b.assert_(ref, Iri(self.labels[0]), e.mention)
                layer(label, c)
                vec = self.resolver.vector(e.mention)
                if vec is not None:
                    if not model_defined:
                        b.define_model(self.embedding_model, len(vec))
                        model_defined = True
                    b.set_embedding(label, self.embedding_model, vec)
            return nodes[e.key]

        for it in writing:
            c = it.candidate
            assert c is not None and it.subject is not None
            if it.kind == "confirm":
                b.confirm(it.target.eid)
                continue
            s = node_of(it.subject, c)
            o = node_of(it.object, c) if isinstance(it.object, Entity) else it.object
            p = Iri(c.predicate.iri)
            if it.kind == "conflict" and it.resolution == "supersede":
                vf = it.valid_from if it.valid_from is not _UNSET else (c.valid_from if c.valid_from is not None else _UNSET)
                ref = b.supersede(it.target.eid, o, vf)
                for layer_pred in L.statement_layers:
                    b.retract_matching(ref, Iri(layer_pred))
            elif it.kind == "derive":
                ref = b.derive(s, p, o, c.premises, c.valid_from, c.valid_to)
            else:
                ref = b.assert_(s, p, o, c.valid_from, c.valid_to)
            layer(ref, c)
        b.meta(Iri(SYS + "author"), self.author)
        for sid in dict.fromkeys(i.candidate.origin.source_id for i in writing if i.candidate is not None):
            b.meta(Iri(SYS + "source"), sid)
        b.meta(Iri(SYS + "reason"), f"ingest {self.run_id}")
        return b.ops

    @property
    def ops(self) -> list[dict[str, Any]]:
        """The bridge ops of every writing item (resolved conflicts included)."""
        if self._ops is None:
            self._ops = self._compile(self.items)
        return self._ops

    # @tg: implements:: [[openspec:memory-ingest#Dry run by default]]
    @property
    def preview(self) -> Optional[Report]:
        """The report of the plan's transaction run with ``dry_run``: what would be
        asserted, confirmed, superseded, derived and retracted, cascades and
        cardinality retractions included. ``None`` for a plan with no ops."""
        if self._preview is None and self.ops:
            self._preview = self._db.transact(self.ops, dry_run=True)
        return self._preview

    # ---------------------------------------------------------------- apply

    def _revalidate(self, db: Database, items: Sequence[Item]) -> list[dict[str, Any]]:
        """The checks of planning, run again on *db*'s now view for each writing item."""
        view = db.now()
        failures: list[dict[str, Any]] = []
        for it in items:
            if not it.writes:
                continue
            c = it.candidate
            assert c is not None
            if it.kind == "confirm" or it.resolution == "supersede":
                st = it.target
                if statement(view, st.eid) is None:
                    failures.append({"item": it.id, "eid": st.eid, "reason": "target statement is no longer live"})
                continue
            for e in c.premises:
                if statement(view, e) is None:
                    failures.append({"item": it.id, "eid": e, "reason": "premise is no longer live"})
            if it.subject is not None and not it.subject.new:
                vf, vt = _ms(c.valid_from), _ms(c.valid_to)
                oterm = self._object_term(it)
                for st in view.triples(s=it.subject.node, p=Iri(c.predicate.iri)):
                    if not _overlaps(vf, vt, st.valid_from, st.valid_to):
                        continue
                    if oterm is not None and st.o == oterm:
                        failures.append({"item": it.id, "eid": st.eid, "reason": "the value is now live"})
                    elif it.resolution != "keep_both" and c.predicate.cardinality != "many":
                        failures.append({"item": it.id, "eid": st.eid, "reason": "a different value is now live"})
        return failures

    def _emit(self, event: str, payload: dict[str, Any]) -> None:
        for obs in self.observers:
            obs(event, {"run_id": self.run_id, **payload})

    # @tg: implements:: [[openspec:memory-ingest#Apply is explicit and atomic]]
    def apply(self, *, partial: bool = False, into_fork: Optional[str] = None, fork_dir: Union[str, Path, None] = None) -> Any:
        """Write the plan in one transaction and return its report.

        Unresolved conflicts or ambiguities raise :class:`UnresolvedItems` unless
        *partial*, which applies the other items. When the store moved past
        ``base_t``, every op is checked again and a failed check raises
        :class:`StalePlan` with nothing written. With *into_fork* the plan is written
        into that fork instead, and the fork's merge-back preview is returned.
        """
        if self.unresolved and not partial:
            raise UnresolvedItems(self.unresolved)
        items = [i for i in self.items if not i.unresolved]
        ops = self._compile(items)
        started = time.perf_counter()
        if into_fork is not None:
            return self._apply_fork(into_fork, fork_dir, items, ops, started)
        if self._db.resolve("now") != self.base_t:
            failures = self._revalidate(self._db, items)
            if failures:
                raise StalePlan(failures)
        report = self._db.transact(ops) if ops else None
        self.report = report
        self._finish(report, started, None)
        return report

    # @tg: implements:: [[openspec:memory-ingest#Apply into a fork for review]]
    def _apply_fork(self, label: str, fork_dir: Union[str, Path, None], items: Sequence[Item], ops: list[dict[str, Any]], started: float) -> dict[str, Any]:
        """Fork the store (or reuse the active fork with this label), commit the plan in
        the fork, and return the parent's merge-back preview of it."""
        if fork_dir is None:
            raise ValueError("into_fork needs fork_dir, the directory of the fork's file")
        safe = "".join(ch if ch.isalnum() or ch in "-_." else "_" for ch in label)
        Path(fork_dir).mkdir(parents=True, exist_ok=True)
        path = str(Path(fork_dir) / f"{safe}.tiramemsu")
        active = any(f.get("label") == label and f.get("state") == "active" for f in self._db.forks())
        if not (active and Path(path).exists()):
            if Path(path).exists():
                raise FileExistsError(f"{path} exists but is not an active fork labelled {label!r}")
            self._db.fork(path, label=label)
        fork = Database(path)
        try:
            failures = self._revalidate(fork, items) if fork.resolve("now") != self.base_t else []
            if failures:
                raise StalePlan(failures)
            report = fork.transact(ops) if ops else None
        finally:
            fork.close()
        self.report = report
        self.fork_path = path
        preview = self._db.preview_merge_back(path)
        self._finish(report, started, {"label": label, "path": path, "preview": preview})
        return preview

    def replan(self, llm: Any = None) -> "IngestPlan":
        """Plan the same sources again against memory as it is now, with the model
        responses this run recorded: the cheap way on after :class:`StalePlan`.

        A request for a chunk this run already sent is answered from the record even
        when its known facts differ; one it lacks goes to *llm*, and without *llm* raises
        :class:`~tiramemsu_ingest.model.MissingResponse`. The new plan has its own run id
        and starts with no resolutions.
        """
        from .model import RecordedModel

        if self._rerun is None:
            raise ValueError("replan needs a plan made by ingest()")
        return self._rerun(RecordedModel(self._record, fallback=llm, match="chunk"))

    def _finish(self, report: Optional[Report], started: float, fork: Optional[dict[str, Any]]) -> None:
        self._record["apply"] = None if report is None else asdict(report)
        if fork is not None:
            self._record["fork"] = {"label": fork["label"], "path": fork["path"]}
        self._record["timings"]["apply"] = time.perf_counter() - started
        self._emit("apply", {"report": self._record["apply"], "fork": self._record.get("fork")})

    # ---------------------------------------------------------------- records

    def to_json(self) -> dict[str, Any]:
        """The plan as JSON: run id, base transaction, items and ops."""
        return {
            "format": "tiramemsu-ingest-plan/1",
            "run_id": self.run_id,
            "base_t": self.base_t,
            "items": [i.as_dict() for i in self.items],
            "ops": self.ops,
        }

    @property
    def run_record(self) -> dict[str, Any]:
        """The run record (JSON): inputs, model calls, items, ops, preview, the apply
        report, timings and token usage."""
        rec = dict(self._record)
        rec["items"] = [i.as_dict() for i in self.items]
        rec["ops"] = self.ops
        preview = self.preview
        rec["preview"] = None if preview is None else asdict(preview)
        return rec
