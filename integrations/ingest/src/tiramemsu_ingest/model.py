"""The model protocol, the default prompt, and how model output becomes candidates."""

from __future__ import annotations

import hashlib
import json
import re
from dataclasses import dataclass, field
from datetime import datetime
from typing import Any, Callable, Mapping, Optional, Sequence, TypedDict

from .sources import Chunk, Origin, iso, utc
from .timeexpr import resolve as resolve_time
from .vocab import Predicate, Vocabulary, reserved


class ChatMessage(TypedDict):
    role: str
    content: str


class ModelRequest(TypedDict):
    """What the package sends to the caller's model: chat messages, the JSON schema the
    answer must follow, and the temperature."""

    messages: list[ChatMessage]
    json_schema: dict[str, Any]
    temperature: float


class ModelResponse(TypedDict, total=False):
    """The model's answer: parsed ``json``, or ``text`` holding JSON, and optional
    ``usage`` (token counts, copied into the run record)."""

    json: Any
    text: str
    usage: dict[str, Any]


Model = Callable[[ModelRequest], ModelResponse]
Embed = Callable[[list[str]], list[list[float]]]

FACT_SCHEMA: dict[str, Any] = {
    "type": "object",
    "properties": {
        "facts": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "subject": {"type": "string"},
                    "predicate": {"type": "string"},
                    "object": {"type": ["string", "number", "boolean"]},
                    "confidence": {"type": "number"},
                    "quote": {"type": "string"},
                    "time_expression": {"type": ["string", "null"]},
                    "valid_from": {"type": ["string", "null"]},
                    "valid_to": {"type": ["string", "null"]},
                    "premises": {"type": "array", "items": {"type": "integer"}},
                },
                "required": ["subject", "predicate", "object", "confidence", "quote"],
                "additionalProperties": False,
            },
        }
    },
    "required": ["facts"],
    "additionalProperties": False,
}

SYSTEM_PROMPT = """You extract facts for a memory store.

Return JSON {"facts": [...]}. Each fact has:
- subject: the name of the person, place or thing the fact is about, as written in the text
- predicate: one IRI from the allowed predicates, exactly as listed
- object: for an entity predicate, the name of the entity as written; for a literal predicate, the value
- confidence: 0 to 1, how sure the text makes the fact
- quote: the exact words of the text that state the fact, copied verbatim
- time_expression: the words that say when the fact holds ("since last March", "yesterday"), copied verbatim, or null
- valid_from / valid_to: an ISO date only when the text gives an absolute date, else null
- premises: the bracketed ids of known facts the fact is inferred from, only when it is not stated directly

Only report facts the text states or directly implies. Do not decide whether a fact replaces an older one, and never report a fact as deleted.

Allowed predicates:
{predicates}
{known}"""


def build_request(chunk: Chunk, vocabulary: Vocabulary, known: Sequence[str], prompt: Optional[str] = None) -> ModelRequest:
    """The request for one chunk: the system prompt with the vocabulary and the known
    facts (with their eids, for premises), and the chunk as the user message."""
    preds = "\n".join(
        f"- {p.iri} ({p.label}; {p.kind}{'; ' + p.description if p.description else ''})"
        for p in vocabulary.predicates
    )
    known_text = ("\nKnown facts:\n" + "\n".join(known)) if known else ""
    system = (prompt or SYSTEM_PROMPT).replace("{predicates}", preds).replace("{known}", known_text)
    return {
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": chunk.render()},
        ],
        "json_schema": FACT_SCHEMA,
        "temperature": 0.0,
    }


def request_hash(request: Mapping[str, Any]) -> str:
    """A stable hash of a request, the key under which a run record keeps its response."""
    text = json.dumps(request, sort_keys=True, ensure_ascii=False, separators=(",", ":"))
    return hashlib.sha256(text.encode()).hexdigest()


def parse_response(response: Mapping[str, Any]) -> list[Any]:
    """The list of raw facts in a response. Raises ``ValueError`` when it is not JSON of
    the expected shape."""
    if "json" in response:
        data = response["json"]
    elif "text" in response:
        text = str(response["text"]).strip()
        fenced = re.fullmatch(r"```(?:json)?\s*(.*?)\s*```", text, re.S)
        data = json.loads(fenced.group(1) if fenced else text)
    else:
        raise ValueError("response has neither json nor text")
    if isinstance(data, dict):
        data = data.get("facts")
    if not isinstance(data, list):
        raise ValueError("response has no list of facts")
    return data


@dataclass
class Candidate:
    """A fact the model proposed that passed validation."""

    index: int
    chunk: int
    subject: str
    predicate: Predicate
    object: Any
    confidence: float
    quote: str
    origin: Origin
    premises: list[int] = field(default_factory=list)
    valid_from: Optional[datetime] = None
    valid_to: Optional[datetime] = None
    time_expression: Optional[str] = None
    time_note: Optional[str] = None
    raw: dict[str, Any] = field(default_factory=dict)

    def as_dict(self) -> dict[str, Any]:
        return {
            "index": self.index,
            "chunk": self.chunk,
            "subject": self.subject,
            "predicate": self.predicate.iri,
            "object": self.object,
            "confidence": self.confidence,
            "quote": self.quote,
            "origin": self.origin.as_dict(),
            "premises": list(self.premises),
            "validFrom": iso(self.valid_from),
            "validTo": iso(self.valid_to),
            "timeExpression": self.time_expression,
            "timeNote": self.time_note,
        }


@dataclass
class Rejected:
    """Model output that failed a check, with the check that failed."""

    index: int
    chunk: int
    reason: str
    raw: Any

    def as_dict(self) -> dict[str, Any]:
        return {"index": self.index, "chunk": self.chunk, "reason": self.reason, "raw": self.raw}


