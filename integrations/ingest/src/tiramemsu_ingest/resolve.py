"""Entity resolution: mentions matched to existing nodes by label recall."""

from __future__ import annotations

import re
from dataclasses import dataclass, field
from typing import Any, Optional, Sequence

from tiramemsu import Iri, TiramemsuError

from .model import Embed


@dataclass(frozen=True)
class Entity:
    """A resolved mention: an existing *node*, or a new node (``node is None``) labelled
    with the mention. Mentions that differ only in case share one new node."""

    mention: str
    node: Any = None
    label: Optional[str] = None
    score: float = 0.0

    @property
    def new(self) -> bool:
        return self.node is None

    @property
    def key(self) -> str:
        return self.mention.casefold()


@dataclass(frozen=True)
class Match:
    """One candidate node for a mention, with its score and the label statement that matched."""

    node: Any
    label: str
    score: float
    eid: int

    def as_dict(self) -> dict[str, Any]:
        return {"node": repr(self.node), "label": self.label, "score": round(self.score, 6), "eid": self.eid}


def _tokens(text: str) -> set[str]:
    return set(re.findall(r"\w+", text.casefold()))


def similarity(mention: str, label: str) -> float:
    """Token overlap (Jaccard) of mention and label; 1.0 for the same text ignoring case."""
    if mention.strip().casefold() == label.strip().casefold():
        return 1.0
    a, b = _tokens(mention), _tokens(label)
    return len(a & b) / len(a | b) if a and b else 0.0


@dataclass
class Resolver:
    """Matches mentions against the now view, deterministically.

    Candidates come from a text search (``mode="any"``) over the label predicates and,
    with *embed*, a vector search over label statements embedded under *model*. A node
    scores the larger of its token overlap with the mention and its vector similarity.
    Nodes below *threshold* are dropped; one left, or a first ahead of the second by
    *margin*, is the match; several are an ambiguity; none plans a new node.
    """

    view: Any
    labels: Sequence[str]
    threshold: float = 0.5
    margin: float = 0.15
    embed: Optional[Embed] = None
    model: Optional[str] = None
    limit: int = 10
    vectors: dict[str, list[float]] = field(default_factory=dict)
    _cache: dict[str, "Entity | list[Match]"] = field(default_factory=dict)

    def vector(self, mention: str) -> Optional[list[float]]:
        """The embedding of *mention*, computed once."""
        if self.embed is None:
            return None
        if mention not in self.vectors:
            self.vectors[mention] = list(self.embed([mention])[0])
        return self.vectors[mention]

    # @tg: implements:: [[openspec:memory-ingest#Entities are resolved against memory]]
    def resolve(self, mention: str) -> "Entity | list[Match]":
        """The entity for *mention*, or the close matches when it is ambiguous."""
        key = mention.casefold()
        if key in self._cache:
            return self._cache[key]
        preds = [Iri(p) for p in self.labels]
        best: dict[Any, Match] = {}

        def offer(node: Any, label: str, score: float, eid: int) -> None:
            old = best.get(node)
            if old is None or score > old.score:
                best[node] = Match(node, label, score, eid)

        for hit in self.view.text_search(mention, mode="any", predicates=preds, limit=self.limit):
            offer(hit.s, str(hit.o), similarity(mention, str(hit.o)), hit.eid)
        vec = self.vector(mention)
        if vec is not None and self.model is not None:
            try:
                result = self.view.vector_search(self.model, vec, limit=self.limit, predicates=preds)
            except TiramemsuError:
                result = []
            for vh in result:
                offer(vh.s, str(vh.o), max(similarity(mention, str(vh.o)), vh.similarity), vh.eid)
        ranked = sorted(
            (m for m in best.values() if m.score >= self.threshold),
            key=lambda m: (-m.score, m.label, m.eid),
        )
        out: Entity | list[Match]
        if not ranked:
            out = Entity(mention)
        elif len(ranked) == 1 or ranked[0].score - ranked[1].score >= self.margin:
            out = Entity(mention, ranked[0].node, ranked[0].label, ranked[0].score)
        else:
            out = ranked
        self._cache[key] = out
        return out
