"""``TiramemsuStore``: a LangGraph ``BaseStore`` over a tiramemsu file.

A namespace is a named graph, an item a node, each top-level value field one
statement.  A put writes only what changed, a delete retracts with a reason, and a
search with a query is one hybrid recall over the item's index statements.  Nothing
is deleted: :meth:`TiramemsuStore.as_of` and :meth:`TiramemsuStore.history` read
every earlier value.
"""

from __future__ import annotations

import asyncio
import logging
import os
from collections.abc import Iterable, Iterator, Sequence
from contextlib import contextmanager
from contextvars import ContextVar
from dataclasses import dataclass
from datetime import date, datetime, timezone
from typing import Any, Literal as TypingLiteral

from langgraph.store.base import (
    BaseStore,
    GetOp,
    IndexConfig,
    Item,
    ListNamespacesOp,
    MatchCondition,
    Op,
    PutOp,
    Result,
    SearchItem,
    SearchOp,
    ensure_embeddings,
    get_text_at_path,
    tokenize_path,
)
from langgraph.store.base import _validate_namespace as _lg_validate_namespace
from langgraph.store.base import validate_op_namespace
from langchain_core.embeddings import Embeddings
from tiramemsu import Database, Iri, RecallHit, Statement, Stmt, TxId, View

from . import _names as N
from ._graph import NodeDiff, apply_diff, file_id, node_diff, open_db, select, write_meta
from ._terms import from_term, to_term

logger = logging.getLogger(__name__)

DELETE_REASON = "langgraph delete"
_OPERATORS = {"$eq", "$ne", "$gt", "$gte", "$lt", "$lte"}


@dataclass(frozen=True)
class Provenance:
    """Who writes, from where, why and how sure: the active values of
    :meth:`TiramemsuStore.provenance`."""

    author: str | None = None
    source: str | None = None
    reason: str | None = None
    confidence: float | None = None


@dataclass(frozen=True)
class ForkConfig:
    """Thread forks: each thread's writes go to a fork of the file in *dir*, merged
    back by :meth:`TiramemsuStore.close_thread` under *policy*."""

    dir: str
    policy: dict[str, Any] | None = None
    expires_in_ms: int | None = 7 * 24 * 3600 * 1000


@dataclass(frozen=True)
class HistoryEntry:
    """One change of an item: the value after transaction *t* (``None`` once
    deleted), with that transaction's instant, author, source and reason."""

    t: int
    at: datetime
    kind: TypingLiteral["put", "delete"]
    value: dict[str, Any] | None
    author: str | None
    source: str | None
    reason: str | None


@dataclass(frozen=True)
class EvidenceHit:
    """A search hit with the store's evidence: the fused score, each channel's
    score and rank, and the confidence, confirmations, authors and add instant of
    the index statement that ranked the item."""

    item: SearchItem
    score: float
    similarity: float | None
    lexical: float | None
    text_rank: int | None
    vector_rank: int | None
    confidence: float | None
    confirmations: int
    authors: int
    added_at: datetime


@dataclass
class _Put:
    """One put (or delete) after deduplication, with the item's live statements."""

    op: PutOp
    item: str
    graph: str
    live: list[Statement]
    texts: list[str] | None  # index texts the item should have; None: leave them


def _ms(dt: int) -> datetime:
    return datetime.fromtimestamp(dt / 1000.0, tz=timezone.utc)


def _check_filter(flt: dict[str, Any] | None) -> None:
    """Raise ``ValueError`` for an operator LangGraph's filters do not have."""
    if not flt:
        return
    for value in flt.values():
        if isinstance(value, dict):
            for k in value:
                if k.startswith("$") and k not in _OPERATORS:
                    raise ValueError(f"Unsupported operator: {k}")