def _date(value: Any) -> Optional[datetime]:
    if value in (None, ""):
        return None
    return utc(datetime.fromisoformat(str(value).replace("Z", "+00:00")))


# @tg: implements:: [[openspec:memory-ingest#Candidate facts are validated]]
def validate(raw: Any, index: int, chunk: Chunk, vocabulary: Vocabulary, live: Callable[[int], bool]) -> Candidate | Rejected:
    """Check one raw fact against the vocabulary, the term rules and the chunk.

    The checks, in order: shape, subject, predicate in the vocabulary (a reserved
    namespace is named as such), object, confidence in [0, 1], the quote found in the
    chunk, live premises, then valid time.
    """
    def no(reason: str) -> Rejected:
        return Rejected(index, chunk.index, reason, raw)

    if not isinstance(raw, dict):
        return no("not an object")
    subject = raw.get("subject")
    if not isinstance(subject, str) or not subject.strip():
        return no("missing subject")
    if reserved(subject.strip()):
        return no("reserved namespace")
    pname = raw.get("predicate")
    if not isinstance(pname, str):
        return no("predicate not in vocabulary")
    if reserved(pname.strip()):
        return no("reserved namespace")
    pred = vocabulary.find(pname)
    if pred is None:
        return no("predicate not in vocabulary")
    obj = raw.get("object")
    if obj is None or (isinstance(obj, str) and not obj.strip()):
        return no("missing object")
    if pred.kind == "entity":
        if not isinstance(obj, str):
            return no("object is not an entity name")
        if reserved(obj.strip()):
            return no("reserved namespace")
        obj = obj.strip()
    elif not isinstance(obj, (str, int, float, bool)):
        return no("object is not a literal")
    conf = raw.get("confidence")
    if isinstance(conf, bool) or not isinstance(conf, (int, float)) or not 0 <= conf <= 1:
        return no("confidence out of range")
    quote = raw.get("quote")
    origin = chunk.locate(quote) if isinstance(quote, str) else None
    if origin is None:
        return no("evidence not found")
    premises = raw.get("premises") or []
    if not isinstance(premises, list) or not all(isinstance(e, int) and not isinstance(e, bool) for e in premises):
        return no("premises are not eids")
    if not all(live(e) for e in premises):
        return no("premise not live")
    cand = Candidate(
        index=index,
        chunk=chunk.index,
        subject=subject.strip(),
        predicate=pred,
        object=obj,
        confidence=float(conf),
        quote=str(quote),
        origin=origin,
        premises=list(premises),
        raw=dict(raw),
    )
    try:
        cand.valid_from = _date(raw.get("valid_from"))
        cand.valid_to = _date(raw.get("valid_to"))
    except ValueError:
        return no("invalid valid time")
    expr = raw.get("time_expression")
    if isinstance(expr, str) and expr.strip():
        _resolve_relative(cand, expr.strip())
    return cand


# @tg: implements:: [[openspec:memory-ingest#Relative time is resolved against the source]]
def _resolve_relative(cand: Candidate, expr: str) -> None:
    """Resolve *expr* against the time of the message or document the quote came from.

    The resolved interval replaces any dates the model gave. Without a source time, or
    for an expression outside the grammar, valid time stays unbounded and the item says
    why.
    """
    cand.time_expression = expr
    when = cand.origin.timestamp
    if when is None:
        cand.valid_from = cand.valid_to = None
        cand.time_note = "no source timestamp"
        return
    interval = resolve_time(expr, when)
    if interval is None:
        cand.valid_from = cand.valid_to = None
        cand.time_note = "time expression not understood"
        return
    cand.valid_from, cand.valid_to = interval.start, interval.end


class MissingResponse(KeyError):
    """A recorded model was asked a request its run record does not hold."""


# @tg: implements:: [[openspec:memory-ingest#Runs are recorded for evaluation]]
def chunk_hash(request: Mapping[str, Any]) -> str:
    """A hash of what a request asks about: its user message and schema, without the
    system prompt, which carries the known facts and so changes when memory does."""
    user = [m for m in request.get("messages", []) if m.get("role") != "system"]
    return request_hash({"messages": user, "json_schema": request.get("json_schema")})


class RecordedModel:
    """A model that answers from a run record, by request hash.

    With ``match="chunk"`` a request is matched by :func:`chunk_hash` instead: the same
    chunk gets its recorded response even when the known facts in the system prompt
    differ, which is how :meth:`IngestPlan.replan` plans again after memory moved.
    A request the record lacks goes to *fallback* when one is given, and otherwise raises
    :class:`MissingResponse`. ``calls`` counts the requests answered from the record.
    """

    def __init__(self, run_record: Mapping[str, Any], fallback: Optional[Model] = None, *, match: str = "request") -> None:
        if match not in ("request", "chunk"):
            raise ValueError(f"match is 'request' or 'chunk', got {match!r}")
        calls = list(run_record.get("model_calls", []))
        self._match = match
        if match == "request":
            self._responses = {c["hash"]: c["response"] for c in calls}
        else:
            keys = [chunk_hash(c["request"]) for c in calls]
            # a chunk recorded twice with different answers is not answered from the record
            self._responses = {
                k: c["response"] for k, c in zip(keys, calls)
                if all(c2["response"] == c["response"] for k2, c2 in zip(keys, calls) if k2 == k)
            }
        self._fallback = fallback
        self.calls = 0

    def __call__(self, request: ModelRequest) -> ModelResponse:
        key = request_hash(request) if self._match == "request" else chunk_hash(request)
        if key in self._responses:
            self.calls += 1
            response: ModelResponse = self._responses[key]
            return response
        if self._fallback is not None:
            return self._fallback(request)
        raise MissingResponse(key)
