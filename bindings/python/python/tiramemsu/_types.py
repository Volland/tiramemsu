"""Term types, result dataclasses and JSON conversion helpers for tiramemsu.

Every value that crosses the bridge is one of the Python scalars (``str``, ``int``,
``float``, ``bool``) or one of the frozen dataclasses below.  Conversion functions
:func:`term_to_json` and :func:`term_from_json` translate between Python values and
the bridge's JSON forms.
"""

from __future__ import annotations

import json as _json
import re as _re
from dataclasses import dataclass, field
from datetime import date, datetime, timedelta, timezone
from typing import Any, Dict, Iterator, List, Optional, Tuple, Union


# ------------------------------------------------------------------------------- errors


class TiramemsuError(Exception):
    """A tiramemsu database error.  ``code`` is a machine-readable error kind string."""

    def __init__(self, code: str, message: str) -> None:
        super().__init__(message)
        self.code = code
        self.program: Optional[str] = None
        """With code ``ConstraintViolated``: the enforced program whose constraint failed."""
        self.constraint: Optional[str] = None
        """With code ``ConstraintViolated``: the failed constraint's name."""
        self.violations: List[Dict[str, Any]] = []
        """With code ``ConstraintViolated``: the violations the transaction would have
        introduced, each ``{"program", "constraint", "severity", "bindings", "eids",
        "valid"}``."""
        self.holder: Any = None
        """With code ``LeaseHeld``: the holder of the live lease that refused a required
        claim."""
        self.claimed_at: Optional[int] = None
        """With code ``LeaseHeld``: the caller instant of the live lease's latest claim."""
        self.expires_at: Optional[int] = None
        """With code ``LeaseHeld``: the caller instant the live lease expires at."""

    @classmethod
    def _from_json(cls, text: str) -> "TiramemsuError":
        try:
            d = _json.loads(text)
            code = str(d.get("code", "Error"))
            msg = str(d.get("message", text))
        except Exception:
            return cls("Error", text)
        err = cls(code, msg)
        if isinstance(d.get("program"), str):
            err.program = d["program"]
        if isinstance(d.get("constraint"), str):
            err.constraint = d["constraint"]
        if isinstance(d.get("violations"), list):
            err.violations = [constraint_violation_from_json(v) for v in d["violations"]]
        if "holder" in d:
            err.holder = term_from_json(d["holder"])
        if isinstance(d.get("claimedAt"), int):
            err.claimed_at = d["claimedAt"]
        if isinstance(d.get("expiresAt"), int):
            err.expires_at = d["expiresAt"]
        return err

    def __str__(self) -> str:
        return f"[{self.code}] {super().__str__()}"


# ------------------------------------------------------------------------------- terms


@dataclass(frozen=True)
class QueryBudget:
    """The bounds of one call, for :meth:`View.with_budget` and ``budget=`` on writes.

    Every field is optional and independent; ``QueryBudget()`` bounds nothing. A call
    that runs past ``timeout_ms`` fails with code ``DeadlineExceeded``, one waiting
    longer than ``reader_timeout_ms`` for a reader with ``PoolTimeout``, one decoding
    more than ``max_rows`` rows or ``max_bytes`` bytes (across every statement it runs)
    with ``ResultLimitExceeded``, and one stopped by :meth:`Database.cancel` with
    ``Cancelled``. A stopped write commits nothing.
    """

    timeout_ms: Optional[int] = None
    reader_timeout_ms: Optional[int] = None
    max_rows: Optional[int] = None
    max_bytes: Optional[int] = None
    cancel_key: Optional[str] = None

    def _to_json(self) -> Dict[str, Any]:
        out: Dict[str, Any] = {}
        if self.timeout_ms is not None:
            out["timeoutMs"] = self.timeout_ms
        if self.reader_timeout_ms is not None:
            out["readerTimeoutMs"] = self.reader_timeout_ms
        if self.max_rows is not None:
            out["maxRows"] = self.max_rows
        if self.max_bytes is not None:
            out["maxBytes"] = self.max_bytes
        if self.cancel_key is not None:
            out["cancelKey"] = self.cancel_key
        return out