def _compare(item_value: Any, filter_value: Any) -> bool:
    """LangGraph's filter semantics (``InMemoryStore``): equality, the six
    comparison operators, nested objects and lists."""
    if isinstance(filter_value, dict):
        if any(k.startswith("$") for k in filter_value):
            return all(_apply(item_value, k, v) for k, v in filter_value.items())
        if not isinstance(item_value, dict):
            return False
        return all(_compare(item_value.get(k), v) for k, v in filter_value.items())
    if isinstance(filter_value, (list, tuple)):
        return (
            isinstance(item_value, (list, tuple))
            and len(item_value) == len(filter_value)
            and all(_compare(a, b) for a, b in zip(item_value, filter_value))
        )
    return bool(item_value == filter_value)


def _apply(value: Any, op: str, operand: Any) -> bool:
    if op == "$eq":
        return bool(value == operand)
    if op == "$ne":
        return bool(value != operand)
    if value is None:
        return False
    try:
        a, b = float(value), float(operand)
    except (TypeError, ValueError):
        return False
    if op == "$gt":
        return a > b
    if op == "$gte":
        return a >= b
    if op == "$lt":
        return a < b
    if op == "$lte":
        return a <= b
    raise ValueError(f"Unsupported operator: {op}")


def _matches(value: dict[str, Any], flt: dict[str, Any] | None) -> bool:
    return not flt or all(_compare(value.get(k), v) for k, v in flt.items())


def _does_match(cond: MatchCondition, ns: tuple[str, ...]) -> bool:
    path = tuple(cond.path)
    if len(ns) < len(path):
        return False
    pairs = zip(ns, path) if cond.match_type == "prefix" else zip(reversed(ns), reversed(path))
    if cond.match_type not in ("prefix", "suffix"):
        raise ValueError(f"Unsupported match type: {cond.match_type}")
    return all(p == "*" or k == p for k, p in pairs)


def _eid(term: Any) -> int | None:
    return term.eid if isinstance(term, Stmt) else None


