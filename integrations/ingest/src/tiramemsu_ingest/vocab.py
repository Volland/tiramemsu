"""The predicates a model may use, and the layer vocabulary ingestion writes."""

from __future__ import annotations

from dataclasses import dataclass, field, replace
from typing import Any, Literal, Optional, Sequence

from tiramemsu import Iri

NS = "urn:tiramemsu:ingest:"
SYS = "urn:tiramemsu:sys:"
RESERVED = (SYS,)
RDFS_LABEL = "http://www.w3.org/2000/01/rdf-schema#label"
SCHEMA_NAME = "https://schema.org/name"
DEFAULT_LABELS = (RDFS_LABEL, SCHEMA_NAME)
DEFAULT_EMBEDDING_MODEL = NS + "embedding:labels"

Cardinality = Literal["one", "many"]
Kind = Literal["entity", "literal"]


def reserved(text: str) -> bool:
    """Whether *text* names something in a namespace only the store may write."""
    return any(text.startswith(ns) for ns in RESERVED)


@dataclass(frozen=True)
class Predicate:
    """One predicate the model may use.

    *kind* says whether the object is an entity mention (resolved to a node) or a
    literal value. *cardinality* is read from the store's ``sys:cardinality`` when
    left ``None``; a predicate with no declared cardinality is treated as one that
    can conflict, as :meth:`tiramemsu.View.conflicts` does.
    """

    iri: str
    label: str
    kind: Kind = "entity"
    cardinality: Optional[Cardinality] = None
    description: str = ""

    def __post_init__(self) -> None:
        if reserved(self.iri):
            raise ValueError(f"{self.iri} is in a reserved namespace")
        if self.kind not in ("entity", "literal"):
            raise ValueError(f"kind must be 'entity' or 'literal', got {self.kind!r}")


@dataclass(frozen=True)
class Vocabulary:
    """The allowed predicates. A candidate naming anything else is rejected."""

    predicates: Sequence[Predicate]

    def find(self, name: str) -> Optional[Predicate]:
        """The predicate whose IRI is *name*, or whose label matches it ignoring case."""
        for p in self.predicates:
            if p.iri == name:
                return p
        folded = name.strip().casefold()
        for p in self.predicates:
            if p.label.casefold() == folded:
                return p
        return None

    def with_schema(self, view: Any) -> "Vocabulary":
        """A copy whose undeclared cardinalities are read from the store's schema."""
        out = []
        for p in self.predicates:
            if p.cardinality is None:
                rows = view.triples(s=Iri(p.iri), p=Iri(SYS + "cardinality"))
                if rows:
                    value = getattr(rows[0].o, "value", "")
                    if value == SYS + "one":
                        p = replace(p, cardinality="one")
                    elif value == SYS + "many":
                        p = replace(p, cardinality="many")
            out.append(p)
        return Vocabulary(out)


@dataclass(frozen=True)
class Layers:
    """The predicates ingestion writes. Every one can be replaced by a project's own."""

    confidence: str = NS + "confidence"
    source: str = NS + "source"
    quote: str = NS + "quote"
    document: str = NS + "document"
    message_id: str = NS + "messageId"
    offsets: str = NS + "offsets"
    uri: str = NS + "uri"
    source_base: str = NS + "source:"
    entity_base: str = NS + "entity:"
    statement_layers: tuple[str, ...] = field(init=False)

    def __post_init__(self) -> None:
        object.__setattr__(self, "statement_layers", (self.confidence, self.source, self.quote))