@dataclass(frozen=True)
class ConstraintBudget:
    """Bounds the commit-time checks of enforced Datalog constraints, for
    ``constraint_budget=`` on writes.

    A commit whose checks run past ``timeout_ms`` or seed more than ``max_seed_rows``
    delta rows fails with code ``ConstraintBudgetExceeded`` and commits nothing. A field
    left ``None`` keeps the engine's default.
    """

    timeout_ms: Optional[int] = None
    max_seed_rows: Optional[int] = None

    def _to_json(self) -> Dict[str, Any]:
        out: Dict[str, Any] = {}
        if self.timeout_ms is not None:
            out["timeoutMs"] = self.timeout_ms
        if self.max_seed_rows is not None:
            out["maxSeedRows"] = self.max_seed_rows
        return out


@dataclass(frozen=True)
class Iri:
    """An IRI (named node) term."""

    value: str

    def __str__(self) -> str:
        return f"<{self.value}>"

    def _to_json(self) -> Any:
        return {"iri": self.value}


@dataclass(frozen=True)
class Literal:
    """An RDF literal with an optional datatype IRI or language tag."""

    lex: str
    datatype: Optional[str] = None
    lang: Optional[str] = None

    def _to_json(self) -> Any:
        if self.lang:
            return {"lex": self.lex, "lang": self.lang}
        if self.datatype:
            return {"lex": self.lex, "datatype": self.datatype}
        return self.lex


@dataclass(frozen=True)
class Node:
    """An anonymous node identified by its integer id."""

    n: int

    def _to_json(self) -> Any:
        return {"node": self.n}


@dataclass(frozen=True)
class BNode:
    """A blank node identified by its integer id."""

    n: int

    def _to_json(self) -> Any:
        return {"bnode": self.n}


@dataclass(frozen=True)
class Stmt:
    """A statement id (eid)."""

    eid: int

    def _to_json(self) -> Any:
        return {"stmt": self.eid}


@dataclass(frozen=True)
class TxId:
    """A transaction id."""

    n: int

    def _to_json(self) -> Any:
        return {"tx": self.n}


# A Term is any tiramemsu value that Python can produce or consume.
Term = Union[str, int, float, bool, Iri, Literal, Node, BNode, Stmt, TxId, datetime, date]

_XSD = "http://www.w3.org/2001/XMLSchema#"


def term_to_json(v: Any) -> Any:
    """Convert a Python value to its bridge JSON form.

    Accepts :data:`Term` values plus :class:`Ref` (a transaction handle) for ops
    that use the ``as``/``ref`` mechanism.  Raises :exc:`TypeError` for unknown types.
    """
    # Ref is defined in _db to avoid a circular import; it adds its own _to_json.
    if hasattr(v, "_to_json"):
        return v._to_json()
    # bool must come before int because bool is a subclass of int.
    if isinstance(v, bool):
        return v
    if isinstance(v, int):
        if -9_007_199_254_740_992 <= v <= 9_007_199_254_740_992:
            return v
        return {"$int": str(v)}
    if isinstance(v, float):
        return v
    if isinstance(v, str):
        return v
    if isinstance(v, datetime):
        # A naive datetime is taken as UTC.
        utc = v.replace(tzinfo=timezone.utc) if v.tzinfo is None else v.astimezone(timezone.utc)
        lex = utc.replace(tzinfo=None).isoformat(timespec="milliseconds") + "Z"
        return {"lex": lex, "datatype": _XSD + "dateTime"}
    if isinstance(v, date):
        return {"lex": v.isoformat(), "datatype": _XSD + "date"}
    raise TypeError(f"cannot convert {type(v).__name__!r} to a term")


_DATETIME = _re.compile(
    r"^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d+))?(Z|[+-]\d{2}:\d{2})?$"
)


def _parse_datetime(lex: str) -> Optional[datetime]:
    """Parse an ``xsd:dateTime`` lexical form; a value with no offset is taken as UTC."""
    m = _DATETIME.match(lex)
    if m is None:
        return None
    y, mo, d, h, mi, sec, frac, tz = m.groups()
    micro = int((frac or "0").ljust(6, "0")[:6])
    if tz is None or tz == "Z":
        zone = timezone.utc
    else:
        sign = 1 if tz[0] == "+" else -1
        zone = timezone(sign * timedelta(hours=int(tz[1:3]), minutes=int(tz[4:6])))
    try:
        return datetime(int(y), int(mo), int(d), int(h), int(mi), int(sec), micro, tzinfo=zone)
    except ValueError:
        return None