class TiramemsuStore(BaseStore):
    """A LangGraph store whose items are statements in a tiramemsu file.

    *db* is an open :class:`tiramemsu.Database` (its text index is enabled) or a
    path.  *index* is LangGraph's ``IndexConfig``; ``embed`` and ``dims`` may be
    left out for text-only search.  *author* and *source* go on every transaction
    unless a :meth:`provenance` block overrides them.  *thread_forks* routes each
    graph thread's writes to a fork of the file.
    """

    supports_ttl: bool = False

    # @tg: implements:: [[openspec:langgraph-store#Package implements BaseStore]]
    def __init__(
        self,
        db: Database | str,
        *,
        index: IndexConfig | None = None,
        author: str | None = None,
        source: str | None = None,
        embedding_model: str | None = None,
        thread_forks: ForkConfig | None = None,
    ) -> None:
        self._db, self.path = open_db(db)
        self._author = None if author is None else N.name_iri(N.AGENT, author)
        self._source = None if source is None else N.name_iri(N.SOURCE, source)
        self.index_config = index
        self._fields: list[tuple[str, str | list[str]]] = []
        self._embedder: Embeddings | None = None
        self._dims: int | None = None
        if index is not None:
            self._fields = [
                (p, p if p == "$" else tokenize_path(p)) for p in (index.get("fields") or ["$"])
            ]
            if index.get("embed") is not None:
                if not index.get("dims"):
                    raise ValueError("IndexConfig with embed needs dims")
                self._embedder = ensure_embeddings(index["embed"])
                self._dims = int(index["dims"])
        embed = index.get("embed") if index is not None else None
        self._model = embedding_model or N.EMBEDDING + N.enc(
            embed if isinstance(embed, str) else "default"
        )
        self._forks_cfg = thread_forks
        self._forks: dict[str, Database] = {}
        self._warned_no_run = False
        self._as_of: dict[str, Any] | None = None
        self._prov: ContextVar[Provenance | None] = ContextVar(
            f"tiramemsu_langgraph_provenance_{id(self)}", default=None
        )

    # ------------------------------------------------------------------ provenance

    # @tg: implements:: [[openspec:langgraph-store#Writes carry provenance from the application]]
    @contextmanager
    def provenance(
        self,
        *,
        author: str | None = None,
        source: str | None = None,
        reason: str | None = None,
        confidence: float | None = None,
    ) -> Iterator[None]:
        """Override author, source and reason for the writes inside the block, and
        write *confidence* as a ``v:confidence`` layer on each field statement they
        write.  The scope is a context variable, so it follows ``asyncio`` tasks."""
        if confidence is not None and not 0.0 <= confidence <= 1.0:
            raise ValueError("confidence must be between 0 and 1")
        outer = self._prov.get() or Provenance()
        token = self._prov.set(
            Provenance(
                author=author if author is not None else outer.author,
                source=source if source is not None else outer.source,
                reason=reason if reason is not None else outer.reason,
                confidence=confidence if confidence is not None else outer.confidence,
            )
        )
        try:
            yield
        finally:
            self._prov.reset(token)

    def _meta(self) -> tuple[str | None, str | None, Provenance]:
        prov = self._prov.get() or Provenance()
        author = N.name_iri(N.AGENT, prov.author) if prov.author else self._author
        source = N.name_iri(N.SOURCE, prov.source) if prov.source else self._source
        return author, source, prov

    # -------------------------------------------------------------- views and forks

    def _view(self, db: Database) -> View:
        if self._as_of is None:
            return db.now()
        return db.as_of(**self._as_of)

    def _thread_id(self) -> str | None:
        if self._forks_cfg is None:
            return None
        try:
            from langgraph.config import get_config

            config = get_config()
        except (ImportError, RuntimeError):
            if not self._warned_no_run:
                logger.info("tiramemsu-langgraph: store called outside a graph run; using the parent file")
                self._warned_no_run = True
            return None
        tid = (config.get("configurable") or {}).get("thread_id")
        return None if tid is None else str(tid)

    def _fork_path(self, thread_id: str) -> str:
        assert self._forks_cfg is not None
        return os.path.join(self._forks_cfg.dir, N.thread_label(thread_id) + ".tiramemsu")

    def _fork_db(self, thread_id: str, create: bool) -> Database | None:
        if thread_id in self._forks:
            return self._forks[thread_id]
        path = self._fork_path(thread_id)
        if not os.path.exists(path):
            if not create:
                return None
            assert self._forks_cfg is not None
            os.makedirs(self._forks_cfg.dir, exist_ok=True)
            self._db.fork(
                path,
                label=N.thread_label(thread_id),
                expires_in_ms=self._forks_cfg.expires_in_ms,
            )
        fork = Database(path, text_index=True)
        self._forks[thread_id] = fork
        return fork

    def _read_db(self) -> Database:
        if self._as_of is not None:
            return self._db
        tid = self._thread_id()
        if tid is not None:
            fork = self._fork_db(tid, create=False)
            if fork is not None:
                return fork
        return self._db

    # @tg: implements:: [[openspec:langgraph-store#Threads can write to a fork]]
    def _write_db(self) -> Database:
        tid = self._thread_id()
        if tid is not None:
            fork = self._fork_db(tid, create=True)
            assert fork is not None
            return fork
        return self._db

    def thread_fork(self, thread_id: str) -> str | None:
        """The path of *thread_id*'s fork, if it has one."""
        if self._forks_cfg is None:
            return None
        path = self._fork_path(thread_id)
        return path if os.path.exists(path) else None

    def close_thread(self, thread_id: str, *, note: str | None = None) -> dict[str, Any] | None:
        """Merge *thread_id*'s fork back if the merge is clean under the policy,
        otherwise record a merge request.  Returns ``{"merged", "report",
        "request"}``, or ``None`` when the thread never wrote."""
        path = self.thread_fork(thread_id)
        if path is None:
            return None
        policy = self._forks_cfg.policy if self._forks_cfg else None
        report = self._db.merge_back_if_clean(path, policy=policy)
        merged = bool(report.get("applied"))
        request = None
        if not merged:
            request = self._db.request_merge_back(
                path, note=note or f"langgraph thread {thread_id}", policy=policy
            )
        return {"merged": merged, "report": report, "request": request}

    # ------------------------------------------------------------------ past views

    # @tg: implements:: [[openspec:langgraph-store#Past values are readable]]
    def as_of(self, ref: int | str | datetime | date) -> TiramemsuStore:
        """A read-only store as of transaction number *ref* (an ``int``), tag *ref*
        (a ``str``) or instant *ref* (a ``datetime`` or ``date``)."""
        past = object.__new__(TiramemsuStore)
        past.__dict__.update(self.__dict__)
        if isinstance(ref, bool):
            raise TypeError("as_of takes a transaction number, a tag or an instant")
        if isinstance(ref, int):
            past._as_of = {"tx": ref}
        elif isinstance(ref, str):
            past._as_of = {"tag": ref}
        else:
            past._as_of = {"instant": ref}
        past._forks = {}
        return past

    @property
    def read_only(self) -> bool:
        return self._as_of is not None

    def history(self, namespace: tuple[str, ...], key: str) -> list[HistoryEntry]:
        """Every change of the item, oldest first: its value after each transaction
        that put, changed or deleted it, with when, by whom and why."""
        item = N.item_iri(tuple(namespace), key)
        q = f"""SELECT ?p ?o ?r ?t ?at ?aw ?asrc ?ar ?tr ?rat ?rw ?rsrc ?rr WHERE {{
          <{item}> ?p ?o ~ ?r . ?r tm:txAdded ?t ; tm:addedAt ?at .
          OPTIONAL {{ ?t sys:author ?aw }} OPTIONAL {{ ?t sys:source ?asrc }} OPTIONAL {{ ?t sys:reason ?ar }}
          OPTIONAL {{ ?r tm:txRetracted ?tr ; tm:retractedAt ?rat .
            OPTIONAL {{ ?tr sys:author ?rw }} OPTIONAL {{ ?tr sys:source ?rsrc }} OPTIONAL {{ ?tr sys:reason ?rr }} }}
        }}"""
        events: dict[int, dict[str, Any]] = {}
        seen: set[tuple[str, int]] = set()

        def tx_entry(t: int, at: datetime, who: Any, src: Any, why: Any) -> dict[str, Any]:
            e = events.setdefault(t, {"at": at, "adds": [], "rets": [], "who": None, "src": None, "why": None})
            e["who"] = e["who"] or who
            e["src"] = e["src"] or src
            e["why"] = e["why"] or why
            return e

        for row in select(self._db.history(), q):
            p = row["p"].value if isinstance(row.get("p"), Iri) else None
            if p is None or p == N.INDEX:
                continue
            eid = _eid(row.get("r"))
            if eid is None:
                continue
            t = row["t"].n if isinstance(row["t"], TxId) else int(row["t"])
            e = tx_entry(t, row["at"], row.get("aw"), row.get("asrc"), row.get("ar"))
            if ("add", eid) not in seen:
                seen.add(("add", eid))
                e["adds"].append((eid, p, row["o"]))
            tr = row.get("tr")
            if tr is not None:
                tn = tr.n if isinstance(tr, TxId) else int(tr)
                r = tx_entry(tn, row["rat"], row.get("rw"), row.get("rsrc"), row.get("rr"))
                if ("ret", eid) not in seen:
                    seen.add(("ret", eid))
                    r["rets"].append(eid)

        live: dict[int, tuple[str, Any]] = {}
        out: list[HistoryEntry] = []
        for t in sorted(events):
            e = events[t]
            for eid in e["rets"]:
                live.pop(eid, None)
            for eid, p, o in e["adds"]:
                live[eid] = (p, o)
            anchored = any(p == N.KEY for p, _ in live.values())
            value = (
                {N.field_of_iri(p) or p: from_term(o) for eid, (p, o) in sorted(live.items()) if p != N.KEY}
                if anchored
                else None
            )
            out.append(
                HistoryEntry(
                    t=t,
                    at=e["at"],
                    kind="put" if anchored else "delete",
                    value=value,
                    author=None if e["who"] is None else N.name_of_iri(N.AGENT, str(getattr(e["who"], "value", e["who"]))),
                    source=None if e["src"] is None else N.name_of_iri(N.SOURCE, str(getattr(e["src"], "value", e["src"]))),
                    reason=None if e["why"] is None else str(e["why"]),
                )
            )
        return out

    # ---------------------------------------------------------------------- batch

    def batch(self, ops: Iterable[Op]) -> list[Result]:
        ops = list(ops)
        self._check(ops)
        puts = self._plan(ops)
        texts = self._new_texts(puts)
        vectors: dict[str, list[float]] = {}
        if texts and self._embedder is not None:
            vectors = dict(zip(texts, self._embedder.embed_documents(texts)))
        queries = self._queries(ops)
        qvecs: dict[str, list[float]] = {}
        if queries and self._embedder is not None:
            qvecs = {q: self._embedder.embed_query(q) for q in queries}
        return self._run(ops, puts, vectors, qvecs)

    # @tg: implements:: [[openspec:langgraph-store#Package implements BaseStore]]
    async def abatch(self, ops: Iterable[Op]) -> list[Result]:
        """``batch`` with the embedder awaited and every native call in a worker
        thread (``asyncio.to_thread``), so the event loop keeps running."""
        ops = list(ops)
        self._check(ops)
        puts = await asyncio.to_thread(self._plan, ops)
        texts = self._new_texts(puts)
        vectors: dict[str, list[float]] = {}
        if texts and self._embedder is not None:
            vectors = dict(zip(texts, await self._embedder.aembed_documents(texts)))
        queries = self._queries(ops)
        qvecs: dict[str, list[float]] = {}
        if queries and self._embedder is not None:
            got = await asyncio.gather(*(self._embedder.aembed_query(q) for q in queries))
            qvecs = dict(zip(queries, got))
        return await asyncio.to_thread(self._run, ops, puts, vectors, qvecs)

    # @tg: implements:: [[openspec:langgraph-store#TTL is not supported]]
    def _check(self, ops: list[Op]) -> None:
        """Refuse a whole batch before anything is read or written: a TTL, a bad
        namespace, an unknown filter operator, or a write to a past view."""
        for op in ops:
            validate_op_namespace(op)
            if isinstance(op, PutOp):
                if op.ttl is not None:
                    raise NotImplementedError(
                        f"TTL is not supported by {type(self).__name__}. "
                        "Use a store implementation that supports TTL or set ttl=None."
                    )
                _lg_validate_namespace(op.namespace)
                if self._as_of is not None:
                    raise PermissionError("this store reads a past view and cannot write")
            elif isinstance(op, SearchOp):
                _check_filter(op.filter)
            elif not isinstance(op, (GetOp, ListNamespacesOp)):
                raise ValueError(f"Unknown operation type: {type(op)}")

    def _queries(self, ops: list[Op]) -> list[str]:
        if self.index_config is None:
            return []
        return sorted({op.query for op in ops if isinstance(op, SearchOp) and op.query})

    def _desired_texts(self, op: PutOp) -> list[str] | None:
        if op.value is None:
            return []
        if op.index is False:
            return []
        if op.index is None:
            paths = self._fields
        else:
            paths = [(p, p if p == "$" else tokenize_path(p)) for p in op.index]
        texts: list[str] = []
        for _, tokens in paths:
            for text in get_text_at_path(dict(op.value), tokens):
                if text and text not in texts:
                    texts.append(text)
        return texts

    def _plan(self, ops: list[Op]) -> list[_Put]:
        """The puts of *ops*, the last per item winning, with the item's live
        statements read from the file the write will go to."""
        last: dict[tuple[tuple[str, ...], str], PutOp] = {}
        for op in ops:
            if isinstance(op, PutOp):
                last[(tuple(op.namespace), str(op.key))] = op
        if not last:
            return []
        view = self._read_db().now()
        puts = []
        for (ns, key), op in last.items():
            item = N.item_iri(ns, key)
            puts.append(
                _Put(
                    op=op,
                    item=item,
                    graph=N.ns_iri(ns),
                    live=view.triples(s=Iri(item)),
                    texts=self._desired_texts(op),
                )
            )
        return puts

    def _new_texts(self, puts: list[_Put]) -> list[str]:
        if self._embedder is None:
            return []
        out: list[str] = []
        for put in puts:
            have = {st.o for st in put.live if isinstance(st.p, Iri) and st.p.value == N.INDEX}
            for text in put.texts or []:
                if text not in have and text not in out:
                    out.append(text)
        return out

    def _run(
        self,
        ops: list[Op],
        puts: list[_Put],
        vectors: dict[str, list[float]],
        qvecs: dict[str, list[float]],
    ) -> list[Result]:
        results: list[Result] = []
        read_db = self._read_db()
        view = self._view(read_db)
        for op in ops:
            if isinstance(op, GetOp):
                items = self._load(view, [N.item_iri(tuple(op.namespace), str(op.key))])
                results.append(next(iter(items.values()), None))
            elif isinstance(op, SearchOp):
                results.append([hit for hit, _ in self._search(view, op, qvecs)])
            elif isinstance(op, ListNamespacesOp):
                results.append(self._list_namespaces(view, op))
            else:
                results.append(None)
        if puts:
            self._write(puts, vectors)
        return results

    # --------------------------------------------------------------------- writes

    # @tg: implements:: [[openspec:langgraph-store#Put writes only what changed]]
    def _diffs(self, put: _Put) -> tuple[NodeDiff, list[str], list[int], bool]:
        """Field and anchor diff, index texts to add, index statements to retract,
        and whether the item is deleted."""
        anchors = [st for st in put.live if isinstance(st.p, Iri) and st.p.value == N.KEY]
        index_live = [st for st in put.live if isinstance(st.p, Iri) and st.p.value == N.INDEX]
        data = [st for st in put.live if st not in index_live]
        if put.op.value is None:
            return NodeDiff(put.item), [], [], bool(put.live)
        desired: dict[str, Any] = {N.KEY: str(put.op.key)}
        for f, v in put.op.value.items():
            desired[N.field_iri(str(f))] = to_term(v)
        diff = node_diff(put.item, data, desired)
        add_texts: list[str] = []
        drop: list[int] = []
        if put.texts is not None:
            want = set(put.texts)
            have: dict[Any, Statement] = {}
            for st in index_live:
                if st.o in want and st.o not in have:
                    have[st.o] = st
                else:
                    drop.append(st.eid)
            add_texts = [t for t in put.texts if t not in have]
        if not anchors:
            # A new item: the anchor goes first so its eid orders before the fields.
            diff.adds.sort(key=lambda a: a[0] != N.KEY)
        return diff, add_texts, drop, False

    # @tg: implements:: [[openspec:langgraph-store#Delete retracts with a reason]]
    def _write(self, puts: list[_Put], vectors: dict[str, list[float]]) -> None:
        """All puts of a batch in one transaction, or none when nothing changes: an
        unchanged put and a delete of a missing item commit nothing."""
        plans = [(put, *self._diffs(put)) for put in puts]
        changing = [
            p for p in plans if p[4] or not p[1].empty() or p[2] or p[3]
        ]
        if not changing:
            return
        author, source, prov = self._meta()
        deleting = any(p[4] for p in changing)
        reason = prov.reason or (DELETE_REASON if deleting else None)
        db = self._write_db()
        with db.transact() as tx:
            write_meta(tx, author, source, reason)
            if any(p[2] for p in changing) and vectors and self._dims is not None:
                tx.define_embedding_model(Iri(self._model), self._dims)
            for put, diff, add_texts, drop, delete in changing:
                if delete:
                    tx.retract_matching(s=Iri(put.item))
                    continue
                for eid in drop:
                    tx.retract(eid)
                # apply_diff writes the supersedes first, then the adds, in order.
                superseded = len(diff.supersedes)
                written = apply_diff(tx, diff, put.graph)
                field_refs = written[:superseded] + [
                    ref for ref, (p, _) in zip(written[superseded:], diff.adds) if p != N.KEY
                ]
                if prov.confidence is not None:
                    # A superseded statement replays its layers: replace the old confidence.
                    for ref in written[:superseded]:
                        tx.retract_matching(s=ref, p=Iri(N.V_CONFIDENCE))
                for text in add_texts:
                    ref = tx.assert_(Iri(put.item), Iri(N.INDEX), text)
                    tx.add_to_graph(ref, Iri(put.graph))
                    field_refs.append(ref)
                    vec = vectors.get(text)
                    if vec is not None:
                        if self._dims is not None and len(vec) != self._dims:
                            raise ValueError(
                                f"embedder returned {len(vec)} dimensions, IndexConfig says {self._dims}"
                            )
                        tx.set_embedding(ref, Iri(self._model), vec)
                if prov.confidence is not None:
                    for ref in field_refs:
                        tx.assert_(ref, Iri(N.V_CONFIDENCE), prov.confidence)

    # ---------------------------------------------------------------------- reads

    def _load(self, view: View, items: Sequence[str]) -> dict[str, Item]:
        """The items behind *items* (IRIs) that have a live anchor, in that order."""
        rows: dict[str, list[dict[str, Any]]] = {}
        for i in range(0, len(items), 200):
            chunk = items[i : i + 200]
            values = " ".join(f"<{iri}>" for iri in chunk)
            q = f"SELECT ?s ?p ?o ?r ?at WHERE {{ VALUES ?s {{ {values} }} ?s ?p ?o ~ ?r . ?r tm:addedAt ?at }}"
            for row in select(view, q):
                s = row.get("s")
                if isinstance(s, Iri):
                    rows.setdefault(s.value, []).append(row)
        out: dict[str, Item] = {}
        for iri in items:
            got = rows.get(iri)
            parsed = N.item_of_iri(iri)
            if not got or parsed is None:
                continue
            ns, key = parsed
            created: datetime | None = None
            updated: datetime | None = None
            fields: list[tuple[int, str, Any]] = []
            for row in got:
                p = row["p"].value if isinstance(row["p"], Iri) else ""
                at = row["at"]
                if p == N.KEY:
                    created = at
                elif p.startswith(N.FIELD):
                    fields.append((_eid(row.get("r")) or 0, N.field_of_iri(p) or p, from_term(row["o"])))
                elif p != N.INDEX:
                    continue
                updated = at if updated is None or at > updated else updated
            if created is None or updated is None:
                continue
            value = {f: v for _, f, v in sorted(fields, key=lambda x: x[0])}
            out[iri] = Item(value=value, key=key, namespace=ns, created_at=created, updated_at=updated)
        return out

    def _graphs_under(self, view: View, prefix: tuple[str, ...]) -> list[str]:
        n = len(prefix)
        out = []
        for g in view.graphs():
            if isinstance(g, Iri):
                ns = N.ns_of_graph(g.value)
                if ns is not None and ns[:n] == prefix:
                    out.append(g.value)
        return out

    # @tg: implements:: [[openspec:langgraph-store#Search is hybrid recall over indexed fields]]
    # @tg: implements:: [[openspec:langgraph-store#Filters use LangGraph operators]]
    def _search(
        self, view: View, op: SearchOp, qvecs: dict[str, list[float]]
    ) -> list[tuple[SearchItem, RecallHit | None]]:
        """Items under the prefix: with a query and an index, ranked by their best
        recall hit (``score`` is the fused score); otherwise newest change first.
        The filter applies before ``offset`` and ``limit``."""
        prefix = tuple(op.namespace_prefix)
        graphs = self._graphs_under(view, prefix)
        if not graphs:
            return []
        ranked: list[tuple[str, RecallHit | None]] = []
        if op.query and self.index_config is not None:
            want = max(100, 10 * (op.offset + op.limit))
            vector = qvecs.get(op.query)
            hits = view.recall(
                op.query,
                model=Iri(self._model) if vector is not None else None,
                vector=vector,
                mode="any",
                limit=want,
                graphs=[Iri(g) for g in graphs],
                predicates=[Iri(N.INDEX)],
            )
            seen: set[str] = set()
            for h in hits:
                if h.via is not None or not isinstance(h.s, Iri) or h.s.value in seen:
                    continue
                seen.add(h.s.value)
                ranked.append((h.s.value, h))
            items = self._load(view, [iri for iri, _ in ranked])
        else:
            n = len(prefix)
            iris = []
            for st in view.triples(p=Iri(N.KEY)):
                if isinstance(st.s, Iri):
                    parsed = N.item_of_iri(st.s.value)
                    if parsed is not None and parsed[0][:n] == prefix:
                        iris.append(st.s.value)
            items = self._load(view, iris)
            order = sorted(items.values(), key=lambda it: (-it.updated_at.timestamp(), it.namespace, it.key))
            ranked = [(N.item_iri(it.namespace, it.key), None) for it in order]
        out: list[tuple[SearchItem, RecallHit | None]] = []
        for iri, hit in ranked:
            item = items.get(iri)
            if item is None or not _matches(item.value, op.filter):
                continue
            out.append(
                (
                    SearchItem(
                        namespace=item.namespace,
                        key=item.key,
                        value=item.value,
                        created_at=item.created_at,
                        updated_at=item.updated_at,
                        score=None if hit is None else hit.score,
                    ),
                    hit,
                )
            )
        return out[op.offset : op.offset + op.limit]

    def search_with_evidence(
        self,
        namespace_prefix: tuple[str, ...],
        /,
        *,
        query: str,
        filter: dict[str, Any] | None = None,
        limit: int = 10,
        offset: int = 0,
    ) -> list[EvidenceHit]:
        """``search`` with a query, each hit with its fused score, similarity,
        lexical score, channel ranks and the evidence of the statement that ranked
        it."""
        op = SearchOp(tuple(namespace_prefix), filter, limit, offset, query)
        self._check([op])
        qvecs = {query: self._embedder.embed_query(query)} if self._embedder is not None else {}
        return self._evidence(self._view(self._read_db()), op, qvecs)

    async def asearch_with_evidence(
        self,
        namespace_prefix: tuple[str, ...],
        /,
        *,
        query: str,
        filter: dict[str, Any] | None = None,
        limit: int = 10,
        offset: int = 0,
    ) -> list[EvidenceHit]:
        """Async :meth:`search_with_evidence`."""
        op = SearchOp(tuple(namespace_prefix), filter, limit, offset, query)
        self._check([op])
        qvecs = {query: await self._embedder.aembed_query(query)} if self._embedder is not None else {}
        return await asyncio.to_thread(
            lambda: self._evidence(self._view(self._read_db()), op, qvecs)
        )

    def _evidence(self, view: View, op: SearchOp, qvecs: dict[str, list[float]]) -> list[EvidenceHit]:
        out = []
        for item, hit in self._search(view, op, qvecs):
            if hit is None:
                continue
            ev = hit.evidence
            out.append(
                EvidenceHit(
                    item=item,
                    score=hit.score,
                    similarity=hit.similarity,
                    lexical=hit.lexical,
                    text_rank=hit.text_rank,
                    vector_rank=hit.vector_rank,
                    confidence=ev.confidence,
                    confirmations=ev.confirmations,
                    authors=ev.authors,
                    added_at=_ms(ev.added_at),
                )
            )
        return out

    # @tg: implements:: [[openspec:langgraph-store#Namespaces are named graphs]]
    def _list_namespaces(self, view: View, op: ListNamespacesOp) -> list[tuple[str, ...]]:
        """Namespaces holding a live item: a graph with no live member is gone."""
        found = []
        for g in view.graphs():
            if isinstance(g, Iri):
                ns = N.ns_of_graph(g.value)
                if ns is not None:
                    found.append(ns)
        if op.match_conditions:
            found = [ns for ns in found if all(_does_match(c, ns) for c in op.match_conditions)]
        if op.max_depth is not None:
            found = sorted({ns[: op.max_depth] for ns in found})
        else:
            found = sorted(set(found))
        return found[op.offset : op.offset + op.limit]

    def file(self) -> str:
        """The file's path when known, else its identity."""
        return self.path or file_id(self._db)

    def _same_file(self, db: Database) -> bool:
        return file_id(self._db) == file_id(db)

    def __repr__(self) -> str:
        when = "" if self._as_of is None else f", as_of={self._as_of}"
        return f"TiramemsuStore({self.file()!r}{when})"


__all__ = [
    "DELETE_REASON",
    "EvidenceHit",
    "ForkConfig",
    "HistoryEntry",
    "Provenance",
    "TiramemsuStore",
]
