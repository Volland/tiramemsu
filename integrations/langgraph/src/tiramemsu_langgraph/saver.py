"""``TiramemsuSaver``: a LangGraph ``BaseCheckpointSaver`` over a tiramemsu file.

A checkpoint is a node with its thread, namespace, id, parent, timestamp, metadata
(``rdf:JSON``) and its serialized body (versions and versions seen, without the
channel values).  Channel values are nodes per thread, namespace, channel and
version, written only when ``new_versions`` names them; pending writes are nodes
per task and index.  Each ``put`` and ``put_writes`` is one transaction, and the
checkpoint's transaction number is the moment :meth:`TiramemsuSaver.store_view`
reads the store at.  Deletes retract; nothing is deleted.
"""

from __future__ import annotations

import asyncio
import builtins
import json
import random
from collections.abc import AsyncIterator, Iterator, Sequence
from typing import Any

from langchain_core.runnables import RunnableConfig
from langgraph.checkpoint.base import (
    WRITES_IDX_MAP,
    BaseCheckpointSaver,
    ChannelVersions,
    Checkpoint,
    CheckpointMetadata,
    CheckpointTuple,
    get_checkpoint_id,
    get_serializable_checkpoint_metadata,
    writes_sort_key,
)
from langgraph.checkpoint.serde.base import SerializerProtocol
from tiramemsu import Database, Iri, Literal, Statement, View

from . import _names as N
from ._graph import NodeDiff, apply_diff, file_id, node_diff, open_db, select, write_meta
from ._terms import b64_bytes, b64_term
from .store import TiramemsuStore

REASON_DELETE_THREAD = "langgraph delete_thread"
REASON_DELETE_FOR_RUNS = "langgraph delete_for_runs"
REASON_PRUNE = "langgraph prune"


def _s(term: Any) -> str:
    if isinstance(term, Literal):
        return term.lex
    if isinstance(term, Iri):
        return term.value
    return str(term)


def _fields(stmts: list[Statement]) -> dict[str, Any]:
    return {st.p.value: st.o for st in stmts if isinstance(st.p, Iri)}


