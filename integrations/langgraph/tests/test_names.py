"""The IRI encoding of namespaces, keys, fields and checkpoints round-trips."""

from __future__ import annotations

import pytest

from tiramemsu_langgraph import _names as N

LABELS = ["plain", "a b", "ü/x", "100%", "a/b/c", "日本語", "x~y_z.-", "?#<>\"'"]


@pytest.mark.parametrize("label", LABELS)
def test_label_round_trip(label: str) -> None:
    assert N.dec(N.enc(label)) == label
    assert "/" not in N.enc(label)
    assert all(c not in N.enc(label) for c in " <>\"{}|\\^`")


def test_namespace_and_item_round_trip() -> None:
    ns = ("a b", "ü/x", "100%")
    assert N.ns_of_graph(N.ns_iri(ns)) == ns
    for key in ["k", "", "x/y", "ü"]:
        assert N.item_of_iri(N.item_iri(ns, key)) == (ns, key)


def test_field_round_trip() -> None:
    for f in ["food", "a b", "x/y", "ü"]:
        assert N.field_of_iri(N.field_iri(f)) == f


def test_checkpoint_round_trip() -> None:
    for thread, ns, cid in [("t1", "", "1ef"), ("a/b", "p:1|c:2", "x y"), ("ü", "%", "")]:
        assert N.ckpt_of_iri(N.ckpt_iri(thread, ns, cid)) == (thread, ns, cid)


def test_foreign_iris_are_not_ours() -> None:
    assert N.ns_of_graph("urn:other:graph") is None
    assert N.item_of_iri("urn:other:item") is None
    assert N.ckpt_of_iri(N.CKPT + "only/two") is None


def test_names_and_thread_labels() -> None:
    assert N.name_iri(N.AGENT, "agent7") == N.AGENT + "agent7"
    assert N.name_iri(N.AGENT, "https://example.org/a") == "https://example.org/a"
    assert N.name_of_iri(N.AGENT, N.name_iri(N.AGENT, "a b")) == "a b"
    assert N.thread_label("t1") == "thread-t1"
    long = N.thread_label("user 42 / session ü" * 5)
    assert long.startswith("thread-user_42") and len(long) <= 7 + 55 + 9
    assert N.thread_label("a b") != N.thread_label("a_b")
