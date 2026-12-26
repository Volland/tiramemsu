"""IRIs of namespaces, items, fields, checkpoints, channel values and writes.

Every label is percent-encoded byte by byte (everything outside
``[A-Za-z0-9._~-]``), so ``/`` separates segments unambiguously and an IRI can be
written into a SPARQL query between ``<`` and ``>`` without escaping.
"""

from __future__ import annotations

import hashlib
import re
from urllib.parse import quote, unquote

BASE = "urn:tiramemsu:lg:"

NS = BASE + "ns/"
ITEM = BASE + "item/"
FIELD = BASE + "field/"
KEY = BASE + "key"
INDEX = BASE + "index"
AGENT = BASE + "agent/"
SOURCE = BASE + "source/"
EMBEDDING = BASE + "embedding/"

CKPT = BASE + "ckpt/"
BLOB = BASE + "blob/"
WRITE = BASE + "write/"
THREAD = BASE + "thread/"

# Checkpointer predicates.
P_IN_THREAD = BASE + "inThread"
P_NS = BASE + "ns"
P_ID = BASE + "id"
P_PARENT = BASE + "parent"
P_TS = BASE + "ts"
P_METADATA = BASE + "metadata"
P_TYPE = BASE + "type"
P_BYTES = BASE + "bytes"
P_CHANNEL = BASE + "channel"
P_CHECKPOINT = BASE + "checkpoint"
P_TASK = BASE + "task"
P_TASK_PATH = BASE + "taskPath"
P_IDX = BASE + "idx"

SYS = "urn:tiramemsu:sys:"
SYS_AUTHOR = SYS + "author"
SYS_SOURCE = SYS + "source"
SYS_REASON = SYS + "reason"
V_CONFIDENCE = "urn:tiramemsu:v:confidence"

RDF_JSON = "http://www.w3.org/1999/02/22-rdf-syntax-ns#JSON"
XSD = "http://www.w3.org/2001/XMLSchema#"
XSD_BASE64 = XSD + "base64Binary"


def enc(label: str) -> str:
    """Percent-encode every UTF-8 byte of *label* outside ``[A-Za-z0-9._~-]``."""
    return quote(label, safe="")


def dec(segment: str) -> str:
    """Invert :func:`enc`."""
    return unquote(segment)


def ns_iri(namespace: tuple[str, ...]) -> str:
    """The named graph of a namespace."""
    return NS + "/".join(enc(label) for label in namespace)


def ns_of_graph(iri: str) -> tuple[str, ...] | None:
    """The namespace a graph IRI names, or ``None`` for a graph of someone else."""
    if not iri.startswith(NS):
        return None
    return tuple(dec(s) for s in iri[len(NS) :].split("/"))


def item_iri(namespace: tuple[str, ...], key: str) -> str:
    """The node of item *key* in *namespace*."""
    return ITEM + "/".join(enc(label) for label in namespace) + "/" + enc(key)


def item_of_iri(iri: str) -> tuple[tuple[str, ...], str] | None:
    """``(namespace, key)`` of an item IRI: the last segment is the key."""
    if not iri.startswith(ITEM):
        return None
    parts = iri[len(ITEM) :].split("/")
    if len(parts) < 2:
        return None
    return tuple(dec(s) for s in parts[:-1]), dec(parts[-1])


def field_iri(field: str) -> str:
    return FIELD + enc(field)


def field_of_iri(iri: str) -> str | None:
    return dec(iri[len(FIELD) :]) if iri.startswith(FIELD) else None


def name_iri(prefix: str, name: str) -> str:
    """An author or source: an absolute IRI is kept, a bare name goes under *prefix*."""
    if re.match(r"^[A-Za-z][A-Za-z0-9+.-]*:", name):
        return name
    return prefix + enc(name)


def name_of_iri(prefix: str, iri: str) -> str:
    return dec(iri[len(prefix) :]) if iri.startswith(prefix) else iri


def thread_iri(thread_id: str) -> str:
    return THREAD + enc(thread_id)


def ckpt_iri(thread_id: str, ns: str, checkpoint_id: str) -> str:
    return CKPT + enc(thread_id) + "/" + enc(ns) + "/" + enc(checkpoint_id)


def ckpt_of_iri(iri: str) -> tuple[str, str, str] | None:
    """``(thread_id, checkpoint_ns, checkpoint_id)`` of a checkpoint IRI."""
    if not iri.startswith(CKPT):
        return None
    parts = iri[len(CKPT) :].split("/")
    if len(parts) != 3:
        return None
    return dec(parts[0]), dec(parts[1]), dec(parts[2])


def blob_iri(thread_id: str, ns: str, channel: str, version: object) -> str:
    return (
        BLOB + enc(thread_id) + "/" + enc(ns) + "/" + enc(channel) + "/" + enc(str(version))
    )


def write_iri(thread_id: str, ns: str, checkpoint_id: str, task_id: str, idx: int) -> str:
    return (
        WRITE
        + enc(thread_id)
        + "/"
        + enc(ns)
        + "/"
        + enc(checkpoint_id)
        + "/"
        + enc(task_id)
        + "/"
        + str(idx)
    )


def thread_label(thread_id: str) -> str:
    """A fork label and file name for a thread: ``thread-<id>`` when the id is short
    and plain, else a sanitized prefix and 8 hex digits of its SHA-256."""
    if re.fullmatch(r"[A-Za-z0-9._-]{1,55}", thread_id):
        return "thread-" + thread_id
    clean = re.sub(r"[^A-Za-z0-9._-]", "_", thread_id)[:55]
    digest = hashlib.sha256(thread_id.encode("utf-8")).hexdigest()[:8]
    return f"thread-{clean}-{digest}"
