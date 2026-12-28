"""``ingest()``: sources in, a plan out, with every step recorded."""

from __future__ import annotations

import time
import uuid
from typing import Any, Optional, Sequence, Union

from tiramemsu import Database, Iri

from . import __version__
from .model import (
    Candidate,
    Embed,
    Model,
    Rejected,
    build_request,
    parse_response,
    request_hash,
    validate,
)
from .plan import IngestPlan, Observer, statement
from .resolve import Resolver
from .sources import Conversation, Document, Source, chunks, iso
from .vocab import DEFAULT_EMBEDDING_MODEL, DEFAULT_LABELS, Layers, Vocabulary


def _source_dict(src: Source) -> dict[str, Any]:
    if isinstance(src, Document):
        return {"kind": "document", "uri": src.uri, "text": src.text, "timestamp": iso(src.timestamp), "metadata": src.metadata}
    return {
        "kind": "conversation",
        "id": src.id,
        "messages": [
            {"id": m.id, "role": m.role, "speaker": m.speaker, "text": m.text, "timestamp": iso(m.timestamp)}
            for m in src.messages
        ],
    }


def _known(view: Any, text: str, vocabulary: Vocabulary, labels: Sequence[str], limit: int) -> list[str]:
    """Live facts about entities named in *text*, rendered with their eids for premises."""
    if limit <= 0:
        return []
    label_preds = [Iri(p) for p in labels]
    nodes: list[Any] = []
    for hit in view.text_search(text, mode="any", predicates=label_preds, limit=limit):
        if hit.s not in nodes:
            nodes.append(hit.s)

    def name(term: Any) -> str:
        for p in labels:
            rows = view.triples(s=term, p=Iri(p))
            if rows:
                return str(rows[0].o)
        return str(getattr(term, "value", term))

    out: list[str] = []
    for node in nodes:
        for pred in vocabulary.predicates:
            for st in view.triples(s=node, p=Iri(pred.iri)):
                out.append(f"[{st.eid}] {name(node)} | {pred.label} | {name(st.o) if pred.kind == 'entity' else st.o}")
                if len(out) >= limit:
                    return out
    return out


# @tg: implements:: [[openspec:memory-ingest#The caller supplies the model]]
def ingest(
    db: Database,
    sources: Union[Source, Sequence[Source]],
    *,
    llm: Model,
    vocabulary: Vocabulary,
    embed: Optional[Embed] = None,
    embedding_model: str = DEFAULT_EMBEDDING_MODEL,
    author: str = "tiramemsu-ingest",
    labels: Sequence[str] = DEFAULT_LABELS,
    layers: Layers = Layers(),
    threshold: float = 0.5,
    margin: float = 0.15,
    observers: Sequence[Observer] = (),
    run_id: Optional[str] = None,
    max_messages: int = 20,
    max_chars: int = 4000,
    known_facts: int = 20,
    prompt: Optional[str] = None,
) -> IngestPlan:
    """Extract candidate facts from *sources* with *llm*, resolve their entities against
    the now view, and plan the writes by rule. Commits nothing: the returned plan holds
    the items, the ops and their dry-run preview until :meth:`IngestPlan.apply`.

    *llm* receives a :class:`~tiramemsu_ingest.model.ModelRequest` per chunk and is the
    only model the package calls; *embed*, when given, embeds mentions for vector
    resolution and the labels of new nodes. Observers receive ``extract``, ``resolve``,
    ``plan`` and (on apply) ``apply`` events.
    """
    srcs: list[Source] = [sources] if isinstance(sources, (Conversation, Document)) else list(sources)
    run = run_id or uuid.uuid4().hex[:12]
    db.enable_text_index()
    view = db.now()
    base_t = db.resolve("now")
    vocab = vocabulary.with_schema(view)
    record: dict[str, Any] = {
        "format": "tiramemsu-ingest-run/1",
        "run_id": run,
        "version": __version__,
        "store": {"uuid": db.identity().get("uuid"), "base_t": base_t},
        "author": author,
        "sources": [_source_dict(s) for s in srcs],
        "vocabulary": [
            {"iri": p.iri, "label": p.label, "kind": p.kind, "cardinality": p.cardinality} for p in vocab.predicates
        ],
        "model_calls": [],
        "apply": None,
        "timings": {},
        "usage": {},
    }
    resolver = Resolver(view, list(labels), threshold, margin, embed, embedding_model if embed else None)
    plan = IngestPlan(
        db=db,
        run_id=run,
        base_t=base_t,
        vocabulary=vocab,
        layers=layers,
        labels=labels,
        author=author,
        resolver=resolver,
        embedding_model=embedding_model,
        observers=observers,
        record=record,
    )

    def rerun(model: Model) -> IngestPlan:
        return ingest(
            db, srcs, llm=model, vocabulary=vocabulary, embed=embed, embedding_model=embedding_model,
            author=author, labels=labels, layers=layers, threshold=threshold, margin=margin,
            observers=observers, max_messages=max_messages, max_chars=max_chars,
            known_facts=known_facts, prompt=prompt,
        )

    plan._rerun = rerun

    def live(eid: int) -> bool:
        return statement(view, eid) is not None

    # Extract: one model request per chunk, validated into candidates or rejections.
    t0 = time.perf_counter()
    found: list[Union[Candidate, Rejected]] = []
    for chunk in chunks(srcs, max_messages=max_messages, max_chars=max_chars):
        request = build_request(chunk, vocab, _known(view, chunk.text, vocab, labels, known_facts), prompt)
        started = time.perf_counter()
        response = llm(request)
        record["model_calls"].append(
            {"hash": request_hash(request), "chunk": chunk.index, "request": request, "response": response,
             "seconds": time.perf_counter() - started}
        )
        for k, v in (response.get("usage") or {}).items():
            if isinstance(v, (int, float)):
                record["usage"][k] = record["usage"].get(k, 0) + v
        try:
            raws = parse_response(response)
        except (ValueError, TypeError) as exc:
            found.append(Rejected(len(found), chunk.index, f"malformed model response: {exc}", response.get("text", response.get("json"))))
            continue
        for raw in raws:
            found.append(validate(raw, len(found), chunk, vocab, live))
    record["timings"]["extract"] = time.perf_counter() - t0
    plan._emit("extract", {"candidates": sum(isinstance(f, Candidate) for f in found), "rejected": sum(isinstance(f, Rejected) for f in found)})

    # Resolve: every subject and entity object mention against the now view.
    t0 = time.perf_counter()
    for f in found:
        if isinstance(f, Candidate):
            resolver.resolve(f.subject)
            if f.predicate.kind == "entity":
                resolver.resolve(str(f.object))
    record["timings"]["resolve"] = time.perf_counter() - t0
    plan._emit("resolve", {"mentions": len(resolver._cache)})

    # Plan: classify each candidate by rule.
    t0 = time.perf_counter()
    for f in found:
        if isinstance(f, Rejected):
            plan._add("rejected", rejected=f, reason=f.reason)
        else:
            plan._plan(plan._add("pending", candidate=f))
    _ = plan.preview
    record["timings"]["plan"] = time.perf_counter() - t0
    plan._emit("plan", {"items": len(plan.items), "ops": len(plan.ops)})
    return plan