def term_from_json(j: Any) -> Any:
    """Convert a bridge JSON value to a Python term.

    Returns the most specific Python type: :class:`Iri`, :class:`Node`, :class:`BNode`,
    :class:`Stmt`, :class:`TxId`, :class:`Literal`, a plain ``int`` for ``{"$int": "…"}``
    or for integers in safe range, or the scalar directly (``str``, ``int``, ``float``,
    ``bool``).
    """
    if isinstance(v := j, bool):
        return v
    if isinstance(j, (int, float)):
        return j
    if isinstance(j, str):
        return j
    if not isinstance(j, dict):
        return j
    if "iri" in j:
        return Iri(str(j["iri"]))
    if "node" in j:
        return Node(int(j["node"]))
    if "bnode" in j:
        return BNode(int(j["bnode"]))
    if "bnodeLabel" in j:
        # RDF blank node from SPARQL CONSTRUCT / DESCRIBE
        return str(j["bnodeLabel"])
    if "stmt" in j:
        return Stmt(int(j["stmt"]))
    if "tx" in j:
        return TxId(int(j["tx"]))
    if "$int" in j:
        return int(str(j["$int"]))
    if "lex" in j:
        lex, datatype = str(j["lex"]), j.get("datatype")
        if datatype == _XSD + "dateTime":
            parsed = _parse_datetime(lex)
            if parsed is not None:
                return parsed
        elif datatype == _XSD + "date":
            try:
                return date.fromisoformat(lex)
            except ValueError:
                pass
        return Literal(lex, datatype=datatype, lang=j.get("lang"))
    # RDF triple (from SPARQL CONSTRUCT nested triple)
    if "triple" in j:
        t = j["triple"]
        return (term_from_json(t["s"]), term_from_json(t["p"]), term_from_json(t["o"]))
    return j


def time_to_json(v: Union[datetime, date, int, str]) -> Union[int, str]:
    """Convert a time value to the bridge's epoch-ms integer or RFC 3339 string."""
    if isinstance(v, str):
        return v
    if isinstance(v, bool):
        raise TypeError("bool is not a time value")
    if isinstance(v, int):
        return v
    if isinstance(v, datetime):
        # A naive datetime is taken as UTC.
        utc = v.replace(tzinfo=timezone.utc) if v.tzinfo is None else v.astimezone(timezone.utc)
        return int(utc.timestamp() * 1000)
    if isinstance(v, date):
        return int(datetime(v.year, v.month, v.day, tzinfo=timezone.utc).timestamp() * 1000)
    raise TypeError(f"expected a time value, got {type(v).__name__!r}")


def ms_to_datetime(ms: Optional[int]) -> Optional[datetime]:
    """Convert an optional epoch-ms value to a UTC datetime."""
    if ms is None:
        return None
    return datetime.fromtimestamp(ms / 1000.0, tz=timezone.utc)


# --------------------------------------------------------------------------- result types


@dataclass(frozen=True)
class Statement:
    """A statement (triple with metadata) returned by :meth:`View.triples`."""

    eid: int
    s: Any
    p: Any
    o: Any
    t_add: int
    t_ret: Optional[int]
    valid_from: Optional[int]
    valid_to: Optional[int]
    ret_kind: Optional[str]


def statement_from_json(j: Dict[str, Any]) -> Statement:
    """Decode a bridge triple-object into a :class:`Statement`."""
    return Statement(
        eid=int(j["eid"]),
        s=term_from_json(j["s"]),
        p=term_from_json(j["p"]),
        o=term_from_json(j["o"]),
        t_add=int(j["tAdd"]),
        t_ret=None if j.get("tRet") is None else int(j["tRet"]),
        valid_from=None if j.get("validFrom") is None else int(j["validFrom"]),
        valid_to=None if j.get("validTo") is None else int(j["validTo"]),
        ret_kind=j.get("retKind") or None,
    )


