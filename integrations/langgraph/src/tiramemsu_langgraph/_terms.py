"""Item field values to tiramemsu terms and back (design G2).

Strings, integers, floats and booleans are literals of their own type; ``None``,
objects and lists are ``rdf:JSON`` literals.  :func:`canon` gives the comparison key
a put diffs with, so ``1``, ``1.0`` and ``True`` stay three different values.
"""

from __future__ import annotations

import base64
import json
from typing import Any

from tiramemsu import Iri, Literal

from ._names import RDF_JSON, XSD, XSD_BASE64

_INT_TYPES = {XSD + t for t in ("integer", "long", "int", "short", "byte")}
_FLOAT_TYPES = {XSD + t for t in ("double", "float", "decimal")}


def to_term(value: Any) -> Any:
    """The term a field value is stored as."""
    if isinstance(value, (bool, str)):
        return value
    if isinstance(value, int):
        return value
    if isinstance(value, float):
        return value
    return Literal(
        json.dumps(value, ensure_ascii=False, separators=(",", ":")), datatype=RDF_JSON
    )


def from_term(term: Any) -> Any:
    """The field value a stored term reads back as."""
    if isinstance(term, Literal):
        if term.datatype == RDF_JSON:
            return json.loads(term.lex)
        if term.datatype in _INT_TYPES:
            return int(term.lex)
        if term.datatype in _FLOAT_TYPES:
            return float(term.lex)
        return term.lex
    return term


def canon(value: Any) -> tuple[str, Any]:
    """A key equal for equal values of the same JSON type."""
    if isinstance(value, Iri):
        return ("iri", value.value)
    if isinstance(value, bool):
        return ("bool", value)
    if isinstance(value, int):
        return ("int", value)
    if isinstance(value, float):
        return ("float", value)
    if isinstance(value, str):
        return ("str", value)
    return ("json", json.dumps(value, sort_keys=True, ensure_ascii=False))


def term_key(term: Any) -> tuple[str, Any]:
    """:func:`canon` of a stored term, without decoding a blob twice."""
    return canon(from_term(term))


def b64_term(data: bytes) -> Literal:
    return Literal(base64.b64encode(data).decode("ascii"), datatype=XSD_BASE64)


def b64_bytes(term: Any) -> bytes:
    lex = term.lex if isinstance(term, Literal) else str(term)
    return base64.b64decode(lex)
