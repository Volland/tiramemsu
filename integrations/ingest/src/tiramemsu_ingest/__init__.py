"""Conversations and documents to tiramemsu memory writes, with the caller's model.

The model proposes candidate facts; rules decide each write; conflicts wait for the
caller; nothing is committed until ``plan.apply()``.
"""

__version__ = "0.15.1"

from .ingest import ingest
from .model import (
    FACT_SCHEMA,
    SYSTEM_PROMPT,
    Candidate,
    ChatMessage,
    Embed,
    MissingResponse,
    Model,
    ModelRequest,
    ModelResponse,
    RecordedModel,
    Rejected,
    request_hash,
)
from .plan import IngestPlan, Item, StalePlan, UnresolvedItems
from .resolve import Entity, Match
from .sources import Chunk, Conversation, Document, Message, Origin, chunks
from .timeexpr import resolve as resolve_time
from .vocab import DEFAULT_LABELS, NS, Layers, Predicate, Vocabulary

__all__ = [
    "FACT_SCHEMA", "SYSTEM_PROMPT", "Candidate", "ChatMessage", "Chunk", "Conversation",
    "DEFAULT_LABELS", "Document", "Embed", "Entity", "IngestPlan", "Item", "Layers", "Match",
    "Message", "MissingResponse", "Model", "ModelRequest", "ModelResponse", "NS", "Origin",
    "Predicate", "RecordedModel", "Rejected", "StalePlan", "UnresolvedItems", "Vocabulary",
    "chunks", "ingest", "request_hash", "resolve_time", "__version__",
]