@dataclass
class Report:
    """The outcome of a completed transaction."""

    t: int
    """The transaction number (1-based, never skips)."""
    instant: int
    """Wall-clock time of the transaction as epoch-ms."""
    asserted: List[int]
    """Eids of newly inserted statements."""
    existing: List[int]
    """Eids of statements that already existed and were not re-inserted."""
    retracted: List[Dict[str, Any]]
    """Eids and kinds of retracted statements: ``[{"eid": n, "kind": "explicit"|...}]``."""
    superseded: List[Dict[str, Any]]
    """Old/new eid pairs for superseded statements: ``[{"old": n, "new": m}]``."""
    memberships: List[int]
    """Eids of graph-membership statements asserted."""
    memberships_retracted: List[Dict[str, Any]]
    """Eids and kinds of graph-membership statements retracted."""
    results: List[Any] = field(default_factory=list)
    """One result object per op, in order (for ``import_bundle``: ``{"root", "statements"}``)."""
    constraint_checks: int = 0
    """Seeded constraint checks run at commit for enforced programs."""
    seed_rows: int = 0
    """Delta rows that seeded those checks."""
    constraint_violations: List[Dict[str, Any]] = field(default_factory=list)
    """Violations that did not refuse the commit: ``warn`` constraints of enforced programs,
    and on a dry run also the ``error`` ones a commit would be refused for. Each is
    ``{"program", "constraint", "severity", "bindings", "eids", "valid"}``."""


def constraint_violation_from_json(v: Dict[str, Any]) -> Dict[str, Any]:
    """Decode a constraint violation's bindings into Python terms."""
    bindings = {
        k: t if isinstance(t, dict) and "invented" in t else term_from_json(t)
        for k, t in (v.get("bindings") or {}).items()
    }
    return {**v, "bindings": bindings}


def report_from_json(j: Dict[str, Any]) -> Report:
    """Decode a bridge report object into a :class:`Report`."""
    return Report(
        t=int(j["t"]),
        instant=int(j["instant"]),
        asserted=[int(x) for x in j.get("asserted") or []],
        existing=[int(x) for x in j.get("existing") or []],
        retracted=list(j.get("retracted") or []),
        superseded=list(j.get("superseded") or []),
        memberships=[int(x) for x in j.get("memberships") or []],
        memberships_retracted=list(j.get("membershipsRetracted") or []),
        results=list(j.get("results") or []),
        constraint_checks=int(j.get("constraintChecks") or 0),
        seed_rows=int(j.get("seedRows") or 0),
        constraint_violations=[
            constraint_violation_from_json(v) for v in j.get("constraintViolations") or []
        ],
    )


@dataclass(frozen=True)
class ImportProgress:
    """What a bulk import session has done so far (see :meth:`Database.bulk_import`)."""

    chunks: int
    """Chunks that committed."""
    rejected: int
    """Chunks that failed and were rolled back (they left no trace)."""
    asserted: int
    """New statements committed."""
    existing: int
    """Assertions that reused a live statement."""
    retracted: int
    """Statements retracted."""
    txs: List[int]
    """The transaction number of every committed chunk, in commit order."""
    elapsed_ms: float
    """Time spent running chunks."""
    maintenance_ms: float
    """Time spent in the final statistics refresh."""


def import_progress_from_json(j: Dict[str, Any]) -> ImportProgress:
    """Decode a bridge progress object into an :class:`ImportProgress`."""
    return ImportProgress(
        chunks=int(j["chunks"]),
        rejected=int(j["rejected"]),
        asserted=int(j["asserted"]),
        existing=int(j["existing"]),
        retracted=int(j["retracted"]),
        txs=[int(t) for t in j.get("txs") or []],
        elapsed_ms=float(j["elapsedMs"]),
        maintenance_ms=float(j["maintenanceMs"]),
    )


@dataclass(frozen=True)
class ImportSummary:
    """The outcome of finishing a bulk import session.

    Every chunk in ``progress.txs`` is committed even when ``maintenance_error`` is
    set: a failed final analysis never rolls data back.
    """

    progress: ImportProgress
    analyzed: bool
    """True when the final full analysis succeeded."""
    statistics_due: bool
    """True when statistics are still stale (the analysis failed)."""
    maintenance_error: Optional[TiramemsuError]
    """The error of the final analysis, if it failed."""


def import_summary_from_json(j: Dict[str, Any]) -> ImportSummary:
    """Decode a bridge ``importFinish`` result into an :class:`ImportSummary`."""
    err = j.get("maintenanceError")
    return ImportSummary(
        progress=import_progress_from_json(j["progress"]),
        analyzed=bool(j["analyzed"]),
        statistics_due=bool(j["statisticsDue"]),
        maintenance_error=TiramemsuError(err["code"], err["message"]) if err else None,
    )


