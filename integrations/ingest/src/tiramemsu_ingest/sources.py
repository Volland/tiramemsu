"""Conversations and documents, and how they are cut into chunks for the model."""

from __future__ import annotations

from dataclasses import dataclass, field
from datetime import datetime, timezone
from typing import Any, Optional, Sequence, Union
from urllib.parse import quote


def utc(t: Optional[datetime]) -> Optional[datetime]:
    """*t* as an aware UTC time; a naive time is read as UTC."""
    if t is None:
        return None
    return t.replace(tzinfo=timezone.utc) if t.tzinfo is None else t.astimezone(timezone.utc)


def iso(t: Optional[datetime]) -> Optional[str]:
    return None if t is None else utc(t).isoformat().replace("+00:00", "Z")  # type: ignore[union-attr]


@dataclass(frozen=True)
class Message:
    """One message of a conversation."""

    id: str
    text: str
    role: str = "user"
    speaker: Optional[str] = None
    timestamp: Optional[datetime] = None


@dataclass(frozen=True)
class Conversation:
    """Timed messages, identified by *id* (the transaction's ``sys:source``)."""

    id: str
    messages: Sequence[Message]


@dataclass(frozen=True)
class Document:
    """A text with a URI (the transaction's ``sys:source``) and an optional time."""

    uri: str
    text: str
    timestamp: Optional[datetime] = None
    metadata: dict[str, Any] = field(default_factory=dict)

    @property
    def id(self) -> str:
        return self.uri


Source = Union[Conversation, Document]


@dataclass(frozen=True)
class Origin:
    """Where a fact was read: the source, and the message or the character offsets."""

    source_id: str
    message_id: Optional[str] = None
    start: Optional[int] = None
    end: Optional[int] = None
    uri: Optional[str] = None
    timestamp: Optional[datetime] = None

    @property
    def local(self) -> str:
        return self.message_id if self.message_id is not None else f"{self.start}-{self.end}"

    def node(self, base: str) -> str:
        """The IRI of the source node: one per message or document span."""
        return base + quote(self.source_id, safe="") + "/" + quote(self.local, safe="")

    def as_dict(self) -> dict[str, Any]:
        return {
            "sourceId": self.source_id,
            "messageId": self.message_id,
            "start": self.start,
            "end": self.end,
            "uri": self.uri,
            "timestamp": iso(self.timestamp),
        }


@dataclass(frozen=True)
class Chunk:
    """A piece of one source the model reads in one request."""

    index: int
    source: Source
    messages: Sequence[Message] = ()
    start: int = 0
    end: int = 0

    @property
    def text(self) -> str:
        if isinstance(self.source, Document):
            return self.source.text[self.start : self.end]
        return "\n".join(m.text for m in self.messages)

    def render(self) -> str:
        """The chunk as the model sees it."""
        if isinstance(self.source, Document):
            when = iso(self.source.timestamp) or "unknown"
            return f"Document {self.source.uri} (written {when}):\n{self.text}"
        lines = []
        for m in self.messages:
            who = m.speaker or m.role
            when = iso(m.timestamp) or "unknown time"
            lines.append(f"[{m.id}] {who} ({when}): {m.text}")
        return f"Conversation {self.source.id}:\n" + "\n".join(lines)

    def locate(self, quote_text: str) -> Optional[Origin]:
        """The origin of *quote_text*, or ``None`` when it does not occur in the chunk.

        Whitespace and case are ignored. In a conversation the quote must lie inside one
        message; in a document its offsets are found in the chunk.
        """
        needle = _norm(quote_text)
        if not needle:
            return None
        if isinstance(self.source, Document):
            pos = _find(self.text, needle)
            if pos is None:
                return None
            return Origin(
                source_id=self.source.uri,
                start=self.start + pos[0],
                end=self.start + pos[1],
                uri=self.source.uri,
                timestamp=self.source.timestamp,
            )
        for m in self.messages:
            if needle in _norm(m.text):
                return Origin(source_id=self.source.id, message_id=m.id, timestamp=m.timestamp)
        return None


def _norm(text: str) -> str:
    return " ".join(text.split()).casefold()


def _find(text: str, needle: str) -> Optional[tuple[int, int]]:
    """Offsets in *text* of the normalised *needle*, mapping back across whitespace."""
    words = needle.split(" ")
    folded = text.casefold()
    start = 0
    while True:
        first = folded.find(words[0], start)
        if first < 0:
            return None
        pos = first + len(words[0])
        ok = True
        for w in words[1:]:
            j = pos
            while j < len(folded) and folded[j].isspace():
                j += 1
            if j == pos or not folded.startswith(w, j):
                ok = False
                break
            pos = j + len(w)
        if ok:
            return first, pos
        start = first + 1


def chunks(sources: Sequence[Source], *, max_messages: int = 20, max_chars: int = 4000) -> list[Chunk]:
    """Cut every source into chunks: runs of messages, or document spans that break at
    a blank line or a newline when one falls in the second half of the span."""
    out: list[Chunk] = []
    for src in sources:
        if isinstance(src, Conversation):
            msgs = list(src.messages)
            for i in range(0, len(msgs), max_messages):
                out.append(Chunk(len(out), src, messages=msgs[i : i + max_messages]))
        else:
            text = src.text
            pos = 0
            while pos < len(text):
                end = min(len(text), pos + max_chars)
                if end < len(text):
                    cut = text.rfind("\n\n", pos, end)
                    if cut <= pos + max_chars // 2:
                        cut = text.rfind("\n", pos, end)
                    if cut > pos + max_chars // 2:
                        end = cut
                out.append(Chunk(len(out), src, start=pos, end=end))
                pos = end
                while pos < len(text) and text[pos] == "\n":
                    pos += 1
    return out
