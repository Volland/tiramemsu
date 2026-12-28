"""CrewAI memory storage on tiramemsu.

``Memory(storage=TiramemsuStorage("crew.tiramemsu"))``, or ``register()`` once and
``Memory(storage="tiramemsu:crew.tiramemsu")``. ``forget``, ``reset`` and consolidation
deletes become retractions with a reason; the old records stay in the file's history.
"""

from __future__ import annotations

import asyncio
from datetime import datetime, timezone
from typing import Any, Dict, List, Optional, Sequence, Tuple

from crewai.memory.storage.backend import EmbeddingDimensionMismatchError
from crewai.memory.storage.factory import set_memory_storage_factory
from crewai.memory.types import MemoryRecord, ScopeInfo
from tiramemsu import Database

from .records import (
    DEFAULT_MODEL,
    EVIDENCE_KEY,
    DimensionError,
    Evidence,
    Record,
    RecordStore,
    describe,
    in_scope,
    norm_scope,
    utc,
)

SPEC_PREFIX = "tiramemsu:"


def _naive(value: Optional[datetime]) -> Optional[datetime]:
    """CrewAI works in naive UTC (``datetime.utcnow``)."""
    return None if value is None else utc(value).replace(tzinfo=None)


def _to_record(r: MemoryRecord) -> Record:
    return Record(
        id=r.id,
        content=r.content,
        scope=norm_scope(r.scope),
        categories=list(r.categories),
        metadata=dict(r.metadata),
        importance=r.importance,
        created_at=r.created_at,
        source=r.source,
        private=r.private,
        embedding=list(r.embedding) if r.embedding else None,
        last_accessed=r.last_accessed,
    )


def _to_memory(rec: Record, evidence: Optional[Evidence] = None) -> MemoryRecord:
    metadata = dict(rec.metadata)
    if evidence is not None:
        metadata[EVIDENCE_KEY] = evidence.as_dict()
    created = _naive(rec.created_at) or datetime.now(timezone.utc).replace(tzinfo=None)
    return MemoryRecord(
        id=rec.id,
        content=rec.content,
        scope=rec.scope,
        categories=list(rec.categories),
        metadata=metadata,
        importance=0.5 if rec.importance is None else rec.importance,
        created_at=created,
        last_accessed=_naive(rec.last_accessed) or created,
        source=rec.source,
        private=rec.private,
    )


def _matches(
    rec: Record,
    categories: Optional[List[str]],
    metadata_filter: Optional[Dict[str, Any]],
) -> bool:
    if categories and not all(c in rec.categories for c in categories):
        return False
    if metadata_filter and any(rec.metadata.get(k) != v for k, v in metadata_filter.items()):
        return False
    return True