@dataclass(frozen=True)
class PathCompleteness:
    """How completely a path search was evaluated.

    *kind* is ``"exhaustive"`` (no state left to expand), ``"bound"`` (an explicit
    hop bound stopped it: complete within the bound) or ``"cap"`` (the database's
    ``path_max_hops`` stopped an unbounded pattern: longer paths may exist).  A
    search over ``path_max_states`` raises ``PathLimitExceeded`` instead.
    """

    kind: str
    max_hops: Optional[int]
    """The hop limit that stopped the search, if one did."""
    complete: bool
    """``False`` only for ``"cap"``."""

    @staticmethod
    def from_json(j: Optional[Dict[str, Any]]) -> Optional["PathCompleteness"]:
        """Decode the bridge form; ``None`` stays ``None`` (no path search ran)."""
        if j is None:
            return None
        mh = j.get("maxHops")
        return PathCompleteness(str(j["kind"]), None if mh is None else int(mh), bool(j["complete"]))


@dataclass(frozen=True)
class CypherResult:
    """The result of a Cypher read query."""

    columns: List[str]
    rows: List[List[Any]]
    path_completeness: Optional[PathCompleteness] = None
    """With ``path_completeness=True``: how completely the variable-length patterns
    were evaluated (``None`` when none ran)."""

    def __iter__(self) -> Iterator[Dict[str, Any]]:
        """Iterate as dicts mapping column name to value."""
        for row in self.rows:
            yield dict(zip(self.columns, row))

    def __len__(self) -> int:
        return len(self.rows)


@dataclass(frozen=True)
class CypherWriteResult:
    """The result of a Cypher write statement."""

    columns: List[str]
    rows: List[List[Any]]
    report: Optional[Report]


class SparqlSelectResult:
    """SPARQL SELECT result: iterate to get rows as dicts mapping variable to term."""

    def __init__(
        self,
        vars_: List[str],
        rows: List[Dict[str, Any]],
        provenance: Optional[List[List[Any]]] = None,
        provenance_gaps: Optional[List[str]] = None,
        path_completeness: Optional[Dict[str, Any]] = None,
    ) -> None:
        self.vars: List[str] = vars_
        self._rows = rows
        self.provenance: Optional[List[List[Stmt]]] = (
            None
            if provenance is None
            else [[term_from_json(e) for e in row] for row in provenance]
        )
        """With ``provenance=True``: the statements behind each row, parallel to the rows."""
        self.provenance_gaps: Optional[List[str]] = (
            None if provenance_gaps is None else list(provenance_gaps)
        )
        """With ``provenance=True``: the query parts whose statements are not cited
        (``"recursivePath"``); empty when the provenance is complete."""
        self.path_completeness: Optional[PathCompleteness] = PathCompleteness.from_json(
            path_completeness
        )
        """With ``path_completeness=True``: how completely the property paths were
        evaluated (``None`` when no path ran or it was not asked for)."""

    def __iter__(self) -> Iterator[Dict[str, Any]]:
        for row in self._rows:
            yield {k: term_from_json(v) for k, v in row.items()}

    def __len__(self) -> int:
        return len(self._rows)


class SparqlAskResult:
    """SPARQL ASK result."""

    def __init__(self, value: bool) -> None:
        self.value = value

    def __bool__(self) -> bool:
        return self.value


@dataclass(frozen=True)
class SparqlGraphResult:
    """SPARQL CONSTRUCT / DESCRIBE result."""

    triples: List[Dict[str, Any]]


@dataclass(frozen=True)
class SparqlUpdateResult:
    """SPARQL UPDATE result."""

    report: Optional[Report]


SparqlResult = Union[SparqlSelectResult, SparqlAskResult, SparqlGraphResult, SparqlUpdateResult]


def sparql_result_from_json(j: Dict[str, Any]) -> SparqlResult:
    """Decode a bridge SPARQL output dict into the appropriate Python result type."""
    kind = j.get("kind")
    if kind == "select":
        vars_: List[str] = list(j.get("vars") or [])
        rows: List[Dict[str, Any]] = list(j.get("rows") or [])
        return SparqlSelectResult(
            vars_, rows, j.get("provenance"), j.get("provenanceGaps"), j.get("pathCompleteness")
        )
    if kind == "ask":
        return SparqlAskResult(bool(j.get("value", False)))
    if kind == "graph":
        return SparqlGraphResult(list(j.get("triples") or []))
    if kind == "update":
        rep_j = j.get("report")
        return SparqlUpdateResult(report_from_json(rep_j) if rep_j else None)
    raise ValueError(f"unknown SPARQL result kind {kind!r}")


