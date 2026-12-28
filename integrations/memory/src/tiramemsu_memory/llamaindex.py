"""LlamaIndex memory on tiramemsu.

``TiramemsuChatStore`` is the short-term chat store of ``Memory.from_defaults(chat_store=...)``:
every message is a node, deletes are retractions with a reason and archiving supersedes a
status. ``TiramemsuMemoryBlock`` is a long-term block for ``memory_blocks=[...]``: it stores
the messages LlamaIndex flushes and recalls them with the store's evidence.
"""

from __future__ import annotations

import asyncio
import inspect
import uuid
from datetime import datetime, timezone
from typing import Any, Callable, Dict, List, Optional, Sequence

from llama_index.core.base.embeddings.base import BaseEmbedding
from llama_index.core.base.llms.types import ChatMessage, TextBlock
from llama_index.core.bridge.pydantic import ConfigDict, Field, PrivateAttr
from llama_index.core.memory.memory import BaseMemoryBlock
from llama_index.core.storage.chat_store.base_db import AsyncDBChatStore, MessageStatus
from tiramemsu import Database, Iri, TxBuilder

from .records import (
    BASE,
    DEFAULT_MODEL,
    SYS_AUTHOR,
    SYS_REASON,
    Evidence,
    Record,
    RecordStore,
    enc,
    from_term,
    ms_to_datetime,
    open_db,
    to_term,
)

MESSAGE = BASE + "message:"
CHAT = BASE + "chat:"
P_KEY = Iri(BASE + "chat/key")
P_POSITION = Iri(BASE + "chat/position")
P_ROLE = Iri(BASE + "chat/role")
P_TEXT = Iri(BASE + "chat/content")
P_KWARGS = Iri(BASE + "chat/kwargs")
P_BLOCKS = Iri(BASE + "chat/blocks")
P_STATUS = Iri(BASE + "chat/status")


def message_iri(key: str, position: int) -> Iri:
    return Iri(MESSAGE + enc(key) + "/" + str(position))


def chat_graph(key: str) -> Iri:
    return Iri(CHAT + enc(key))


def _position_of(node: Iri) -> int:
    return int(node.value.rsplit("/", 1)[1])


class _Message:
    __slots__ = ("node", "position", "status", "status_eid", "message")

    def __init__(self, node: Iri, position: int, status: str, status_eid: int, message: ChatMessage) -> None:
        self.node = node
        self.position = position
        self.status = status
        self.status_eid = status_eid
        self.message = message