class TiramemsuStorage:
    """A CrewAI ``StorageBackend`` over one tiramemsu file.

    *db* is a path or an open ``Database``. *model* is the embedding model's IRI and
    *dimensions* its size (the first vector sets it when omitted); CrewAI's own
    embedder computes every vector. *author* goes on every transaction as
    ``sys:author``; *reason_prefix* starts every ``sys:reason``, so consolidation can
    be told apart, for example ``reason_prefix="crewai consolidation: "``."""

    def __init__(
        self,
        db: "Database | str",
        *,
        model: str = DEFAULT_MODEL,
        dimensions: Optional[int] = None,
        author: Optional[str] = "crewai",
        reason_prefix: str = "",
    ) -> None:
        self._store = RecordStore(
            db, model=model, dimensions=dimensions, author=author, reason_prefix=reason_prefix
        )

    @classmethod
    def _over(cls, store: RecordStore) -> "TiramemsuStorage":
        self = cls.__new__(cls)
        self._store = store
        return self

    @property
    def records(self) -> RecordStore:
        """The shared record store underneath (history, tags, unembedded content)."""
        return self._store

    @property
    def read_only(self) -> bool:
        return self._store.read_only

    def as_of(self, *, tx: Optional[int] = None, tag: Optional[str] = None) -> "TiramemsuStorage":
        """A read-only backend over the memory as of transaction *tx* or tag *tag*."""
        return self._over(self._store.as_of(tx=tx, tag=tag))

    def unembedded(self) -> List[int]:
        """Content statements stored without a vector under the model."""
        return self._store.unembedded()

    # ------------------------------------------------------------------ writes

    # @tg: implements:: [[openspec:crewai-memory#StorageBackend protocol]]
    def save(self, records: List[MemoryRecord]) -> None:
        self._store.check_writable()
        try:
            self._store.save([_to_record(r) for r in records])
        except DimensionError as e:
            raise EmbeddingDimensionMismatchError(e.expected, e.got) from e

    def delete(
        self,
        scope_prefix: Optional[str] = None,
        categories: Optional[List[str]] = None,
        record_ids: Optional[List[str]] = None,
        older_than: Optional[datetime] = None,
        metadata_filter: Optional[Dict[str, Any]] = None,
    ) -> int:
        self._store.check_writable()
        if record_ids is not None:
            candidates = [r for r in (self._store.get(i) for i in record_ids) if r is not None]
            candidates = [r for r in candidates if in_scope(r.scope, scope_prefix)]
        else:
            candidates = self._store.records(scope_prefix)
        cutoff = utc(older_than) if older_than is not None else None
        chosen = [
            r.id
            for r in candidates
            if _matches(r, categories, metadata_filter)
            and (cutoff is None or (r.created_at is not None and utc(r.created_at) < cutoff))
        ]
        reason = describe(
            "delete",
            {
                "record_ids": record_ids,
                "scope": scope_prefix,
                "categories": categories,
                "older_than": older_than,
                "metadata": metadata_filter,
            },
        )
        return self._store.delete(chosen, reason)

    # @tg: implements:: [[openspec:crewai-memory#Update supersedes]]
    def update(self, record: MemoryRecord) -> None:
        """Supersede each changed field; nothing is written when nothing changed. The
        ``tiramemsu`` evidence a search put in ``metadata`` is dropped, not stored.
        Raises ``KeyError`` for an unknown id."""
        self._store.check_writable()
        try:
            self._store.update(_to_record(record))
        except DimensionError as e:
            raise EmbeddingDimensionMismatchError(e.expected, e.got) from e

    # @tg: implements:: [[openspec:crewai-memory#Access time is volatile]]
    def touch_records(self, record_ids: List[str]) -> None:
        """CrewAI calls this after a recall: ``last_accessed`` becomes a volatile value,
        with no statement and no history."""
        self._store.touch(record_ids, datetime.now(timezone.utc))

    def reset(self, scope_prefix: Optional[str] = None) -> None:
        self._store.check_writable()
        scope = norm_scope(scope_prefix)
        ids = [r.id for r in self._store.records(scope_prefix)]
        self._store.delete(ids, f"reset {scope}")

    # ------------------------------------------------------------------- reads

    # @tg: implements:: [[openspec:crewai-memory#Vector search within a scope]]
    def search(
        self,
        query_embedding: List[float],
        scope_prefix: Optional[str] = None,
        categories: Optional[List[str]] = None,
        metadata_filter: Optional[Dict[str, Any]] = None,
        limit: int = 10,
        min_score: float = 0.0,
    ) -> List[Tuple[MemoryRecord, float]]:
        """Exact vector search within the scope; the score is the store's similarity and
        ``metadata["tiramemsu"]`` holds the hit's evidence."""
        hits = self._store.search(
            query_embedding,
            scope_prefix=scope_prefix,
            limit=limit,
            min_score=min_score,
            accept=lambda r: _matches(r, categories, metadata_filter),
        )
        return [(_to_memory(rec, ev), ev.score) for rec, ev in hits]

    def get_record(self, record_id: str) -> Optional[MemoryRecord]:
        rec = self._store.get(record_id)
        return None if rec is None else _to_memory(rec)

    def list_records(
        self,
        scope_prefix: Optional[str] = None,
        limit: int = 200,
        offset: int = 0,
    ) -> List[MemoryRecord]:
        recs = self._store.records(scope_prefix)[offset : offset + limit]
        return [_to_memory(r) for r in recs]

    def get_scope_info(self, scope: str) -> ScopeInfo:
        path = norm_scope(scope)
        recs = self._store.records(path)
        times = [_naive(r.created_at) for r in recs if r.created_at is not None]
        return ScopeInfo(
            path=path,
            record_count=len(recs),
            categories=sorted({c for r in recs for c in r.categories}),
            oldest_record=min(times) if times else None,  # type: ignore[type-var]
            newest_record=max(times) if times else None,  # type: ignore[type-var]
            child_scopes=self.list_scopes(path),
        )

    def list_scopes(self, parent: str = "/") -> List[str]:
        base = norm_scope(parent)
        children = set()
        for path in self._store.scopes():
            if path == base or not in_scope(path, base):
                continue
            rest = path[len(base) :].lstrip("/") if base != "/" else path.lstrip("/")
            head = rest.split("/", 1)[0]
            children.add((base.rstrip("/") + "/" + head) if base != "/" else "/" + head)
        return sorted(children)

    def list_categories(self, scope_prefix: Optional[str] = None) -> Dict[str, int]:
        counts: Dict[str, int] = {}
        for r in self._store.records(scope_prefix):
            for c in r.categories:
                counts[c] = counts.get(c, 0) + 1
        return dict(sorted(counts.items()))

    def count(self, scope_prefix: Optional[str] = None) -> int:
        return len(self._store.records(scope_prefix))

    # ------------------------------------------------------------------- async

    async def asave(self, records: List[MemoryRecord]) -> None:
        await asyncio.to_thread(self.save, records)

    async def asearch(
        self,
        query_embedding: List[float],
        scope_prefix: Optional[str] = None,
        categories: Optional[List[str]] = None,
        metadata_filter: Optional[Dict[str, Any]] = None,
        limit: int = 10,
        min_score: float = 0.0,
    ) -> List[Tuple[MemoryRecord, float]]:
        return await asyncio.to_thread(
            self.search, query_embedding, scope_prefix, categories, metadata_filter, limit, min_score
        )

    async def adelete(
        self,
        scope_prefix: Optional[str] = None,
        categories: Optional[List[str]] = None,
        record_ids: Optional[List[str]] = None,
        older_than: Optional[datetime] = None,
        metadata_filter: Optional[Dict[str, Any]] = None,
    ) -> int:
        return await asyncio.to_thread(
            self.delete, scope_prefix, categories, record_ids, older_than, metadata_filter
        )


# @tg: implements:: [[openspec:crewai-memory#Storage spec string]]
def register(**defaults: Any) -> None:
    """Route ``Memory(storage="tiramemsu:<path>")`` to :class:`TiramemsuStorage` on that
    path, with *defaults* as its keyword arguments. Every other spec is left to CrewAI.
    This sets CrewAI's process-wide storage factory, replacing any other one."""

    def factory(spec: str) -> Optional[TiramemsuStorage]:
        if not spec.startswith(SPEC_PREFIX):
            return None
        return TiramemsuStorage(spec[len(SPEC_PREFIX) :], **defaults)

    set_memory_storage_factory(factory)


def unregister() -> None:
    """Restore CrewAI's built-in storage selection."""
    set_memory_storage_factory(None)


__all__: Sequence[str] = ["SPEC_PREFIX", "TiramemsuStorage", "register", "unregister"]