@dataclass(frozen=True)
class PathRow:
    """One row from :meth:`View.path`."""

    start: Any
    end: Any
    hops: int
    path: Optional[Dict[str, Any]]
    arrival: Optional[int] = None
    """Arrival instant (epoch ms) of a time-respecting search, otherwise ``None``."""


@dataclass(frozen=True)
class PathReport:
    """The result of :meth:`View.path_report`: the rows and the completeness."""

    rows: List[PathRow]
    completeness: PathCompleteness


@dataclass(frozen=True)
class TextEvidence:
    """The evidence of one text hit, read in the recall's view. A layer the statement
    does not have is ``None`` (confidence) or a zero count, never estimated."""

    confidence: Optional[float]
    confirmations: int
    authors: int
    t_add: int
    added_at: int


@dataclass(frozen=True)
class TextHit:
    """One row from :meth:`View.text_search`: a statement whose string object matched,
    with its lexical score (larger is better), its 1-based rank under the policy
    ``tiramemsu-text-rank/1`` and its evidence."""

    eid: int
    s: Any
    p: Any
    o: Any
    text: str
    lang: Optional[str]
    score: float
    rank: int
    evidence: TextEvidence


@dataclass(frozen=True)
class VectorHit:
    """One row from :meth:`View.vector_search`: a statement whose embedding is
    close to the query, with its similarity (larger is closer), its 1-based rank
    under ``tiramemsu-vector-rank/1`` and its evidence."""

    eid: int
    s: Any
    p: Any
    o: Any
    similarity: float
    rank: int
    evidence: TextEvidence


@dataclass(frozen=True)
class VectorResult:
    """The result of :meth:`View.vector_search`. ``exact`` is false after a
    prefilter, whose cut may have dropped a closer statement; ``candidates`` counts
    the visible embeddings considered."""

    hits: List[VectorHit]
    candidates: int
    exact: bool

    def __iter__(self) -> Iterator[VectorHit]:
        return iter(self.hits)

    def __len__(self) -> int:
        return len(self.hits)


@dataclass(frozen=True)
class RecallHit:
    """One row from :meth:`View.recall`. Fused hits carry their reciprocal-rank
    ``score`` and the per-channel ranks and scores (``None`` for a channel that did
    not find them); expanded statements have ``score == 0`` and ``via`` set to the
    hit they were reached from."""

    eid: int
    s: Any
    p: Any
    o: Any
    score: float
    rank: int
    lexical: Optional[float]
    similarity: Optional[float]
    text_rank: Optional[int]
    vector_rank: Optional[int]
    evidence: TextEvidence
    via: Optional[int]


def _evidence_from_json(e: Dict[str, Any]) -> TextEvidence:
    return TextEvidence(
        confidence=None if e.get("confidence") is None else float(e["confidence"]),
        confirmations=int(e["confirmations"]),
        authors=int(e["authors"]),
        t_add=int(e["tAdd"]),
        added_at=int(e["addedAt"]),
    )


def vector_result_from_json(j: Dict[str, Any]) -> VectorResult:
    """Decode a ``vectorSearch`` result from the bridge."""
    return VectorResult(
        hits=[
            VectorHit(
                eid=int(h["eid"]),
                s=term_from_json(h["s"]),
                p=term_from_json(h["p"]),
                o=term_from_json(h["o"]),
                similarity=float(h["similarity"]),
                rank=int(h["rank"]),
                evidence=_evidence_from_json(h["evidence"]),
            )
            for h in j["hits"]
        ],
        candidates=int(j["candidates"]),
        exact=bool(j["exact"]),
    )


def recall_hit_from_json(h: Dict[str, Any]) -> RecallHit:
    """Decode one ``recall`` hit from the bridge."""

    def opt_float(k: str) -> Optional[float]:
        return None if h.get(k) is None else float(h[k])

    def opt_int(k: str) -> Optional[int]:
        return None if h.get(k) is None else int(h[k])

    return RecallHit(
        eid=int(h["eid"]),
        s=term_from_json(h["s"]),
        p=term_from_json(h["p"]),
        o=term_from_json(h["o"]),
        score=float(h["score"]),
        rank=int(h["rank"]),
        lexical=opt_float("lexical"),
        similarity=opt_float("similarity"),
        text_rank=opt_int("textRank"),
        vector_rank=opt_int("vectorRank"),
        evidence=_evidence_from_json(h["evidence"]),
        via=opt_int("via"),
    )