class TiramemsuChatStore(AsyncDBChatStore):
    """A LlamaIndex ``AsyncDBChatStore`` over one tiramemsu file.

    Each message is the node ``urn:tiramemsu:memory:message:<key>/<position>`` with its
    key, position, role, text, additional kwargs (JSON), non-text blocks (JSON) and
    status, all members of the session's graph. ``delete_message`` takes the position
    as its id. Removing messages retracts them in a transaction that records
    ``sys:reason`` and ``sys:author``; they stay in the history view."""

    model_config = ConfigDict(arbitrary_types_allowed=True)

    author: Optional[str] = Field(default="llamaindex", description="sys:author of every write.")
    reason_prefix: str = Field(default="", description="Prefix of every sys:reason.")
    _db: Database = PrivateAttr()
    _as_of: Optional[Dict[str, Any]] = PrivateAttr(default=None)

    def __init__(self, db: "Database | str", **data: Any) -> None:
        super().__init__(**data)
        self._db = open_db(db)

    @classmethod
    def class_name(cls) -> str:
        return "TiramemsuChatStore"

    # ------------------------------------------------------------------ views

    def as_of(self, *, tx: Optional[int] = None, tag: Optional[str] = None) -> "TiramemsuChatStore":
        """A read-only chat store over the as-of view at transaction *tx* or tag *tag*."""
        if (tx is None) == (tag is None):
            raise ValueError("give exactly one of tx and tag")
        copy = TiramemsuChatStore(self._db, author=self.author, reason_prefix=self.reason_prefix)
        copy._as_of = {"tx": tx} if tx is not None else {"tag": tag}
        return copy

    @property
    def db(self) -> Database:
        return self._db

    def _view(self) -> Any:
        return self._db.as_of(**self._as_of) if self._as_of is not None else self._db.now()

    def _check_writable(self) -> None:
        if self._as_of is not None:
            raise PermissionError(f"this chat store reads the past ({self._as_of}); it refuses writes")

    # ------------------------------------------------------------------ reads

    def _decode(self, view: Any, node: Iri) -> Optional[_Message]:
        sts = {st.p.value: st for st in view.triples(s=node)}
        if P_STATUS.value not in sts:
            return None
        role = str(sts[P_ROLE.value].o)
        text = str(sts[P_TEXT.value].o) if P_TEXT.value in sts else ""
        kwargs = from_term(sts[P_KWARGS.value].o) if P_KWARGS.value in sts else {}
        if P_BLOCKS.value in sts:
            msg = ChatMessage.model_validate(
                {"role": role, "blocks": from_term(sts[P_BLOCKS.value].o), "additional_kwargs": kwargs}
            )
        else:
            msg = ChatMessage(role=role, content=text, additional_kwargs=kwargs)
        status = sts[P_STATUS.value]
        return _Message(node, _position_of(node), str(status.o), status.eid, msg)

    def _messages(self, key: str, status: Optional[MessageStatus]) -> List[_Message]:
        view = self._view()
        out = []
        for st in view.triples(p=P_KEY, o=key):
            m = self._decode(view, st.s)
            if m is not None and (status is None or m.status == status.value):
                out.append(m)
        out.sort(key=lambda m: m.position)
        return out

    # @tg: implements:: [[openspec:llamaindex-memory#Chat store keeps every message]]
    def get_messages_sync(
        self,
        key: str,
        status: Optional[MessageStatus] = MessageStatus.ACTIVE,
        limit: Optional[int] = None,
        offset: Optional[int] = None,
    ) -> List[ChatMessage]:
        msgs = self._messages(key, status)[offset or 0 :]
        if limit is not None:
            msgs = msgs[:limit]
        return [m.message for m in msgs]

    async def get_messages(
        self,
        key: str,
        status: Optional[MessageStatus] = MessageStatus.ACTIVE,
        limit: Optional[int] = None,
        offset: Optional[int] = None,
    ) -> List[ChatMessage]:
        return await asyncio.to_thread(self.get_messages_sync, key, status, limit, offset)

    async def count_messages(
        self,
        key: str,
        status: Optional[MessageStatus] = MessageStatus.ACTIVE,
    ) -> int:
        return len(await asyncio.to_thread(self._messages, key, status))

    def get_keys_sync(self) -> List[str]:
        return sorted({str(st.o) for st in self._view().triples(p=P_KEY)})

    async def get_keys(self) -> List[str]:
        return await asyncio.to_thread(self.get_keys_sync)

    # ----------------------------------------------------------------- writes

    def _next_position(self, key: str) -> int:
        seen = [_position_of(st.s) for st in self._db.history().triples(p=P_KEY, o=key)]
        return max(seen, default=0) + 1

    def _meta(self, tx: TxBuilder, reason: Optional[str]) -> None:
        if self.author is not None:
            tx.meta(SYS_AUTHOR, self.author)
        if reason is not None:
            tx.meta(SYS_REASON, self.reason_prefix + reason)

    def _write(self, tx: TxBuilder, key: str, position: int, message: ChatMessage, status: str) -> None:
        node = message_iri(key, position)
        graph = chat_graph(key)
        data = message.model_dump(mode="json")
        fields: List[Any] = [
            (P_KEY, key),
            (P_POSITION, position),
            (P_ROLE, str(data["role"])),
            (P_TEXT, message.content or ""),
            (P_STATUS, status),
        ]
        if data.get("additional_kwargs"):
            fields.append((P_KWARGS, to_term(data["additional_kwargs"])))
        if any(not isinstance(b, TextBlock) for b in message.blocks):
            fields.append((P_BLOCKS, to_term(data["blocks"])))
        for p, o in fields:
            tx.add_to_graph(tx.assert_(node, p, o), graph)

    def add_messages_sync(
        self, key: str, messages: List[ChatMessage], status: MessageStatus = MessageStatus.ACTIVE
    ) -> None:
        self._check_writable()
        if not messages:
            return
        start = self._next_position(key)
        with self._db.transact() as tx:
            self._meta(tx, None)
            for i, msg in enumerate(messages):
                self._write(tx, key, start + i, msg, status.value)

    async def add_message(
        self, key: str, message: ChatMessage, status: MessageStatus = MessageStatus.ACTIVE
    ) -> None:
        await asyncio.to_thread(self.add_messages_sync, key, [message], status)

    async def add_messages(
        self, key: str, messages: List[ChatMessage], status: MessageStatus = MessageStatus.ACTIVE
    ) -> None:
        await asyncio.to_thread(self.add_messages_sync, key, messages, status)

    def _retract(self, msgs: Sequence[_Message], reason: str, tx: Optional[TxBuilder] = None) -> None:
        if not msgs:
            return
        if tx is not None:
            for m in msgs:
                tx.retract_matching(s=m.node)
            return
        with self._db.transact() as t:
            self._meta(t, reason)
            for m in msgs:
                t.retract_matching(s=m.node)

    def set_messages_sync(
        self, key: str, messages: List[ChatMessage], status: MessageStatus = MessageStatus.ACTIVE
    ) -> None:
        self._check_writable()
        old = self._messages(key, None)
        if not old and not messages:
            return
        start = self._next_position(key)
        with self._db.transact() as tx:
            self._meta(tx, f"set_messages {key}" if old else None)
            self._retract(old, "", tx)
            for i, msg in enumerate(messages):
                self._write(tx, key, start + i, msg, status.value)

    async def set_messages(
        self, key: str, messages: List[ChatMessage], status: MessageStatus = MessageStatus.ACTIVE
    ) -> None:
        await asyncio.to_thread(self.set_messages_sync, key, messages, status)

    def delete_message_sync(self, key: str, idx: int) -> Optional[ChatMessage]:
        self._check_writable()
        m = self._decode(self._db.now(), message_iri(key, idx))
        if m is None:
            return None
        self._retract([m], f"delete_message {key} {idx}")
        return m.message

    async def delete_message(self, key: str, idx: int) -> Optional[ChatMessage]:
        return await asyncio.to_thread(self.delete_message_sync, key, idx)

    def delete_messages_sync(self, key: str, status: Optional[MessageStatus] = None) -> None:
        self._check_writable()
        which = status.value if status is not None else "any"
        self._retract(self._messages(key, status), f"delete_messages {key} status={which}")

    async def delete_messages(self, key: str, status: Optional[MessageStatus] = None) -> None:
        await asyncio.to_thread(self.delete_messages_sync, key, status)

    def delete_oldest_messages_sync(self, key: str, n: int) -> List[ChatMessage]:
        self._check_writable()
        oldest = self._messages(key, MessageStatus.ACTIVE)[: max(n, 0)]
        self._retract(oldest, f"delete_oldest_messages {key} n={n}")
        return [m.message for m in oldest]

    async def delete_oldest_messages(self, key: str, n: int) -> List[ChatMessage]:
        return await asyncio.to_thread(self.delete_oldest_messages_sync, key, n)

    # @tg: implements:: [[openspec:llamaindex-memory#Archive is a status change]]
    def archive_oldest_messages_sync(self, key: str, n: int) -> List[ChatMessage]:
        """Supersede the status of the *n* oldest active messages with ``archived``."""
        self._check_writable()
        oldest = self._messages(key, MessageStatus.ACTIVE)[: max(n, 0)]
        if not oldest:
            return []
        graph = chat_graph(key)
        with self._db.transact() as tx:
            self._meta(tx, f"archive_oldest_messages {key} n={n}")
            for m in oldest:
                tx.add_to_graph(tx.supersede(m.status_eid, o=MessageStatus.ARCHIVED.value), graph)
        return [m.message for m in oldest]

    async def archive_oldest_messages(self, key: str, n: int) -> List[ChatMessage]:
        return await asyncio.to_thread(self.archive_oldest_messages_sync, key, n)