class TiramemsuSaver(BaseCheckpointSaver[str]):
    """A LangGraph checkpointer whose checkpoints are statements in a tiramemsu
    file, ideally the same file as the :class:`TiramemsuStore`, so a checkpoint
    reads the store as it was (:meth:`store_view`)."""

    # @tg: implements:: [[openspec:langgraph-checkpointer#Package implements BaseCheckpointSaver]]
    def __init__(
        self,
        db: Database | str,
        *,
        serde: SerializerProtocol | None = None,
        author: str | None = None,
        source: str | None = None,
    ) -> None:
        super().__init__(serde=serde)
        self._db, self.path = open_db(db)
        self._author = None if author is None else N.name_iri(N.AGENT, author)
        self._source = None if source is None else N.name_iri(N.SOURCE, source)

    # ------------------------------------------------------------------ helpers

    def _sparql(self, view: View, q: str) -> builtins.list[dict[str, Any]]:
        return select(view, q)

    def _ckpts(self, view: View, thread_id: str | None) -> list[tuple[str, str, str]]:
        """``(thread, ns, id)`` of every live checkpoint, of one thread or all."""
        if thread_id is None:
            q = f"SELECT ?c WHERE {{ ?c <{N.P_ID}> ?id }}"
        else:
            q = f"SELECT ?c WHERE {{ ?c <{N.P_IN_THREAD}> <{N.thread_iri(thread_id)}> . ?c <{N.P_ID}> ?id }}"
        out = []
        for row in self._sparql(view, q):
            c = row.get("c")
            parsed = N.ckpt_of_iri(c.value) if isinstance(c, Iri) else None
            if parsed is not None:
                out.append(parsed)
        return out

    def _writes_of(self, view: View, c_iri: str) -> dict[str, dict[str, Any]]:
        q = f"SELECT ?w ?p ?o WHERE {{ ?w <{N.P_CHECKPOINT}> <{c_iri}> . ?w ?p ?o }}"
        out: dict[str, dict[str, Any]] = {}
        for row in self._sparql(view, q):
            w, p = row.get("w"), row.get("p")
            if isinstance(w, Iri) and isinstance(p, Iri):
                out.setdefault(w.value, {})[p.value] = row["o"]
        return out

    def _blobs(self, view: View, iris: list[str]) -> dict[str, tuple[str, bytes]]:
        out: dict[str, tuple[str, bytes]] = {}
        for i in range(0, len(iris), 200):
            values = " ".join(f"<{b}>" for b in iris[i : i + 200])
            q = f"SELECT ?b ?t ?d WHERE {{ VALUES ?b {{ {values} }} ?b <{N.P_TYPE}> ?t ; <{N.P_BYTES}> ?d }}"
            for row in self._sparql(view, q):
                b = row.get("b")
                if isinstance(b, Iri):
                    out[b.value] = (_s(row["t"]), b64_bytes(row["d"]))
        return out

    def _body(self, f: dict[str, Any]) -> dict[str, Any]:
        return dict(self.serde.loads_typed((_s(f[N.P_TYPE]), b64_bytes(f[N.P_BYTES]))))

    def _metadata(self, f: dict[str, Any]) -> CheckpointMetadata:
        raw = f.get(N.P_METADATA)
        meta: CheckpointMetadata = json.loads(_s(raw)) if raw is not None else {}
        return meta

    def _config(self, thread_id: str, ns: str, cid: str) -> RunnableConfig:
        return {"configurable": {"thread_id": thread_id, "checkpoint_ns": ns, "checkpoint_id": cid}}

    def _tuple(
        self, view: View, thread_id: str, ns: str, cid: str, config: RunnableConfig | None = None
    ) -> CheckpointTuple | None:
        c_iri = N.ckpt_iri(thread_id, ns, cid)
        f = _fields(view.triples(s=Iri(c_iri)))
        if N.P_ID not in f:
            return None
        body = self._body(f)
        versions: ChannelVersions = body.get("channel_versions", {})
        iris = {k: N.blob_iri(thread_id, ns, k, v) for k, v in versions.items()}
        blobs = self._blobs(view, list(iris.values()))
        values: dict[str, Any] = {}
        for k, b in iris.items():
            got = blobs.get(b)
            if got is not None and got[0] != "empty":
                values[k] = self.serde.loads_typed(got)
        writes = []
        for wf in self._writes_of(view, c_iri).values():
            task, path = _s(wf.get(N.P_TASK, "")), _s(wf.get(N.P_TASK_PATH, ""))
            idx = int(_s(wf.get(N.P_IDX, 0)))
            writes.append(
                (
                    writes_sort_key(path, task, idx),
                    (task, _s(wf[N.P_CHANNEL]), self.serde.loads_typed((_s(wf[N.P_TYPE]), b64_bytes(wf[N.P_BYTES])))),
                )
            )
        writes.sort(key=lambda w: w[0])
        parent = f.get(N.P_PARENT)
        checkpoint: Checkpoint = {**body, "channel_values": values}  # type: ignore[typeddict-item]
        return CheckpointTuple(
            config=config if config is not None else self._config(thread_id, ns, cid),
            checkpoint=checkpoint,
            metadata=self._metadata(f),
            parent_config=None if parent is None else self._config(thread_id, ns, _s(parent)),
            pending_writes=[w for _, w in writes],
        )

    def _transact(
        self, diffs: list[NodeDiff], reason: str | None = None
    ) -> int | None:
        """Write *diffs* in one transaction, or nothing when all are empty."""
        live = [d for d in diffs if not d.empty()]
        if not live:
            return None
        with self._db.transact() as tx:
            write_meta(tx, self._author, self._source, reason)
            for d in live:
                apply_diff(tx, d)
        assert tx.report is not None
        return tx.report.t

    def _retract_nodes(self, nodes: Sequence[str], reason: str) -> None:
        """Retract every live statement of *nodes* in one transaction with *reason*."""
        nodes = sorted(set(nodes))
        if not nodes:
            return
        with self._db.transact() as tx:
            write_meta(tx, self._author, self._source, reason)
            for n in nodes:
                tx.retract_matching(s=Iri(n))

    def _thread_nodes(self, view: View, thread_id: str) -> list[str]:
        q = f"SELECT ?x WHERE {{ ?x <{N.P_IN_THREAD}> <{N.thread_iri(thread_id)}> }}"
        return [row["x"].value for row in self._sparql(view, q) if isinstance(row.get("x"), Iri)]

    # ---------------------------------------------------------------------- reads

    def get_tuple(self, config: RunnableConfig) -> CheckpointTuple | None:
        conf = config["configurable"]
        thread_id = str(conf["thread_id"])
        ns = str(conf.get("checkpoint_ns", ""))
        view = self._db.now()
        cid = get_checkpoint_id(config)
        if cid:
            return self._tuple(view, thread_id, ns, cid, config)
        ids = [c for t, n, c in self._ckpts(view, thread_id) if n == ns]
        if not ids:
            return None
        return self._tuple(view, thread_id, ns, max(ids))

    def list(
        self,
        config: RunnableConfig | None,
        *,
        filter: dict[str, Any] | None = None,
        before: RunnableConfig | None = None,
        limit: int | None = None,
    ) -> Iterator[CheckpointTuple]:
        view = self._db.now()
        conf = (config or {}).get("configurable", {})
        thread_id = conf.get("thread_id") if config else None
        ns = conf.get("checkpoint_ns") if config else None
        cid = get_checkpoint_id(config) if config else None
        before_id = get_checkpoint_id(before) if before else None
        rows = self._ckpts(view, None if thread_id is None else str(thread_id))
        rows.sort(key=lambda r: (r[2], r[0], r[1]), reverse=True)
        count = 0
        for t, n, c in rows:
            if ns is not None and n != ns:
                continue
            if cid and c != cid:
                continue
            if before_id and c >= before_id:
                continue
            if filter:
                meta = self._metadata(_fields(view.triples(s=Iri(N.ckpt_iri(t, n, c)))))
                if not all(meta.get(k) == v for k, v in filter.items()):
                    continue
            if limit is not None and count >= limit:
                break
            tup = self._tuple(view, t, n, c)
            if tup is not None:
                count += 1
                yield tup

    # --------------------------------------------------------------------- writes

    # @tg: implements:: [[openspec:langgraph-checkpointer#Checkpoints are statements in one transaction]]
    def put(
        self,
        config: RunnableConfig,
        checkpoint: Checkpoint,
        metadata: CheckpointMetadata,
        new_versions: ChannelVersions,
    ) -> RunnableConfig:
        """The checkpoint, its metadata, its parent link and the channel values whose
        versions are new, in one transaction."""
        conf = config["configurable"]
        thread_id = str(conf["thread_id"])
        ns = str(conf.get("checkpoint_ns", ""))
        parent = conf.get("checkpoint_id")
        c = checkpoint.copy()
        values: dict[str, Any] = c.pop("channel_values")  # type: ignore[misc]
        body_type, body = self.serde.dumps_typed(c)
        meta = get_serializable_checkpoint_metadata(config, metadata)
        thread = Iri(N.thread_iri(thread_id))
        view = self._db.now()
        c_iri = N.ckpt_iri(thread_id, ns, checkpoint["id"])
        desired: dict[str, Any] = {
            N.P_IN_THREAD: thread,
            N.P_NS: ns,
            N.P_ID: checkpoint["id"],
            N.P_TS: checkpoint["ts"],
            N.P_METADATA: Literal(json.dumps(meta, ensure_ascii=False, default=str), datatype=N.RDF_JSON),
            N.P_TYPE: body_type,
            N.P_BYTES: b64_term(body),
        }
        if parent:
            desired[N.P_PARENT] = str(parent)
        diffs = [node_diff(c_iri, view.triples(s=Iri(c_iri)), desired)]
        for k, ver in new_versions.items():
            b_iri = N.blob_iri(thread_id, ns, k, ver)
            typ, data = self.serde.dumps_typed(values[k]) if k in values else ("empty", b"")
            want = {N.P_IN_THREAD: thread, N.P_CHANNEL: k, N.P_TYPE: typ, N.P_BYTES: b64_term(data)}
            diffs.append(node_diff(b_iri, view.triples(s=Iri(b_iri)), want))
        self._transact(diffs)
        return self._config(thread_id, ns, checkpoint["id"])

    def put_writes(
        self,
        config: RunnableConfig,
        writes: Sequence[tuple[str, Any]],
        task_id: str,
        task_path: str = "",
    ) -> None:
        """A task's pending writes in one transaction.  A regular write already
        stored is kept; a special write (error, interrupt, ...) replaces its value."""
        conf = config["configurable"]
        thread_id = str(conf["thread_id"])
        ns = str(conf.get("checkpoint_ns", ""))
        cid = str(conf["checkpoint_id"])
        c_iri = N.ckpt_iri(thread_id, ns, cid)
        thread = Iri(N.thread_iri(thread_id))
        view = self._db.now()
        diffs: builtins.list[NodeDiff] = []
        for i, (channel, value) in enumerate(writes):
            idx = WRITES_IDX_MAP.get(channel, i)
            w_iri = N.write_iri(thread_id, ns, cid, task_id, idx)
            live = view.triples(s=Iri(w_iri))
            if idx >= 0 and live:
                continue
            typ, data = self.serde.dumps_typed(value)
            want = {
                N.P_CHECKPOINT: Iri(c_iri),
                N.P_IN_THREAD: thread,
                N.P_TASK: task_id,
                N.P_TASK_PATH: task_path,
                N.P_IDX: idx,
                N.P_CHANNEL: channel,
                N.P_TYPE: typ,
                N.P_BYTES: b64_term(data),
            }
            diffs.append(node_diff(w_iri, live, want))
        self._transact(diffs)

    # ------------------------------------------------------------------- deletes

    # @tg: implements:: [[openspec:langgraph-checkpointer#Thread deletion retracts]]
    def delete_thread(self, thread_id: str) -> None:
        """Retract every checkpoint, channel value and write of the thread, with
        reason ``langgraph delete_thread``.  They stay in history."""
        self._retract_nodes(self._thread_nodes(self._db.now(), str(thread_id)), REASON_DELETE_THREAD)

    def delete_for_runs(self, run_ids: Sequence[str]) -> None:
        """Retract the checkpoints written by *run_ids* and their writes, with
        reason ``langgraph delete_for_runs``; channel values no live checkpoint
        uses any more go too."""
        runs = {str(r) for r in run_ids}
        if not runs:
            return
        view = self._db.now()
        doomed: builtins.list[str] = []
        threads: set[str] = set()
        for t, n, c in self._ckpts(view, None):
            c_iri = N.ckpt_iri(t, n, c)
            meta = self._metadata(_fields(view.triples(s=Iri(c_iri))))
            if str(meta.get("run_id")) in runs:
                doomed.append(c_iri)
                doomed.extend(self._writes_of(view, c_iri))
                threads.add(t)
        for t in threads:
            doomed.extend(self._orphan_blobs(view, t, set(doomed)))
        self._retract_nodes(doomed, REASON_DELETE_FOR_RUNS)

    def _orphan_blobs(self, view: View, thread_id: str, dropped: set[str]) -> builtins.list[str]:
        """Channel values of the thread that no checkpoint outside *dropped* uses."""
        used: set[str] = set()
        for t, n, c in self._ckpts(view, thread_id):
            c_iri = N.ckpt_iri(t, n, c)
            if c_iri in dropped:
                continue
            body = self._body(_fields(view.triples(s=Iri(c_iri))))
            for k, v in body.get("channel_versions", {}).items():
                used.add(N.blob_iri(t, n, k, v))
        return [x for x in self._thread_nodes(view, thread_id) if x.startswith(N.BLOB) and x not in used]

    def prune(self, thread_ids: Sequence[str], *, strategy: str = "keep_latest") -> None:
        """``"delete"`` retracts the threads; ``"keep_latest"`` keeps, per
        namespace, the latest checkpoint and every ancestor and write its delta
        channels need, and retracts the rest.  Reason ``langgraph prune``."""
        if strategy not in ("keep_latest", "delete"):
            raise ValueError(f"Unknown prune strategy: {strategy}")
        view = self._db.now()
        doomed: builtins.list[str] = []
        for thread_id in thread_ids:
            thread_id = str(thread_id)
            nodes = self._thread_nodes(view, thread_id)
            if strategy == "delete":
                doomed.extend(nodes)
                continue
            keep = self._keep_latest(view, thread_id)
            dropped = {
                N.ckpt_iri(t, n, c) for t, n, c in self._ckpts(view, thread_id)
            } - keep
            for c_iri in dropped:
                doomed.append(c_iri)
                doomed.extend(self._writes_of(view, c_iri))
            doomed.extend(self._orphan_blobs(view, thread_id, dropped))
        self._retract_nodes(doomed, REASON_PRUNE)

    def _keep_latest(self, view: View, thread_id: str) -> set[str]:
        """Per namespace, the latest checkpoint plus the ancestors back to one whose
        stored values seed every delta channel the latest names."""
        latest: dict[str, str] = {}
        for _, n, c in self._ckpts(view, thread_id):
            if n not in latest or c > latest[n]:
                latest[n] = c
        keep: set[str] = set()
        for n, c in latest.items():
            c_iri = N.ckpt_iri(thread_id, n, c)
            keep.add(c_iri)
            f = _fields(view.triples(s=Iri(c_iri)))
            counters = self._metadata(f).get("counters_since_delta_snapshot") or {}
            remaining = set(counters)
            parent = f.get(N.P_PARENT)
            while remaining and parent is not None:
                p_iri = N.ckpt_iri(thread_id, n, _s(parent))
                pf = _fields(view.triples(s=Iri(p_iri)))
                if N.P_ID not in pf:
                    break
                keep.add(p_iri)
                versions = self._body(pf).get("channel_versions", {})
                stored = self._blobs(
                    view, [N.blob_iri(thread_id, n, ch, versions[ch]) for ch in remaining if ch in versions]
                )
                for ch in list(remaining):
                    b = stored.get(N.blob_iri(thread_id, n, ch, versions.get(ch, "")))
                    if b is not None and b[0] != "empty":
                        remaining.discard(ch)
                parent = pf.get(N.P_PARENT)
        return keep

    # @tg: implements:: [[openspec:langgraph-checkpointer#Copying a thread copies its checkpoint tree]]
    def copy_thread(self, source_thread_id: str, target_thread_id: str) -> None:
        """Copy every live checkpoint, channel value and write of the source thread
        to the target, parent links included, in one transaction."""
        src, dst = str(source_thread_id), str(target_thread_id)
        view = self._db.now()
        src_seg, dst_seg = N.enc(src), N.enc(dst)
        src_thread, dst_thread = N.thread_iri(src), N.thread_iri(dst)

        def move(iri: str) -> str:
            for prefix in (N.CKPT, N.BLOB, N.WRITE):
                if iri.startswith(prefix + src_seg + "/"):
                    return prefix + dst_seg + iri[len(prefix) + len(src_seg) :]
            return dst_thread if iri == src_thread else iri

        diffs: builtins.list[NodeDiff] = []
        for node in self._thread_nodes(view, src):
            desired: dict[str, Any] = {}
            for p, o in _fields(view.triples(s=Iri(node))).items():
                desired[p] = Iri(move(o.value)) if isinstance(o, Iri) else o
            target = move(node)
            diffs.append(node_diff(target, view.triples(s=Iri(target)), desired))
        self._transact(diffs)

    # ---------------------------------------------------------- the store at a step

    def checkpoint_tx(self, config: RunnableConfig) -> int:
        """The transaction number that wrote the checkpoint *config* names (the
        thread's latest when it names none)."""
        tup = self.get_tuple(config)
        if tup is None:
            raise ValueError(f"no checkpoint for {config.get('configurable')}")
        conf = tup.config["configurable"]
        c_iri = N.ckpt_iri(str(conf["thread_id"]), str(conf.get("checkpoint_ns", "")), str(conf["checkpoint_id"]))
        rows = self._db.now().triples(s=Iri(c_iri), p=Iri(N.P_ID))
        return min(st.t_add for st in rows)

    # @tg: implements:: [[openspec:langgraph-checkpointer#A checkpoint reads the store as it was]]
    def store_view(self, config: RunnableConfig, store: TiramemsuStore | None = None) -> TiramemsuStore:
        """A read-only store as of the transaction that wrote the checkpoint.  With
        *store*, it must be on this saver's file (``ValueError`` otherwise) and its
        index settings are kept; without, a plain store on this file is used."""
        t = self.checkpoint_tx(config)
        if store is None:
            return TiramemsuStore(self._db).as_of(t)
        if not store._same_file(self._db):
            raise ValueError(
                f"store_view needs the store and the saver on one file: store file {store.file()!r}, "
                f"saver file {self.file()!r}"
            )
        return store.as_of(t)

    def tag(self, config: RunnableConfig, name: str) -> int:
        """Write tiramemsu tag *name* for the checkpoint's transaction; returns it."""
        t = self.checkpoint_tx(config)
        with self._db.transact() as tx:
            tx.tag(name, at=t)
        return t

    def file(self) -> str:
        """The file's path when known, else its identity."""
        return self.path or file_id(self._db)

    # ------------------------------------------------------------------- versions

    def get_next_version(self, current: str | None, channel: None) -> str:
        if current is None:
            current_v = 0
        elif isinstance(current, int):
            current_v = current
        else:
            current_v = int(current.split(".")[0])
        return f"{current_v + 1:032}.{random.random():016}"

    # ---------------------------------------------------------------------- async

    async def aget_tuple(self, config: RunnableConfig) -> CheckpointTuple | None:
        return await asyncio.to_thread(self.get_tuple, config)

    async def alist(
        self,
        config: RunnableConfig | None,
        *,
        filter: dict[str, Any] | None = None,
        before: RunnableConfig | None = None,
        limit: int | None = None,
    ) -> AsyncIterator[CheckpointTuple]:
        items = await asyncio.to_thread(
            lambda: list(self.list(config, filter=filter, before=before, limit=limit))
        )
        for item in items:
            yield item

    async def aput(
        self,
        config: RunnableConfig,
        checkpoint: Checkpoint,
        metadata: CheckpointMetadata,
        new_versions: ChannelVersions,
    ) -> RunnableConfig:
        return await asyncio.to_thread(self.put, config, checkpoint, metadata, new_versions)

    async def aput_writes(
        self,
        config: RunnableConfig,
        writes: Sequence[tuple[str, Any]],
        task_id: str,
        task_path: str = "",
    ) -> None:
        await asyncio.to_thread(self.put_writes, config, writes, task_id, task_path)

    async def adelete_thread(self, thread_id: str) -> None:
        await asyncio.to_thread(self.delete_thread, thread_id)

    async def adelete_for_runs(self, run_ids: Sequence[str]) -> None:
        await asyncio.to_thread(self.delete_for_runs, run_ids)

    async def acopy_thread(self, source_thread_id: str, target_thread_id: str) -> None:
        await asyncio.to_thread(self.copy_thread, source_thread_id, target_thread_id)

    async def aprune(self, thread_ids: Sequence[str], *, strategy: str = "keep_latest") -> None:
        await asyncio.to_thread(self.prune, thread_ids, strategy=strategy)


__all__ = [
    "REASON_DELETE_FOR_RUNS",
    "REASON_DELETE_THREAD",
    "REASON_PRUNE",
    "TiramemsuSaver",
]