def text_hit_from_json(j: Dict[str, Any]) -> TextHit:
    """Decode one ``textSearch`` hit from the bridge."""
    e = j["evidence"]
    return TextHit(
        eid=int(j["eid"]),
        s=term_from_json(j["s"]),
        p=term_from_json(j["p"]),
        o=term_from_json(j["o"]),
        text=str(j["text"]),
        lang=j.get("lang"),
        score=float(j["score"]),
        rank=int(j["rank"]),
        evidence=TextEvidence(
            confidence=None if e.get("confidence") is None else float(e["confidence"]),
            confirmations=int(e["confirmations"]),
            authors=int(e["authors"]),
            t_add=int(e["tAdd"]),
            added_at=int(e["addedAt"]),
        ),
    )


@dataclass(frozen=True)
class ConflictEvidence:
    """The attributed evidence of one statement in a conflict, read in the view. A
    layer the statement does not have is ``None`` or empty, never estimated."""

    eid: int
    valid_from: Optional[int]
    valid_to: Optional[int]
    t_add: int
    """The asserting transaction."""
    added_at: int
    """Its instant (epoch ms)."""
    confidence: Optional[float]
    """The largest numeric confidence layer, or ``None``."""
    confirmed_by: List[int]
    """The transactions that confirmed it."""
    authors: List[Any]
    """``sys:author`` of the asserting and confirming transactions."""
    sources: List[Any]
    """``sys:source`` of the asserting and confirming transactions."""
    source_layer: List[Any]
    """The objects of its source-layer statements (default ``v:source``)."""


@dataclass(frozen=True)
class ConflictValue:
    """One disagreeing object with the statements that support it."""

    o: Any
    statements: List[ConflictEvidence]


@dataclass(frozen=True)
class Conflict:
    """A subject/predicate pair with distinct objects valid at the same time, from
    :meth:`View.conflicts`. Potential disagreement only: nothing is scored or chosen."""

    s: Any
    p: Any
    declared_many: bool
    """The predicate is declared ``sys:cardinality sys:many``."""
    overlaps: List[Tuple[Optional[int], Optional[int]]]
    """The maximal ``(valid_from, valid_to)`` windows where two or more objects hold."""
    values: List[ConflictValue]


def conflict_from_json(j: Dict[str, Any]) -> Conflict:
    """Decode one ``conflicts`` entry from the bridge."""

    def opt(x: Any) -> Optional[int]:
        return None if x is None else int(x)

    def evidence(e: Dict[str, Any]) -> ConflictEvidence:
        return ConflictEvidence(
            eid=int(e["eid"]),
            valid_from=opt(e.get("validFrom")),
            valid_to=opt(e.get("validTo")),
            t_add=int(e["tAdd"]),
            added_at=int(e["addedAt"]),
            confidence=None if e.get("confidence") is None else float(e["confidence"]),
            confirmed_by=[int(t) for t in e["confirmedBy"]],
            authors=[term_from_json(x) for x in e["authors"]],
            sources=[term_from_json(x) for x in e["sources"]],
            source_layer=[term_from_json(x) for x in e["sourceLayer"]],
        )

    return Conflict(
        s=term_from_json(j["s"]),
        p=term_from_json(j["p"]),
        declared_many=bool(j["declaredMany"]),
        overlaps=[(opt(w.get("validFrom")), opt(w.get("validTo"))) for w in j["overlaps"]],
        values=[
            ConflictValue(
                o=term_from_json(v["o"]),
                statements=[evidence(e) for e in v["statements"]],
            )
            for v in j["values"]
        ],
    )


@dataclass(frozen=True)
class BundlePreview:
    """The result of :meth:`Database.preview_bundle`: a dry-run import, nothing
    committed. Apply it later with :meth:`TxBuilder.import_bundle`, which validates
    again; a preview reserves nothing."""

    would_commit: bool
    """True when the import would commit if nothing changes first."""
    failure: Optional[Dict[str, Any]]
    """The schema failure ``{"code", "message"}`` the import would raise, or ``None``."""
    root: Optional[int]
    """The root's eid, ``None`` on failure."""
    statements: Optional[List[Dict[str, Any]]]
    """``[{"id", "eid", "new"}]``: ``new`` is a proposed assertion, otherwise a
    reused live statement. ``None`` on failure."""
    report: Optional[Report]
    """The dry-run report (proposed, reused, cardinality retractions, memberships)."""
    burned: Dict[str, Any]
    """Ids the dry run allocated, never issued again:
    ``{"statements", "nodes", "blankNodes", "terms"}``."""
    scope: Dict[str, Any]
    """``{"basis", "t", "instant", "reserved": False}``: the committed transaction
    the preview read and the would-be number and instant."""