EmbedFn = Callable[[List[str]], Any]


def _text(message: ChatMessage) -> str:
    return (message.content or "").strip()


class TiramemsuMemoryBlock(BaseMemoryBlock[str]):
    """A long-term LlamaIndex memory block over tiramemsu.

    ``aget`` runs one hybrid recall in *scope* with the latest user message's text and,
    when *embed_fn* is set, its vector, and renders each hit with its evidence.
    ``aput`` stores each flushed message as a record whose content statement carries the
    session and role as layers (and ``confidence`` from the message's additional kwargs),
    or hands the messages to *writer* and stores nothing. *embed_fn* is a LlamaIndex
    ``BaseEmbedding`` or a callable from texts to vectors; the store never calls a model."""

    model_config = ConfigDict(arbitrary_types_allowed=True)

    name: str = Field(default="tiramemsu", description="The block's name.")
    description: Optional[str] = Field(
        default="Long-term memory recalled from tiramemsu, with each memory's provenance."
    )
    scope: str = Field(default="/llamaindex", description="Scope path of the block's records.")
    limit: int = Field(default=5, description="Hits per recall.")
    model: str = Field(default=DEFAULT_MODEL, description="Embedding model IRI.")
    dimensions: Optional[int] = Field(default=None, description="Vector size; the first vector sets it.")
    embed_fn: Optional[Any] = Field(default=None, description="BaseEmbedding or texts -> vectors.")
    writer: Optional[Callable[[List[ChatMessage]], Any]] = Field(
        default=None, description="Receives flushed messages instead of the block storing them."
    )
    tokenizer_fn: Optional[Callable[[str], List[Any]]] = Field(
        default=None, description="Tokenizer for truncation; LlamaIndex's default when unset."
    )
    author: Optional[str] = Field(default="llamaindex", description="sys:author of every write.")
    _store: RecordStore = PrivateAttr()

    def __init__(self, db: "Database | str", **data: Any) -> None:
        super().__init__(**data)
        database = open_db(db)
        database.enable_text_index()
        self._store = RecordStore(
            database, model=self.model, dimensions=self.dimensions, author=self.author
        )

    @property
    def records(self) -> RecordStore:
        """The shared record store underneath."""
        return self._store

    def as_of(self, *, tx: Optional[int] = None, tag: Optional[str] = None) -> "TiramemsuMemoryBlock":
        """A read-only block over the memory as of transaction *tx* or tag *tag*."""
        copy = self.model_copy()
        copy._store = self._store.as_of(tx=tx, tag=tag)
        return copy

    async def _embed(self, texts: List[str]) -> Optional[List[List[float]]]:
        f = self.embed_fn
        if f is None or not texts:
            return None
        if isinstance(f, BaseEmbedding):
            vectors: Any = await f.aget_text_embedding_batch(texts)
        else:
            vectors = f(texts)
            if inspect.isawaitable(vectors):
                vectors = await vectors
        return [[float(x) for x in v] for v in vectors]

    async def _embed_query(self, text: str) -> Optional[List[float]]:
        f = self.embed_fn
        if f is None:
            return None
        if isinstance(f, BaseEmbedding):
            return [float(x) for x in await f.aget_query_embedding(text)]
        vectors = await self._embed([text])
        return vectors[0] if vectors else None

    @staticmethod
    def render(record: Record, evidence: Evidence) -> str:
        """One hit as a line: the memory, then its source, confidence, confirmations and
        when it was recorded (UTC)."""
        confidence = "none" if evidence.confidence is None else f"{evidence.confidence:g}"
        when = ms_to_datetime(evidence.added_at).strftime("%Y-%m-%dT%H:%M:%SZ")
        return (
            f"- {record.content} (source: {record.source or 'unknown'}; confidence: {confidence}; "
            f"confirmations: {evidence.confirmations}; recorded: {when})"
        )

    # @tg: implements:: [[openspec:llamaindex-memory#Memory block recalls with evidence]]
    async def _aget(self, messages: Optional[List[ChatMessage]] = None, **block_kwargs: Any) -> str:
        query = next((_text(m) for m in reversed(messages or []) if m.role == "user" and _text(m)), "")
        if not query:
            return ""
        vector = await self._embed_query(query)
        hits = await asyncio.to_thread(
            self._store.recall, query, vector, scope_prefix=self.scope, limit=self.limit
        )
        return "\n".join(self.render(rec, ev) for rec, ev in hits)

    async def atruncate(self, content: str, tokens_to_truncate: int) -> Optional[str]:
        """Drop the lowest-ranked hits first until *tokens_to_truncate* tokens are gone."""
        if self.tokenizer_fn is not None:
            tokenize = self.tokenizer_fn
        else:
            from llama_index.core.utils import get_tokenizer

            tokenize = get_tokenizer()
        lines = content.split("\n") if content else []
        removed = 0
        while lines and removed < tokens_to_truncate:
            removed += len(tokenize(lines.pop()))
        return "\n".join(lines) or None

    # @tg: implements:: [[openspec:llamaindex-memory#Memory block stores flushed messages]]
    async def _aput(self, messages: List[ChatMessage]) -> None:
        self._store.check_writable()
        if self.writer is not None:
            result = self.writer(messages)
            if inspect.isawaitable(result):
                await result
            return
        kept = [m for m in messages if _text(m)]
        if not kept:
            return
        vectors = await self._embed([_text(m) for m in kept])
        now = datetime.now(timezone.utc)
        records = []
        for i, m in enumerate(kept):
            session = m.additional_kwargs.get("session_id")
            confidence = m.additional_kwargs.get("confidence")
            records.append(
                Record(
                    id=str(uuid.uuid4()),
                    content=_text(m),
                    scope=self.scope,
                    source=None if session is None else str(session),
                    created_at=now,
                    confidence=None if confidence is None else float(confidence),
                    layers={"session": session, "role": str(m.role.value)},
                    embedding=vectors[i] if vectors else None,
                )
            )
        await asyncio.to_thread(self._store.save, records)


__all__ = ["TiramemsuChatStore", "TiramemsuMemoryBlock", "chat_graph", "message_iri"]