def bundle_preview_from_json(j: Dict[str, Any]) -> BundlePreview:
    """Decode a ``previewBundle`` result from the bridge."""
    return BundlePreview(
        would_commit=bool(j["wouldCommit"]),
        failure=None if j.get("failure") is None else dict(j["failure"]),
        root=None if j.get("root") is None else int(j["root"]),
        statements=None if j.get("statements") is None else list(j["statements"]),
        report=None if j.get("report") is None else report_from_json(j["report"]),
        burned=dict(j["burned"]),
        scope=dict(j["scope"]),
    )


@dataclass(frozen=True)
class Invalidation:
    """One logical invalidation of a saved answer, reported once by
    :meth:`Database.check_saved_answers`."""

    name: str
    """The saved answer."""
    status: str
    """Its new status: ``"recheck"`` or ``"stale"``."""
    cause: str
    """``"supportRetracted"`` (stale), ``"insertion"``, ``"retraction"``,
    ``"transaction"`` or ``"clock"`` (recheck)."""
    t: Optional[int]
    """The transaction of the trigger (``None`` for the clock)."""
    event: Optional[Dict[str, Any]]
    """The triggering event ``{t, eid, op, kind}`` (``None`` for the clock and
    event-less transactions)."""


def invalidation_from_json(j: Dict[str, Any]) -> Invalidation:
    """Decode a bridge invalidation object."""
    return Invalidation(
        name=str(j["name"]),
        status=str(j["status"]),
        cause=str(j["cause"]),
        t=None if j.get("t") is None else int(j["t"]),
        event=j.get("event"),
    )


@dataclass(frozen=True)
class SavedAnswer:
    """A saved answer (see :meth:`Database.save_answer`): the query as saved, its last
    successful result, and its freshness bookkeeping."""

    name: str
    language: str
    """``"sparql"`` or ``"cypher"``."""
    text: str
    params: Dict[str, Any]
    view: Dict[str, Any]
    """The view descriptor as saved, e.g. ``{"kind": "asOf", "tx": 3}``."""
    vocab: Optional[str]
    """The ``@vocab`` at save time; refreshes reuse it."""
    prefixes: List[List[str]]
    result: Union["SparqlResult", CypherResult]
    """The last successful result, as the live ``sparql`` or ``cypher`` call returns it."""
    dependencies: List[int]
    """The statements the result cited (SPARQL SELECT provenance)."""
    coverage: List[str]
    """Why the dependencies do not prove freshness (``"mutableView"``, ``"clock"``, ...)."""
    checkpoint: int
    """The last transaction the result reflects."""
    cursor: int
    """Events up to this transaction have been processed."""
    evaluated_at: int
    revision: int
    status: str
    """``"fresh"``, ``"recheck"`` or ``"stale"``."""
    invalidation: Optional[Invalidation]
    error: Optional[str]
    """The error of the last failed refresh, until one succeeds."""

    @property
    def is_fresh(self) -> bool:
        """True when the status is ``"fresh"``."""
        return self.status == "fresh"


def saved_answer_from_json(j: Dict[str, Any]) -> SavedAnswer:
    """Decode a bridge saved-answer object."""
    r = j["result"]
    result: Union[SparqlResult, CypherResult]
    if j["language"] == "sparql":
        result = sparql_result_from_json(r)
    else:
        result = CypherResult(columns=list(r.get("columns") or []), rows=list(r.get("rows") or []))
    inv = j.get("invalidation")
    return SavedAnswer(
        name=str(j["name"]),
        language=str(j["language"]),
        text=str(j["text"]),
        params=dict(j.get("params") or {}),
        view=dict(j["view"]),
        vocab=j.get("vocab"),
        prefixes=[list(p) for p in j.get("prefixes") or []],
        result=result,
        dependencies=[int(e) for e in j.get("dependencies") or []],
        coverage=[str(c) for c in j.get("coverage") or []],
        checkpoint=int(j["checkpoint"]),
        cursor=int(j["cursor"]),
        evaluated_at=int(j["evaluatedAt"]),
        revision=int(j["revision"]),
        status=str(j["status"]),
        invalidation=None if inv is None else invalidation_from_json(inv),
        error=j.get("error"),
    )
