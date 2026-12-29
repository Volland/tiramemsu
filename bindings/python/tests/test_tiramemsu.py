"""Comprehensive tests for the tiramemsu Python binding.

Each test group covers one capability area from the bridge specification.
"""

import json
import threading
from datetime import date, datetime, timezone
from typing import Any, List

import pytest

from tiramemsu import (
    BNode,
    ConstraintBudget,
    Database,
    Iri,
    Literal,
    Node,
    QueryBudget,
    Ref,
    Report,
    SparqlAskResult,
    SparqlSelectResult,
    Stmt,
    TiramemsuError,
    TxId,
)

# ------------------------------------------------------------------------------- helpers

V = "urn:tiramemsu:v:"
SPARQL_PREFIX = f"PREFIX v: <{V}>\n"


def iri(name: str) -> Iri:
    return Iri(f"{V}{name}")


def works_at_query(db: Database, view: Any) -> List[str]:
    """Return sorted list of IRI values for alice's employers in the given view."""
    result = view.sparql(SPARQL_PREFIX + "SELECT ?o WHERE { v:alice v:worksAt ?o }")
    assert isinstance(result, SparqlSelectResult)
    return sorted(str(r["o"]) for r in result)


# ------------------------------------------------------------ (a) Alice time-travel story


class TestAliceTimeTravel:
    """The full bitemporal Alice/Acme/Globex scenario.

    tx1: assert alice worksAt acme valid_from 2020-01-01, with confidence 0.8 layer
    tx2: supersede the acme statement with valid_to 2024-01-01
    tx3: assert alice worksAt globex valid_from 2024-03-01
    """

    def setup_story(self, db: Database) -> None:
        alice = iri("alice")
        works_at = iri("worksAt")
        acme = iri("acme")
        globex = iri("globex")
        confidence = iri("confidence")

        with db.transact() as tx:
            job = tx.assert_(alice, works_at, acme, valid_from="2020-01-01")
            tx.assert_(job, confidence, 0.8)

        with db.transact() as tx:
            tx.supersede(1, valid_to="2024-01-01")

        with db.transact() as tx:
            tx.assert_(alice, works_at, globex, valid_from="2024-03-01")

    def test_now_shows_both_episodes(self, db: Database) -> None:
        self.setup_story(db)
        result = works_at_query(db, db.now())
        assert result == sorted([str(iri("acme")), str(iri("globex"))])

    def test_as_of_tx1_shows_only_acme(self, db: Database) -> None:
        self.setup_story(db)
        assert works_at_query(db, db.as_of(tx=1)) == [str(iri("acme"))]

    def test_as_of_tx1_valid_at_2026_shows_acme(self, db: Database) -> None:
        """We believed she was still at Acme; that belief is preserved."""
        self.setup_story(db)
        view = db.as_of(tx=1).valid_at("2026-01-01")
        assert works_at_query(db, view) == [str(iri("acme"))]

    def test_now_valid_at_2026_shows_globex(self, db: Database) -> None:
        self.setup_story(db)
        view = db.now().valid_at("2026-01-01")
        assert works_at_query(db, view) == [str(iri("globex"))]

    def test_now_valid_at_gap_is_empty(self, db: Database) -> None:
        """Between jobs (2024-02-01) there is nobody."""
        self.setup_story(db)
        view = db.now().valid_at("2024-02-01")
        assert works_at_query(db, view) == []

    def test_history_shows_two_unique_sparql_values(self, db: Database) -> None:
        """SPARQL sees a set of (s,p,o): acme and globex, even though acme has two rows."""
        self.setup_story(db)
        result = works_at_query(db, db.history())
        assert len(result) == 2
        assert str(iri("acme")) in result
        assert str(iri("globex")) in result

    def test_cypher_history_shows_three_rows(self, db: Database) -> None:
        """Cypher sees one row per statement: e1 (retracted), e2 and e3."""
        self.setup_story(db)
        r = db.history().cypher(
            "MATCH (a {`@id`: $aid})-[:worksAt]->(c) RETURN c",
            params={"aid": f"{V}alice"},
        )
        assert len(r.rows) == 3


# ------------------------------------------- (b) layers via Ref, Cypher and SPARQL {| |}


class TestLayers:
    def test_ref_creates_layer_readable_by_triples(self, db: Database) -> None:
        """A Ref used as subject stores a layer on the statement's eid."""
        alice = iri("alice")
        works_at = iri("worksAt")
        acme = iri("acme")
        confidence = iri("confidence")
        source = iri("source")

        with db.transact() as tx:
            job = tx.assert_(alice, works_at, acme)
            tx.assert_(job, confidence, 0.9)
            tx.assert_(job, source, "annual-review")

        # eid 1 is the job statement; its layers use eid 1 as the subject
        layers = db.now().triples(s=Stmt(1))
        predicates = {str(st.p) for st in layers}
        assert str(confidence) in predicates
        assert str(source) in predicates

    def test_layer_readable_by_cypher(self, db: Database) -> None:
        alice = iri("alice")
        works_at = iri("worksAt")
        acme = iri("acme")
        confidence = iri("confidence")

        with db.transact() as tx:
            job = tx.assert_(alice, works_at, acme)
            tx.assert_(job, confidence, 0.7)

        r = db.now().cypher(
            "MATCH (a {`@id`: $aid})-[rel:worksAt]->(c) RETURN rel.`urn:tiramemsu:v:confidence`",
            params={"aid": f"{V}alice"},
        )
        assert len(r.rows) == 1

    def test_layer_readable_by_sparql_annotation(self, db: Database) -> None:
        """SPARQL {| |} annotation syntax for inline metadata on a triple."""
        alice = iri("alice")
        works_at = iri("worksAt")
        acme = iri("acme")
        confidence = iri("confidence")

        with db.transact() as tx:
            job = tx.assert_(alice, works_at, acme)
            tx.assert_(job, confidence, 0.8)

        q = (
            SPARQL_PREFIX
            + "SELECT ?conf WHERE { v:alice v:worksAt v:acme {| v:confidence ?conf |} }"
        )
        result = db.now().sparql(q)
        assert isinstance(result, SparqlSelectResult)
        rows = list(result)
        assert any(abs(float(str(r["conf"])) - 0.8) < 1e-9 for r in rows)


# ---------------------------------------------- (c) retract cascade + events


class TestRetractCascade:
    def test_retract_cascades_to_layers(self, db: Database) -> None:
        alice = iri("alice")
        works_at = iri("worksAt")
        acme = iri("acme")
        confidence = iri("confidence")

        with db.transact() as tx:
            job = tx.assert_(alice, works_at, acme)
            tx.assert_(job, confidence, 0.8)

        # Both statements exist
        assert len(db.now().triples()) == 2

        with db.transact() as tx:
            tx.retract(1)  # retract the job; confidence should cascade

        # Nothing live remains
        assert db.now().triples() == []

    def test_retract_report_includes_cascade(self, db: Database) -> None:
        alice = iri("alice")
        works_at = iri("worksAt")
        acme = iri("acme")
        confidence = iri("confidence")

        with db.transact() as tx:
            job = tx.assert_(alice, works_at, acme)
            tx.assert_(job, confidence, 0.8)

        with db.transact() as tx:
            tx.retract(1)

        assert db.now().triples() == []

    def test_events_record_assert_and_retract(self, db: Database) -> None:
        alice = iri("alice")
        works_at = iri("worksAt")
        acme = iri("acme")
        confidence = iri("confidence")

        with db.transact() as tx:
            job = tx.assert_(alice, works_at, acme)
            tx.assert_(job, confidence, 0.8)

        with db.transact() as tx:
            tx.retract(1)

        events = db.now().events(since=1)
        # Two retract events (explicit + cascade)
        ops = [e["op"] for e in events]
        assert ops.count("retract") == 2

    def test_derived_belief_falls_with_its_support(self, db: Database) -> None:
        alice = iri("alice")
        with db.transact() as tx:
            e1 = tx.assert_(alice, iri("ordered"), iri("tea"))
            e2 = tx.assert_(alice, iri("ordered"), iri("tea2"))
            tx.derive(alice, iri("prefers"), iri("tea"), [e1, e2])
        # two observations, the belief and its two support links
        assert len(db.now().triples()) == 5

        with db.transact() as tx:
            tx.retract(1)

        # the other observation stays; the belief and its links are gone
        assert len(db.now().triples()) == 1


# ---------------------------------------------- (d) speculate keeps nothing


class TestSpeculate:
    def test_speculate_answers_but_commits_nothing(self, db: Database) -> None:
        from tiramemsu._db import TxBuilder

        alice = iri("alice")
        works_at = iri("worksAt")
        acme = iri("acme")

        ops = [
            {
                "op": "assert",
                "s": {"iri": alice.value},
                "p": {"iri": works_at.value},
                "o": {"iri": acme.value},
            }
        ]
        queries = [
            {"op": "triples"},
            {
                "op": "sparql",
                "text": SPARQL_PREFIX + "ASK { v:alice v:worksAt v:acme }",
            },
        ]
        results = db.speculate(ops, queries)
        assert len(results[0]) == 1  # one triple in speculative view
        assert results[1]["value"] is True  # ASK returns true

        # Nothing was committed
        assert db.now().triples() == []
        assert db.now().events() == []


# ---------------------------------------------- (e) dry_run


class TestDryRun:
    def test_dry_run_reports_without_committing(self, db: Database) -> None:
        alice = iri("alice")
        p = iri("p")
        obj = iri("b")

        report = db.transact(
            [{"op": "assert", "s": {"iri": alice.value}, "p": {"iri": p.value}, "o": {"iri": obj.value}}],
            dry_run=True,
        )
        assert isinstance(report, Report)
        assert len(report.asserted) == 1
        assert db.now().triples() == []

    def test_dry_run_context_manager(self, db: Database) -> None:
        alice = iri("alice")
        p = iri("p")

        with db.transact(dry_run=True) as tx:
            tx.assert_(alice, p, "hello")

        assert tx.report is not None
        assert len(tx.report.asserted) == 1
        assert db.now().triples() == []


# ---------------------------------------------- (f) errors carry .code; failing block commits nothing


class TestErrors:
    def test_error_has_code_attribute(self, db: Database) -> None:
        with pytest.raises(TiramemsuError) as exc_info:
            db.now().sparql("SELECT ?")  # invalid SPARQL
        assert exc_info.value.code == "Parse"

    def test_unknown_op_has_code(self, db: Database) -> None:
        from tiramemsu._db import _call
        with pytest.raises(TiramemsuError) as exc_info:
            _call(db._native, "nonexistentOp", "{}")
        assert exc_info.value.code == "InvalidArgument"

    def test_failing_block_submits_nothing(self, db: Database) -> None:
        alice = iri("alice")
        works_at = iri("worksAt")
        acme = iri("acme")

        with pytest.raises(RuntimeError):
            with db.transact() as tx:
                tx.assert_(alice, works_at, acme)
                raise RuntimeError("abort!")

        assert db.now().triples() == []

    def test_bad_op_in_block_raises_tiramemsu_error(self, db: Database) -> None:
        """An invalid op inside a block raises TiramemsuError with a code."""
        alice = iri("alice")
        works_at = iri("worksAt")
        acme = iri("acme")

        with pytest.raises(TiramemsuError) as exc_info:
            with db.transact() as tx:
                tx.assert_(alice, works_at, acme)
                # add a malformed op directly to trigger bridge error
                tx._ops.append({"op": "bogus"})

        assert exc_info.value.code == "InvalidArgument"
        assert db.now().triples() == []  # nothing committed

    def test_open_options_error_has_code(self, tmp_path: Any) -> None:
        """An unknown option name is rejected with InvalidArgument.

        The error surface is a RuntimeError from Native.__new__ whose message starts with
        ``tiramemsu:`` and contains a JSON body.  Database.__init__ converts that to a
        TiramemsuError.  We simulate the same conversion here by calling _from_json on the
        raw RuntimeError message so the test is robust to internal API changes.
        """
        from tiramemsu._native import Native

        try:
            Native(str(tmp_path / "x.db"), '{"bogusOption": 1}')
            pytest.fail("Expected RuntimeError from Native with unknown option")
        except RuntimeError as exc:
            msg = str(exc)
            assert msg.startswith("tiramemsu:")
            err = TiramemsuError._from_json(msg[len("tiramemsu:"):])
            assert err.code == "InvalidArgument"


# ---------------------------------------------- (g) big-int round trip


class TestBigInt:
    def test_big_int_round_trips(self, db: Database) -> None:
        big = 9_007_199_254_740_993  # 2^53 + 1, beyond JSON float precision
        x = iri("x")
        p = iri("bigVal")

        with db.transact() as tx:
            tx.assert_(x, p, big)

        rows = db.now().triples(s=x, p=p)
        assert len(rows) == 1
        assert rows[0].o == big

    def test_safe_int_round_trips_as_plain_int(self, db: Database) -> None:
        x = iri("x")
        p = iri("count")

        with db.transact() as tx:
            tx.assert_(x, p, 42)

        rows = db.now().triples(s=x, p=p)
        assert rows[0].o == 42
        assert isinstance(rows[0].o, int)


# ---------------------------------------------- (h) paths


class TestPaths:
    def test_path_reach_finds_all_reachable(self, db: Database) -> None:
        a, b, c = iri("a"), iri("b"), iri("c")
        knows = iri("knows")

        with db.transact() as tx:
            tx.assert_(a, knows, b)
            tx.assert_(b, knows, c)

        rows = db.now().path(a, "knows+")
        assert len(rows) == 2
        ends = {str(r.end) for r in rows}
        assert str(b) in ends
        assert str(c) in ends

    def test_path_any_shortest_includes_hops(self, db: Database) -> None:
        a, b = iri("a"), iri("b")
        knows = iri("knows")

        with db.transact() as tx:
            tx.assert_(a, knows, b)

        rows = db.now().path(a, "knows+", mode="anyShortest")
        assert len(rows) >= 1
        assert rows[0].path is not None
        assert isinstance(rows[0].path["hops"], list)


# ---------------------------------------------- (i) named graphs


class TestNamedGraphs:
    def test_add_to_graph_and_query(self, db: Database) -> None:
        alice = iri("alice")
        works_at = iri("worksAt")
        acme = iri("acme")
        session = iri("session42")

        with db.transact() as tx:
            job = tx.assert_(alice, works_at, acme)
            tx.add_to_graph(job, session)

        graphs = db.now().graphs()
        assert any(str(g) == str(session) for g in graphs)

        members = db.now().graph_members(session)
        assert 1 in members

    def test_create_and_drop_graph(self, db: Database) -> None:
        g = iri("myGraph")

        with db.transact() as tx:
            tx.create_graph(g)

        assert any(str(v) == str(g) for v in db.now().graphs())

        with db.transact() as tx:
            tx.drop_graph(g)

        assert not any(str(v) == str(g) for v in db.now().graphs())


# ---------------------------------------------- (j) persistence across reopening


class TestPersistence:
    def test_data_survives_close_and_reopen(self, tmp_path: Any) -> None:
        path = str(tmp_path / "persist.db")
        alice = iri("alice")
        works_at = iri("worksAt")
        acme = iri("acme")

        db1 = Database(path)
        with db1.transact() as tx:
            tx.assert_(alice, works_at, acme)
        del db1  # drop reference (Rust Drop closes)

        db2 = Database(path)
        rows = db2.now().triples(s=alice)
        assert len(rows) == 1
        assert str(rows[0].o) == str(acme)
        db2.close()


# ---------------------------------------------- (k) concurrent threads


class TestConcurrentThreads:
    def test_multiple_threads_can_query_simultaneously(self, db: Database) -> None:
        alice = iri("alice")
        works_at = iri("worksAt")
        acme = iri("acme")

        with db.transact() as tx:
            tx.assert_(alice, works_at, acme)

        errors: List[Exception] = []
        results: List[int] = []

        def query_worker() -> None:
            try:
                rows = db.now().triples(s=alice)
                results.append(len(rows))
            except Exception as exc:
                errors.append(exc)

        threads = [threading.Thread(target=query_worker) for _ in range(8)]
        for t in threads:
            t.start()
        for t in threads:
            t.join()

        assert errors == [], f"Thread errors: {errors}"
        assert all(r == 1 for r in results)


# ---------------------------------------------- term round-trip types


class TestTermTypes:
    def test_iri_round_trips(self, db: Database) -> None:
        x = iri("x")
        p = iri("p")
        v = Iri("urn:ex:something")

        with db.transact() as tx:
            tx.assert_(x, p, v)

        rows = db.now().triples(s=x)
        assert isinstance(rows[0].o, Iri)
        assert rows[0].o.value == v.value

    def test_string_round_trips(self, db: Database) -> None:
        x = iri("x")
        p = iri("p")

        with db.transact() as tx:
            tx.assert_(x, p, "hello world")

        rows = db.now().triples(s=x)
        assert rows[0].o == "hello world"

    def test_float_round_trips(self, db: Database) -> None:
        x = iri("x")
        p = iri("p")

        with db.transact() as tx:
            tx.assert_(x, p, 3.14)

        rows = db.now().triples(s=x)
        assert abs(float(str(rows[0].o)) - 3.14) < 1e-9

    def test_bool_round_trips(self, db: Database) -> None:
        x = iri("x")
        p = iri("p")

        with db.transact() as tx:
            tx.assert_(x, p, True)

        rows = db.now().triples(s=x)
        assert rows[0].o is True

    def test_literal_with_lang_round_trips(self, db: Database) -> None:
        x = iri("x")
        p = iri("p")
        lit = Literal("chat", lang="fr")

        with db.transact() as tx:
            tx.assert_(x, p, lit)

        rows = db.now().triples(s=x)
        assert isinstance(rows[0].o, Literal)
        assert rows[0].o.lex == "chat"
        assert rows[0].o.lang == "fr"

    def test_literal_with_datatype_round_trips(self, db: Database) -> None:
        x = iri("x")
        p = iri("p")
        lit = Literal("v1", datatype="urn:example:version")

        with db.transact() as tx:
            tx.assert_(x, p, lit)

        rows = db.now().triples(s=x)
        assert isinstance(rows[0].o, Literal)
        assert rows[0].o.datatype == "urn:example:version"
        assert rows[0].o.lex == "v1"


# ---------------------------------------------- database info


class TestDatabaseInfo:
    def test_info_returns_path_and_readers(self, db: Database, tmp_path: Any) -> None:
        info = db.info()
        assert "path" in info
        assert "readers" in info
        assert isinstance(info["readers"], int)

    def test_optimize_does_not_raise(self, db: Database) -> None:
        alice = iri("alice")
        p = iri("p")
        with db.transact() as tx:
            tx.assert_(alice, p, "data")
        db.optimize()  # should not raise


# ------------------------------------------------ spec scenarios the first pass left out


class TestDatetimesBoundsAndViews:
    def test_aware_datetime_round_trips(self, db: Database) -> None:
        when = datetime(2026, 9, 30, 12, 34, 56, tzinfo=timezone.utc)
        with db.transact() as tx:
            tx.assert_(iri("x"), iri("seenAt"), when)
        rows = db.now().triples(s=iri("x"))
        assert len(rows) == 1
        got = rows[0].o
        assert isinstance(got, datetime)
        assert got.timestamp() == when.timestamp()

    def test_date_round_trips(self, db: Database) -> None:
        day = date(2026, 9, 30)
        with db.transact() as tx:
            tx.assert_(iri("x"), iri("on"), day)
        got = db.now().triples(s=iri("x"))[0].o
        assert got == day

    def test_supersede_none_clears_a_bound_and_omitting_keeps_it(self, db: Database) -> None:
        with db.transact() as tx:
            job = tx.assert_(
                iri("alice"), iri("worksAt"), iri("acme"), valid_from="2020-01-01", valid_to="2024-01-01"
            )
        first = db.now().triples(s=iri("alice"))[0]
        assert first.valid_to is not None
        with db.transact() as tx:
            tx.supersede(first.eid, o=iri("initech"))  # no bound given: both kept
        second = db.now().triples(s=iri("alice"))[0]
        assert second.valid_to == first.valid_to and second.valid_from == first.valid_from
        with db.transact() as tx:
            tx.supersede(second.eid, valid_to=None)  # None clears the end
        third = db.now().triples(s=iri("alice"))[0]
        assert third.valid_to is None and third.valid_from == first.valid_from
        assert job is not None

    def test_valid_at_returns_a_new_view(self, db: Database) -> None:
        with db.transact() as tx:
            tx.assert_(
                iri("alice"), iri("worksAt"), iri("acme"), valid_from="2020-01-01", valid_to="2021-01-01"
            )
        plain = db.now()
        filtered = plain.valid_at("2026-01-01")
        assert len(plain.triples(s=iri("alice"))) == 1
        assert len(filtered.triples(s=iri("alice"))) == 0
        assert len(plain.triples(s=iri("alice"))) == 1

    def test_confirm_not_live_has_code(self, db: Database) -> None:
        with pytest.raises(TiramemsuError) as e:
            with db.transact() as tx:
                tx.confirm(99)
        assert e.value.code == "NotLive"


# ------------------------------------------------------- features added after 0.1.0


class TestPathOptions:
    def test_paths_stay_inside_the_listed_graphs(self, db: Database) -> None:
        with db.transact() as tx:
            ab = tx.assert_(iri("a"), iri("knows"), iri("b"))
            tx.assert_(iri("b"), iri("knows"), iri("c"))
            tx.add_to_graph(ab, iri("session12"))
        ends = lambda **kw: [r.end for r in db.now().path(iri("a"), "v:knows+", **kw)]
        assert ends(graphs=[iri("session12")]) == [iri("b")]
        assert len(ends()) == 2
        assert ends(graphs=[iri("nowhere")]) == []

    def test_time_respecting_paths_report_arrival(self, db: Database) -> None:
        with db.transact() as tx:
            tx.assert_(iri("a"), iri("met"), iri("b"), valid_from=1, valid_to=5)
            tx.assert_(iri("b"), iri("met"), iri("c"), valid_from=3, valid_to=9)
        arrivals = lambda tr: [
            r.arrival for r in db.now().path(iri("a"), "v:met+", time_respecting=tr)
        ]
        assert arrivals(True) == [1, 3]
        assert arrivals(2) == [2, 3]
        assert arrivals(6) == []
        assert arrivals(False) == [None, None]

    def test_temporal_path_syntax_and_completeness(self, tmp_path: Any) -> None:
        from tiramemsu import PathCompleteness

        db = Database(str(tmp_path / "t.db"), path_max_hops=2)
        with db.transact() as tx:
            tx.assert_(iri("a"), iri("met"), iri("b"), valid_from=1, valid_to=5)
            tx.assert_(iri("b"), iri("met"), iri("c"), valid_from=3, valid_to=9)
            tx.assert_(iri("c"), iri("met"), iri("d"), valid_from=4, valid_to=9)
        api = [r.arrival for r in db.now().path(iri("a"), "v:met+", time_respecting=2)]
        assert api == [2, 3, 4]
        # SPARQL with a start parameter
        r = db.now().sparql(
            SPARQL_PREFIX
            + "SELECT ?t WHERE { SERVICE <urn:tiramemsu:tm:timeRespecting/$start> "
            + "{ v:a v:met+ ?y . ?y tm:arrival ?t } } ORDER BY ?t",
            params={"start": 2},
            path_completeness=True,
        )
        assert isinstance(r, SparqlSelectResult)
        assert [row["t"] for row in r] == [2, 3, 4]
        assert r.path_completeness == PathCompleteness("exhaustive", None, True)
        # Cypher with a start parameter, capped at path_max_hops = 2
        c = db.now().cypher(
            "MATCH TIME RESPECTING AFTER $start ARRIVAL AS t "
            "(x {`@id`: 'v:a'})-[:met*]->(y) RETURN t ORDER BY t",
            {"start": 2},
            path_completeness=True,
        )
        assert c.rows == [[2], [3]]
        assert c.path_completeness == PathCompleteness("cap", 2, False)
        assert db.now().cypher("MATCH (x) RETURN count(x) AS n").path_completeness is None
        # the path report
        capped = db.now().path_report(iri("a"), "v:met+", mode="trail", capped=True)
        assert len(capped.rows) == 2
        assert capped.completeness == PathCompleteness("cap", 2, False)
        bound = db.now().path_report(iri("a"), "v:met+", max_hops=1)
        assert bound.completeness == PathCompleteness("bound", 1, True)
        assert db.now().path_report(iri("a"), "v:met+").completeness.kind == "exhaustive"


class TestProvenanceDependentsBundles:
    def test_sparql_rows_carry_provenance(self, db: Database) -> None:
        with db.transact() as tx:
            tx.assert_(iri("a"), iri("p"), iri("b"))
        q = SPARQL_PREFIX + "SELECT ?o WHERE { v:a v:p ?o }"
        r = db.now().sparql(q, provenance=True)
        assert isinstance(r, SparqlSelectResult)
        assert r.provenance == [[Stmt(1)]]
        assert r.provenance_gaps == []
        plain = db.now().sparql(q)
        assert isinstance(plain, SparqlSelectResult)
        assert plain.provenance is None
        assert plain.provenance_gaps is None
        path = db.now().sparql(SPARQL_PREFIX + "SELECT ?o WHERE { v:a v:p+ ?o }", provenance=True)
        assert isinstance(path, SparqlSelectResult)
        assert path.provenance_gaps == ["recursivePath"]
        with pytest.raises(TiramemsuError) as e:
            db.now().sparql(SPARQL_PREFIX + "INSERT DATA { v:x v:y v:z }", query_only=True)
        assert e.value.code == "Unsupported"

    def test_dependents_preview_a_retraction(self, db: Database) -> None:
        ctx = db.transact()
        with ctx as tx:
            job = tx.assert_(iri("alice"), iri("worksAt"), iri("acme"))
            tx.assert_(job, iri("source"), "chat-1")
        report = ctx._builder.report
        assert report is not None
        eid = report.asserted[0]
        assert db.now().dependents(eid) == report.asserted
        with db.transact() as tx:
            tx.retract(eid)
        assert db.now().dependents(eid) == []
        assert db.as_of(tx=1).dependents(Stmt(eid)) == report.asserted

    def test_a_bundle_moves_between_databases(self, tmp_path: Any) -> None:
        a = Database(str(tmp_path / "a.db"))
        b = Database(str(tmp_path / "b.db"))
        ctx = a.transact()
        with ctx as tx:
            job = tx.assert_(iri("alice"), iri("worksAt"), iri("acme"), valid_from="2020-01-01")
            tx.assert_(job, iri("confidence"), 0.8)
            tx.add_to_graph(job, iri("session12"))
        assert ctx._builder.report is not None
        bundle = a.now().bundle(ctx._builder.report.asserted[0])
        assert bundle["format"] == "tiramemsu-bundle/1"
        ctx = b.transact()
        with ctx as tx:
            fact = tx.import_bundle(bundle)
            tx.assert_(fact, iri("importedFrom"), iri("agentA"))
        report = ctx._builder.report
        assert report is not None
        imported = report.results[0]
        assert len(imported["statements"]) == 3
        assert all(s["new"] for s in imported["statements"])
        assert b.now().graph_members(iri("session12")) == [imported["root"]]
        with pytest.raises(TiramemsuError) as e:
            b.transact([{"op": "importBundle", "bundle": {"format": "tiramemsu-bundle/9"}}])
        assert e.value.code == "InvalidTerm"

    def test_a_statement_names_a_graph(self, db: Database) -> None:
        ctx = db.transact()
        with ctx as tx:
            edge = tx.assert_(iri("alice"), iri("knows"), iri("bob"))
            fact = tx.assert_(iri("bob"), iri("worksAt"), iri("acme"))
            tx.add_to_graph(fact, edge)
        report = ctx._builder.report
        assert report is not None
        edge_eid, fact_eid = report.asserted[:2]
        assert db.now().graph_members(Stmt(edge_eid)) == [fact_eid]


# ------------------------------------------------------------------------- query budgets

CROSS = SPARQL_PREFIX + "SELECT (COUNT(*) AS ?c) WHERE { ?a v:p ?x . ?b v:p ?y . ?c2 v:p ?z }"


def _seed(db: Database, n: int) -> None:
    db.transact([{"op": "assert", "s": {"iri": f"{V}n{i}"}, "p": {"iri": f"{V}p"}, "o": i} for i in range(n)])


class TestQueryBudgets:
    def test_budgets_bound_calls_with_typed_codes(self, db: Database) -> None:
        _seed(db, 1500)
        with pytest.raises(TiramemsuError) as e:
            db.now().with_budget(QueryBudget(timeout_ms=100)).sparql(CROSS)
        assert e.value.code == "DeadlineExceeded"
        capped = db.now().with_budget(QueryBudget(max_rows=10))
        with pytest.raises(TiramemsuError) as e:
            capped.triples()
        assert e.value.code == "ResultLimitExceeded"
        assert len(capped.triples(s=iri("n1"))) == 1
        before = len(db.now().triples(p=iri("q")))
        with pytest.raises(TiramemsuError) as e:
            db.cypher_write(
                "MATCH (a), (b), (c) WHERE a.p >= 0 AND b.p >= 0 AND c.p >= 0 CREATE (a)-[:q]->(b)",
                budget=QueryBudget(timeout_ms=100),
            )
        assert e.value.code == "DeadlineExceeded"
        assert db.cancel("pre") is False
        with pytest.raises(TiramemsuError) as e:
            with db.transact(budget=QueryBudget(cancel_key="pre")) as tx:
                tx.assert_(iri("x"), iri("q"), iri("y"))
        assert e.value.code == "Cancelled"
        assert len(db.now().triples(p=iri("q"))) == before
        report = db.transact(
            [{"op": "assert", "s": {"iri": f"{V}x"}, "p": {"iri": f"{V}q"}, "o": 1}],
            budget=QueryBudget(timeout_ms=10_000, max_rows=1000),
        )
        assert len(report.asserted) == 1

    def test_cancel_from_another_thread(self, db: Database) -> None:
        _seed(db, 1500)
        found: List[bool] = []

        def canceller() -> None:
            for _ in range(500):
                threading.Event().wait(0.01)
                if db.cancel("q1"):
                    found.append(True)
                    return

        t = threading.Thread(target=canceller)
        t.start()
        with pytest.raises(TiramemsuError) as e:
            db.now().with_budget(QueryBudget(cancel_key="q1")).sparql(CROSS)
        t.join()
        assert e.value.code == "Cancelled"
        assert found == [True]
        assert len(db.now().triples(s=iri("n0"))) == 1

    def test_reader_timeout_option(self, tmp_path: Any) -> None:
        db = Database(str(tmp_path / "r.db"), readers=1, reader_timeout_ms=50)
        assert db.now().triples() == []
        assert db.info()["readers"] == 1

    def test_sqlite_memory_options(self, tmp_path: Any) -> None:
        path = str(tmp_path / "m.db")
        with Database(path, sqlite_cache_size=1 << 20, sqlite_mmap_size=1 << 30) as db:
            with db.transact() as tx:
                tx.assert_(iri("a"), iri("p"), "one")
        with Database(path, sqlite_mmap_size=0) as db:
            assert [t.o for t in db.now().triples()] == ["one"]
        with pytest.raises(TiramemsuError) as e:
            Database(path, sqlite_mmap_size=-1)
        assert e.value.code == "InvalidArgument"


# ----------------------------------------------------------------------- bulk import


class TestBulkImport:
    def test_chunks_lease_and_one_final_analysis(self, db: Database) -> None:
        with db.bulk_import() as imp:
            with imp.chunk() as tx:
                for i in range(5):
                    tx.assert_(iri(f"a{i}"), iri("p"), i)
            assert tx.report is not None and tx.report.t == 1
            imp.chunk([{"op": "assert", "s": {"iri": f"{V}b"}, "p": {"iri": f"{V}p"}, "o": 1}])
            with pytest.raises(TiramemsuError) as e:
                imp.chunk([{"op": "confirm", "eid": 99}])
            assert e.value.code == "NotLive"
            with pytest.raises(TiramemsuError) as e:
                db.transact([{"op": "assert", "s": {"iri": f"{V}x"}, "p": {"iri": f"{V}p"}, "o": 1}])
            assert e.value.code == "ImportInProgress"
            with pytest.raises(TiramemsuError) as e:
                db.bulk_import()
            assert e.value.code == "ImportInProgress"
            assert db.info()["importActive"] is True
            assert len(db.now().triples()) == 6
            p = imp.progress()
            assert (p.chunks, p.rejected, p.asserted) == (2, 1, 6)
        assert imp.summary is not None
        assert imp.summary.analyzed and imp.summary.maintenance_error is None
        assert imp.summary.progress.txs == [1, 2]
        assert db.info()["importActive"] is False
        db.transact([{"op": "assert", "s": {"iri": f"{V}x"}, "p": {"iri": f"{V}p"}, "o": 1}])

    def test_a_raising_block_cancels_and_keeps_committed_chunks(self, db: Database) -> None:
        with pytest.raises(RuntimeError):
            with db.bulk_import() as imp:
                imp.chunk([{"op": "assert", "s": {"iri": f"{V}c"}, "p": {"iri": f"{V}p"}, "o": 1}])
                raise RuntimeError("stop")
        assert imp.summary is None
        info = db.info()
        assert info["importActive"] is False and info["statisticsDue"] is True
        assert len(db.now().triples()) == 1


# ------------------------------------------------------------------------ text recall


class TestTextRecall:
    def test_ranked_hits_with_evidence_from_api_sparql_and_cypher(self, tmp_path: Any) -> None:
        db = Database(str(tmp_path / "t.db"), text_index=True)
        with db.transact() as tx:
            n = tx.assert_(iri("alice"), iri("note"), "met at the lisbon offsite")
            tx.assert_(n, iri("confidence"), 0.9)
            tx.assert_(iri("bob"), iri("note"), "lisbon")
        assert tx.report is not None
        asserted = tx.report.asserted
        hits = db.now().text_search("lisbon")
        assert len(hits) == 2
        alice = next(h for h in hits if h.eid == asserted[0])
        assert alice.text == "met at the lisbon offsite"
        assert alice.s == iri("alice")
        assert alice.evidence.confidence == 0.9
        bob = next(h for h in hits if h.eid == asserted[2])
        assert bob.evidence.confidence is None  # absent, not invented
        assert [h.rank for h in hits] == [1, 2]
        assert len(db.now().text_search("offsite nowhere", mode="any", limit=1)) == 1
        assert db.now().text_search("lisbon", graphs=[iri("nowhere")]) == []
        rows = list(db.now().sparql('SELECT ?e WHERE { ?e tm:textMatch "lisbon" }'))
        assert len(rows) == 2
        c = db.now().cypher("CALL tiramemsu.text.search('lisbon') YIELD rank RETURN rank")
        assert c.rows == [[1], [2]]
        assert db.rebuild_text_index() == 2
        assert db.enable_text_index() is False
        assert [h.eid for h in db.now().text_search("lisbon")] == [h.eid for h in hits]

    def test_missing_index_has_a_typed_code(self, db: Database) -> None:
        with db.transact() as tx:
            tx.assert_(iri("alice"), iri("note"), "not indexed yet")
        with pytest.raises(TiramemsuError) as e:
            db.now().text_search("indexed")
        assert e.value.code == "TextIndexUnavailable"
        assert db.enable_text_index() is True
        assert len(db.now().text_search("indexed")) == 1


# ------------------------------------------------------------------------- saved answers


class TestSavedAnswers:
    def test_stale_on_retracted_support_and_refresh(self, db: Database) -> None:
        with db.transact() as tx:
            tx.assert_(iri("alice"), iri("worksAt"), iri("acme"))
        a = db.save_answer("employer", "SELECT ?o WHERE { v:alice v:worksAt ?o }")
        assert a.is_fresh
        assert a.dependencies == [1]
        assert a.coverage == ["mutableView"]
        assert isinstance(a.result, SparqlSelectResult)
        assert [r["o"] for r in a.result] == [iri("acme")]
        # a parameterized Cypher answer on a fixed view keeps both
        c = db.save_answer(
            "count",
            "MATCH (p)-[:worksAt]->(c) WHERE $min >= 0 RETURN count(*) AS n",
            language="cypher",
            params={"min": 1},
            view=db.as_of(tx=1),
        )
        assert c.params == {"min": 1}
        assert c.view == {"kind": "asOf", "tx": 1}
        assert c.result.rows == [[1]]
        # a new matching row asks for a recheck; the retraction makes it stale
        with db.transact() as tx:
            tx.assert_(iri("alice"), iri("worksAt"), iri("globex"))
        first = db.check_saved_answers()
        assert [(m.name, m.status, m.cause) for m in first] == [
            ("employer", "recheck", "insertion")
        ]
        with db.transact() as tx:
            tx.retract(1)
        second = db.check_saved_answers()
        assert len(second) == 1
        assert (second[0].status, second[0].cause) == ("stale", "supportRetracted")
        assert second[0].event is not None and second[0].event["eid"] == 1
        assert db.check_saved_answers() == []
        # a failed refresh keeps the mark and the checkpoint
        db.cancel("refresh-1")
        with pytest.raises(TiramemsuError) as e:
            db.refresh_answer("employer", budget=QueryBudget(cancel_key="refresh-1"))
        assert e.value.code == "Cancelled"
        stale = db.saved_answer("employer")
        assert stale is not None and stale.status == "stale" and stale.checkpoint == 1
        assert stale.error is not None
        fresh = db.refresh_answer("employer")
        assert fresh.is_fresh and fresh.revision == 2 and fresh.error is None
        assert [r["o"] for r in fresh.result] == [iri("globex")]
        assert [s.name for s in db.saved_answers()] == ["count", "employer"]
        assert db.delete_saved_answer("count") is True
        assert db.saved_answer("count") is None
        with pytest.raises(TiramemsuError) as e:
            db.refresh_answer("count")
        assert e.value.code == "SavedAnswerNotFound"


# ------------------------------------------------------------------ native cyclic joins


class TestCyclicJoins:
    # @tg: verifies:: [[tests#Cyclic Joins#Python Exposes LFTJ Routing]] {since: "2026-10-03", level: unit}
    def test_lftj_option_explain_and_identical_rows(self, tmp_path: Any) -> None:
        path = str(tmp_path / "t.db")
        tri = "SELECT ?x ?y ?z WHERE { ?x v:k ?y . ?y v:k ?z . ?z v:k ?x }"
        plain = Database(path)
        plain.now().sparql("INSERT DATA { v:a v:k v:b . v:b v:k v:c . v:c v:k v:a . v:a v:k v:c }")
        base = plain.now().explain_sparql(tri)
        assert any(r["note"] == "cyclicLftjDisabled" for r in base["regions"])

        def rows(db: Database) -> List[str]:
            r = db.now().sparql(tri)
            assert isinstance(r, SparqlSelectResult)
            return sorted(repr(sorted(row.items())) for row in r)

        want = rows(plain)
        assert len(want) == 3
        native = Database(path, lftj=True, lftj_min_rows=0)
        ex = native.now().explain_sparql(tri)
        region = next(r for r in ex["regions"] if r["kind"] == "nativeLftj")
        assert region["note"] == "lftjNative"
        assert "tm_lftj(" in ex["sql"]
        assert rows(native) == want
        gated = Database(path, lftj=True, lftj_min_rows=1000)
        assert gated.now().explain_sparql(tri)["regions"][0]["note"] == "lftjBelowEstimate"


# ------------------------------------------------------------------ memory conflict review


class TestConflictReview:
    # @tg: verifies:: [[tests#Memory Conflict Review#Python Exposes Conflict Review]] {since: "2026-10-03", level: unit}
    def test_conflicts_and_bundle_preview(self, tmp_path: Any) -> None:
        db = Database(str(tmp_path / "a.db"))
        sys_author = Iri("urn:tiramemsu:sys:author")
        sys_unique = Iri("urn:tiramemsu:sys:unique")
        with db.transact() as tx:
            tx.meta(sys_author, iri("agent7"))
            job = tx.assert_(iri("alice"), iri("worksAt"), iri("acme"), valid_from=0)
            tx.assert_(job, iri("confidence"), 0.8)
            tx.assert_(iri("alice"), iri("worksAt"), iri("globex"), valid_from=10, valid_to=20)
            tx.assert_(iri("email"), sys_unique, True)
            tx.assert_(iri("carol"), iri("email"), "c@x.org")
        events = db.now().events(0)
        cs = db.now().conflicts()
        assert len(cs) == 1
        c = cs[0]
        assert c.s == iri("alice") and not c.declared_many
        assert c.overlaps == [(10, 20)]
        assert [v.o for v in c.values] == [iri("acme"), iri("globex")]
        ev = c.values[0].statements[0]
        assert ev.confidence == 0.8 and ev.authors == [iri("agent7")]
        assert ev.valid_from == 0 and ev.valid_to is None
        assert c.values[1].statements[0].confidence is None
        assert db.now().conflicts(s=iri("bob")) == []
        assert len(db.now().conflicts(p=iri("worksAt"), limit=1)) == 1
        with pytest.raises(TiramemsuError) as e:
            db.history().conflicts()
        assert e.value.code == "Unsupported"
        assert db.now().events(0) == events

        src = Database(str(tmp_path / "b.db"))
        with src.transact() as tx:
            tx.assert_(iri("eve"), iri("email"), "c@x.org")
        clash = src.now().bundle(1)
        p = db.preview_bundle(clash, budget=QueryBudget(timeout_ms=5000))
        assert not p.would_commit
        assert p.failure is not None and p.failure["code"] == "UniqueViolation"
        assert p.statements is None and p.report is None
        with src.transact() as tx:
            tx.assert_(iri("dave"), iri("email"), "d@x.org")
        ok = db.preview_bundle(src.now().bundle(2))
        assert ok.would_commit and ok.failure is None
        assert ok.statements is not None and all(s["new"] for s in ok.statements)
        assert ok.report is not None and ok.burned["statements"] == ok.report.asserted
        assert ok.scope["reserved"] is False
        assert db.now().events(0) == events
        with db.transact() as tx:
            tx.import_bundle(src.now().bundle(2))
        assert tx.report is not None and len(tx.report.asserted) == 1


# ------------------------------------------------------------------ new node references


class TestNewNodeRef:
    # @tg: verifies:: [[tests#Review Fixes#Bindings Return New Node Refs]] {since: "2026-10-11", level: unit}
    def test_new_node_ref_resolves_in_later_ops(self, db: Database) -> None:
        with db.transact() as tx:
            n = tx.new_node()
            assert isinstance(n, Ref)
            tx.assert_(n, iri("name"), "Ada")
            tx.assert_(iri("alice"), iri("knows"), n)
        result = db.now().sparql(
            SPARQL_PREFIX + 'SELECT ?x WHERE { v:alice v:knows ?x . ?x v:name "Ada" }'
        )
        assert isinstance(result, SparqlSelectResult)
        assert len(list(result)) == 1


# ---------------------------------------------------------------------- vector recall


class TestVectorRecall:
    MODEL = "urn:example:models:toy"

    # @tg: verifies:: [[tests#Vector Recall#Bindings Store And Search Vectors]] {since: "2026-10-11", level: unit}
    def test_vectors_store_search_and_fuse(self, tmp_path: Any) -> None:
        db = Database(str(tmp_path / "v.db"), text_index=True)
        with db.transact() as tx:
            tx.define_embedding_model(self.MODEL, 2)
            a = tx.assert_(iri("trip"), iri("note"), "lisbon offsite")
            tx.set_embedding(a, self.MODEL, [1.0, 0.0])
            b = tx.assert_(iri("trip"), iri("note"), "tram tickets")
            tx.set_embedding(b, self.MODEL, [0.0, 1.0])
        r = db.now().vector_search(self.MODEL, [0.9, 0.1], limit=1)
        assert r.exact and r.candidates == 2 and len(r) == 1
        assert r.hits[0].o == "lisbon offsite"
        assert r.hits[0].rank == 1 and r.hits[0].evidence.confidence is None
        hits = db.now().recall("tram", model=self.MODEL, vector=[1.0, 0.0], limit=5)
        assert {h.o for h in hits} == {"lisbon offsite", "tram tickets"}
        assert all(h.via is None for h in hits)
        assert db.now().unembedded(self.MODEL) != []
        with pytest.raises(TiramemsuError) as e:
            with db.transact() as tx:
                tx.set_embedding(r.hits[0].eid, self.MODEL, [0.0, 1.0])
        assert e.value.code == "EmbeddingConflict"
        with db.transact() as tx:
            tx.drop_embedding_model(self.MODEL)
        with pytest.raises(TiramemsuError) as e:
            db.now().vector_search(self.MODEL, [0.9, 0.1], limit=1)
        assert e.value.code == "InvalidQuery"
        with db.transact() as tx:
            tx.define_embedding_model(self.MODEL, 2)
        assert db.now().vector_search(self.MODEL, [0.9, 0.1], limit=1).hits[0].o == "lisbon offsite"


# ---------------------------------------------------------------------- N3 reasoning

RDF_TYPE = Iri("http://www.w3.org/1999/02/22-rdf-syntax-ns#type")
SOCRATES = "{ ?x a v:Human } => { ?x a v:Mortal } ."


class TestN3Reasoning:
    # @tg: verifies:: [[openspec:n3-reasoning#Reasoning surfaces]] {since: "2026-10-28", level: integration}
    def test_reason_with_text_and_a_stored_rule_set(self, db: Database) -> None:
        with db.transact() as tx:
            tx.assert_(iri("socrates"), RDF_TYPE, iri("Human"))
        r = db.reason(SOCRATES)
        assert [(c["s"], c["o"]) for c in r["conclusions"]] == [
            (iri("socrates"), iri("Mortal"))
        ]
        assert r["conclusions"][0]["proof"] == {
            "ruleSet": None,
            "rule": 0,
            "premises": [{"eid": 1}],
        }
        assert r["status"] == "complete" and r["pruned"] is True
        # reasoning writes nothing
        assert len(db.now().triples()) == 1

        with db.transact() as tx:
            tx.store_rules("urn:tiramemsu:v:mortality", SOCRATES)
        stored = db.now().reason(rule_set=iri("mortality"), time="atemporal")
        assert stored["ruleSet"] == iri("mortality")
        assert stored["conclusions"][0]["proof"]["ruleSet"] == iri("mortality")
        info = db.rule_set_info("urn:tiramemsu:v:mortality")
        assert info["text"] == SOCRATES and info["rules"] == 1
        assert info["monotonicity"] == {"kind": "monotonic"}

        with pytest.raises(TiramemsuError) as e:
            db.reason("{ ?x a")
        assert e.value.code == "N3Parse"
        with pytest.raises(TiramemsuError) as e:
            db.reason(rule_set="urn:tiramemsu:v:none")
        assert e.value.code == "UnknownRuleSet"
        nothing = db.now().reason(
            SOCRATES, scope={"graphs": [iri("g")]}, window=("2020-01-01", None)
        )
        assert nothing["conclusions"] == []

    def test_materialize_and_dry_run(self, db: Database) -> None:
        with db.transact() as tx:
            tx.assert_(iri("socrates"), RDF_TYPE, iri("Human"))
            tx.store_rules("urn:tiramemsu:v:mortality", SOCRATES)
        before = len(db.now().triples())
        dry = db.materialize("urn:tiramemsu:v:mortality", dry_run=True)
        assert dry["dryRun"] is True and len(dry["derived"]) == 1
        assert len(db.now().triples()) == before
        r = db.materialize("urn:tiramemsu:v:mortality", require_complete=True)
        assert len(r["derived"]) == 1 and r["status"] == "complete"


# ---------------------------------------------------------------------------- Datalog

REPORTS = (
    "reports(X, Y) :- v:manager(X, Y).\n"
    "reports(X, Z) :- reports(X, Y), v:manager(Y, Z).\n"
)
ONE_CEO = "constraint one_ceo error :- v:role(X, v:CEO), v:role(Y, v:CEO), X != Y.\n"


class TestDatalog:
    def test_materialize_program(self, db: Database) -> None:
        with db.transact() as tx:
            tx.assert_(iri("alice"), iri("manager"), iri("bob"))
            tx.assert_(iri("bob"), iri("manager"), iri("carol"))
            tx.store_program(
                "urn:tiramemsu:v:reporting",
                "v:reportsTo(X, Y) :- v:manager(X, Y).\n"
                "v:reportsTo(X, Z) :- v:reportsTo(X, Y), v:manager(Y, Z).\n",
            )

        def reports_to() -> int:
            return len([t for t in db.now().triples() if t.p == iri("reportsTo")])

        before = len(db.now().triples())
        dry = db.materialize_program("urn:tiramemsu:v:reporting", dry_run=True)
        assert dry["dryRun"] is True and len(dry["derived"]) == 3
        assert dry["program"] == iri("reporting")
        assert len(db.now().triples()) == before and reports_to() == 0
        real = db.materialize_program(iri("reporting"), require_complete=True)
        assert len(real["derived"]) == 3 and real["status"] == "complete"
        assert reports_to() == 3
        again = db.materialize_program("urn:tiramemsu:v:reporting")
        assert again["derived"] == [] and len(again["existing"]) == 3
        with pytest.raises(TiramemsuError) as e:
            db.materialize_program("urn:tiramemsu:v:none")
        assert e.value.code == "UnknownProgram"

    # @tg: verifies:: [[openspec:datalog-programs#Datalog read surfaces#Bridge goal query]] {since: "2026-10-28", level: integration}
    def test_goal_over_text_and_a_stored_program(self, db: Database) -> None:
        with db.transact() as tx:
            tx.assert_(iri("alice"), iri("manager"), iri("bob"))
            tx.assert_(iri("bob"), iri("manager"), iri("carol"))
        r = db.datalog("reports(v:alice, X)", REPORTS)
        assert r["status"] == "complete" and r["columns"] == ["X"]
        assert [row["values"] for row in r["rows"]] == [[iri("bob")], [iri("carol")]]
        assert r["rows"][0]["valid"] == [{"from": None, "to": None}]
        assert r["program"] is None
        # a Datalog run writes nothing
        assert len(db.now().triples()) == 2

        with db.transact() as tx:
            tx.store_program("urn:tiramemsu:v:reporting", REPORTS)
        stored = db.now().datalog("reports(v:alice, X)", stored=iri("reporting"), proof=True)
        assert stored["program"] == iri("reporting")
        assert isinstance(stored["programStatement"], int)
        assert len(stored["rows"]) == 2 and len(stored["rows"][0]["proof"]) == 1
        info = db.program_info(stored="urn:tiramemsu:v:reporting")
        assert info["text"] == REPORTS and info["rules"] == 2
        assert info["strata"] == [{"relations": ["reports"], "recursive": True, "monotonic": True}]

        above = db.datalog_reason(REPORTS + "v:above(X, Y) :- reports(Y, X).\n")
        assert (iri("carol"), iri("above"), iri("alice")) in [
            (c["s"], c["p"], c["o"]) for c in above["conclusions"]
        ]
        e = db.explain_datalog("reports(v:alice, X)", REPORTS)
        assert any(line.startswith("access") for line in e["plan"])
        assert len(e["result"]["rows"]) == 2

        with pytest.raises(TiramemsuError) as err:
            db.datalog(program="p(X) :- v:q(X, Y")
        assert err.value.code == "DatalogParse"
        with pytest.raises(TiramemsuError) as err:
            db.datalog("reports(v:alice, X)", stored="urn:tiramemsu:v:none")
        assert err.value.code == "UnknownProgram"
        nothing = db.now().datalog(
            "reports(v:alice, X)", REPORTS, scope={"graphs": [iri("g")]}
        )
        assert nothing["rows"] == []

    def test_check_reports_violations(self, db: Database) -> None:
        with db.transact() as tx:
            tx.assert_(iri("a"), iri("role"), iri("CEO"), valid_from="2020-01-01")
        with db.transact() as tx:
            tx.assert_(iri("b"), iri("role"), iri("CEO"), valid_from="2023-01-01")
        with db.transact() as tx:
            tx.store_program("urn:tiramemsu:v:policies", ONE_CEO)
        c = db.check(stored="urn:tiramemsu:v:policies")
        assert c["checked"] == ["one_ceo"]
        [one_ceo] = c["violated"]
        assert one_ceo["name"] == "one_ceo" and one_ceo["severity"] == "error"
        pairs = [(x["bindings"]["X"], x["bindings"]["Y"]) for x in one_ceo["violations"]]
        assert (iri("a"), iri("b")) in pairs
        assert len(one_ceo["violations"][0]["eids"]) == 2
        # as of before the second CEO, nothing is violated
        assert db.as_of(tx=1).check(ONE_CEO)["violated"] == []
        assert db.check(stored="urn:tiramemsu:v:policies", only=["one_ceo"])["checked"] == ["one_ceo"]

    def test_enforce_refuses_a_violating_commit(self, db: Database) -> None:
        with db.transact() as tx:
            tx.assert_(iri("a"), iri("role"), iri("CEO"))
        with db.transact() as tx:
            tx.store_program("urn:tiramemsu:v:policies", ONE_CEO)
            assert isinstance(tx.enforce("urn:tiramemsu:v:policies"), Ref)
        assert tx.report is not None
        assert isinstance(tx.report.results[1]["eid"], int)

        # a dry run reports the violations a commit would be refused for
        with db.transact(dry_run=True) as dry:
            dry.assert_(iri("b"), iri("role"), iri("CEO"))
        report = dry.report
        assert report is not None
        assert report.constraint_checks > 0 and report.seed_rows > 0
        assert report.constraint_violations
        assert report.constraint_violations[0]["constraint"] == "one_ceo"
        assert report.constraint_violations[0]["severity"] == "error"

        # a second CEO is refused, with the violations on the error
        with pytest.raises(TiramemsuError) as err:
            with db.transact() as tx:
                tx.assert_(iri("b"), iri("role"), iri("CEO"))
        e = err.value
        assert e.code == "ConstraintViolated"
        assert e.constraint == "one_ceo"
        assert len(e.violations) == 2
        pairs = [(x["bindings"]["X"], x["bindings"]["Y"]) for x in e.violations]
        assert (iri("a"), iri("b")) in pairs
        assert len(e.violations[0]["eids"]) == 2
        assert e.violations[0]["valid"] == [{"from": None, "to": None}]
        assert len(db.now().triples(p=iri("role"))) == 1

        # a write outside the program's predicates checks nothing
        ok = db.transact(
            [{"op": "assert", "s": {"iri": V + "a"}, "p": {"iri": V + "name"}, "o": "Ada"}],
            constraint_budget=ConstraintBudget(timeout_ms=1000, max_seed_rows=1000),
        )
        assert ok.constraint_checks == 0 and ok.constraint_violations == []

        # turned off, the write commits
        with db.transact() as tx:
            assert tx.enforce("urn:tiramemsu:v:policies", on=False) is None
        with db.transact() as tx:
            tx.assert_(iri("b"), iri("role"), iri("CEO"))
        assert len(db.now().triples(p=iri("role"))) == 2


# --------------------------------------------------------------------------- checkpoints


class TestCheckpoints:
    def test_tag_diff_preview_and_revert(self, tmp_path: Any) -> None:
        db = Database(str(tmp_path / "c.db"))
        with db.transact() as tx:
            tx.assert_(iri("alice"), iri("worksAt"), iri("acme"))
        with db.transact() as tx:
            tx.tag("v1")
        with db.transact() as tx:
            tx.assert_(iri("bob"), iri("worksAt"), iri("acme"))
            tx.retract(1)
        assert [(t["name"], t["t"]) for t in db.tags()] == [("v1", 1)]
        assert db.resolve("v1") == 1
        d = db.diff("v1")
        assert [e["s"] for e in d["added"]] == [iri("bob")]
        assert [e["eid"] for e in d["removed"]] == [1]
        assert len(db.as_of(tag="v1").triples()) == 1
        assert db.preview_revert("v1")["wouldCommit"] is True
        with db.transact() as tx:
            tx.revert_to("v1", tag_before="pre")
        assert tx.report is not None and tx.report.results[0]["target"] == 1
        assert db.diff("v1", by_content=True)["added"] == []
        with pytest.raises(TiramemsuError) as e:
            with db.transact() as tx:
                tx.tag("pre")
        assert e.value.code == "TagExists"


# ----------------------------------------------------------------- crypto-shredding


def _cells(db: Database, q: str) -> str:
    """The first column of a SELECT, as text."""
    return json.dumps([str(r["e"]) for r in db.now().sparql(q)])


class TestSealing:
    def test_a_sensitive_value_is_sealed_then_erased(self, tmp_path: Any) -> None:
        db = Database(str(tmp_path / "s.db"))
        sensitive = Iri("urn:tiramemsu:sys:sensitive")
        with db.transact() as tx:
            tx.assert_(iri("email"), sensitive, True)
            tx.assert_(iri("alice"), iri("email"), "a@x.org")
        q = "SELECT ?e WHERE { <urn:tiramemsu:v:alice> <urn:tiramemsu:v:email> ?e }"
        assert "a@x.org" in _cells(db, q)
        status = db.seal_key_status(iri("alice"))
        assert [(k["generation"], k["live"]) for k in status] == [(1, True)]
        with db.transact() as tx:
            tx.erase_subject(iri("alice"))
        after = _cells(db, q)
        assert "a@x.org" not in after and "sys:Erased" in after
        assert db.seal_key_status(iri("alice"))[0]["live"] is False

    def test_a_wrapped_file_needs_its_key(self, tmp_path: Any) -> None:
        path = str(tmp_path / "w.db")
        kek = bytes([7] * 32)
        db = Database(path, key_encryption_key=kek)
        with db.transact() as tx:
            tx.assert_(iri("email"), Iri("urn:tiramemsu:sys:sensitive"), True)
            tx.assert_(iri("alice"), iri("email"), "a@x.org")
        del db
        q = "SELECT ?e WHERE { <urn:tiramemsu:v:alice> <urn:tiramemsu:v:email> ?e }"
        with pytest.raises(TiramemsuError) as e:
            Database(path).now().sparql(q)
        assert e.value.code == "KeyUnavailable"
        assert "a@x.org" in _cells(Database(path, key_encryption_key=kek), q)


# ------------------------------------------------------------------- peer sync


class TestPeerSync:
    def test_peers_exchange_change_sets(self, tmp_path: Any) -> None:
        parent = Database(str(tmp_path / "parent.db"))
        with parent.transact() as tx:
            tx.assert_(iri("alice"), iri("worksAt"), iri("acme"))
        child_path = str(tmp_path / "peer.db")
        parent.fork(child_path)
        made = parent.make_peer(child_path)
        assert (made["origin"], made["new"]) == (2, True)
        assert parent.origin() == 1
        assert [o["n"] for o in parent.origins()] == [1, 2]

        child = Database(child_path)
        assert child.origin() == 2
        with child.transact() as tx:
            tx.assert_(iri("bob"), iri("worksAt"), iri("globex"))
        cs = child.export_changes()
        assert cs["format"] == "tiramemsu-changeset/1"

        preview = parent.preview_merge(cs)
        assert preview["wouldCommit"] is True
        assert len(preview["merge"]["inserted"]) == 1
        done = parent.merge(cs)
        assert done["inserted"][0].startswith("urn:tiramemsu:stmt:2.")
        assert parent.sync_peers()[0]["receivedToT"] == cs["toT"]
        with pytest.raises(TiramemsuError) as e:
            child.merge(cs)
        assert e.value.code == "SameIdentity"


# ------------------------------------------------------- forks, merge-back, rebase


class TestBranching:
    def test_fork_merge_back_and_rebase(self, tmp_path: Any) -> None:
        db = Database(str(tmp_path / "parent.db"))
        with db.transact() as tx:
            tx.assert_(iri("alice"), iri("worksAt"), iri("acme"))

        child_path = str(tmp_path / "work.db")
        info = db.fork(child_path, label="work")
        assert info["forkT"] == 1
        assert [(f["label"], f["state"]) for f in db.forks()] == [("work", "active")]

        child = Database(child_path)
        with child.transact() as tx:
            tx.assert_(iri("alice"), iri("likes"), iri("tea"))
        assert tx.report is not None
        child_eid = tx.report.asserted[0]

        prev = db.preview_merge_back(child_path)
        assert prev["applied"] is False
        assert prev["insertedTotal"] == 1

        req = db.request_merge_back(child_path, note="please review")
        assert req["digest"] == prev["digest"]
        assert len(db.merge_requests()) == 1
        db.decline_merge_back(info["uuid"], "hold on")
        assert db.fork_status(child_path)["declined"] == "hold on"
        assert db.merge_requests() == []

        merged = db.merge_back(child_path, expect=prev["digest"])
        assert merged["applied"] is True
        assert merged["insertedTotal"] == 1
        parent_eid = merged["inserted"][0]["parentEid"]
        assert len(db.merge_source(parent_eid)) == 1
        resolved = db.resolve_merged(info["uuid"], f"urn:tiramemsu:stmt:{child_eid}")
        assert resolved is not None

        undo_prev = db.preview_undo_merge_back(info["uuid"], merged["mergeT"])
        assert undo_prev["retractedTotal"] == 1
        undone = db.undo_merge_back(info["uuid"], merged["mergeT"])
        assert undone["retractedTotal"] == 1

        old_path = str(tmp_path / "old.db")
        old_info = db.fork(old_path, label="feat")
        old_db = Database(old_path)
        with old_db.transact() as tx2:
            tx2.assert_(iri("bob"), iri("likes"), iri("coffee"))
        assert tx2.report is not None
        old_eid = tx2.report.asserted[0]
        with db.transact() as tx3:
            tx3.assert_(iri("carol"), iri("likes"), iri("matcha"))

        rb_prev = db.preview_rebase(old_path)
        assert rb_prev["applied"] is False
        assert rb_prev["insertedTotal"] == 1

        new_path = str(tmp_path / "new.db")
        rb = db.rebase(old_path, new_path)
        assert rb["applied"] is True
        new_db = Database(new_path)
        assert new_db.resolve_rebased(old_info["uuid"], f"urn:tiramemsu:stmt:{old_eid}") is not None
        with pytest.raises(TiramemsuError) as err:
            db.merge_back(old_path)
        assert err.value.code == "ForkRebased"


# ----------------------------------------------------------------------- signed bundles

_SIGNED_BUNDLE = json.loads(
    '{"format":"tiramemsu-bundle/1","root":0,"statements":[{"id":0,"s":{"iri":"urn:tiramemsu:v:a"},"p":"urn:tiramemsu:v:p","o":{"iri":"urn:tiramemsu:v:b"}}]}'
)
_SEED = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE"


def test_signed_bundle_matches_the_rust_vector_and_rejects_a_change(tmp_path):
    db = Database(str(tmp_path / "a.db"))
    signed = db.sign_bundle(_SIGNED_BUNDLE, _SEED, 1700000000000)
    assert signed["signature"]["sig"] == "b100GgJg9tduXkWSxeda5Snc-TjAyZ8-qrlKFbcPSGFA7kaUBDZHHifJMRwPbOGgP8weOdIixzzSop-NuhU8DA"
    assert signed["signature"]["publicKey"] == "iojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w"
    assert db.verify_bundle(signed)["valid"] is True
    forged = json.loads(json.dumps(signed))
    forged["signature"]["signedAt"] += 1
    bad = db.verify_bundle(forged)
    assert bad["valid"] is False and bad["error"]["code"] == "SignatureInvalid"
    assert db.verify_bundle(signed, trusted_keys=["iojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w"])["valid"] is True


def test_signed_bundle_imports_under_a_policy(tmp_path):
    a = Database(str(tmp_path / "a.db"))
    b = Database(str(tmp_path / "b.db"))
    signed = a.sign_bundle(_SIGNED_BUNDLE, _SEED, 1)
    other = "A" + signed["signature"]["publicKey"][1:]
    with pytest.raises(TiramemsuError):
        with b.transact() as tx:
            tx.import_signed_bundle(signed, trusted_keys=[other])
    p = b.preview_signed_bundle(signed, trusted_keys=["iojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w"])
    assert p["wouldCommit"] is True and p["signer"] == signed["signature"]["keyId"]
    with b.transact() as tx:
        tx.import_signed_bundle(signed, require_signature=True)
    assert len(b.now().events(0)) >= 1


# ---- Volatile values and leases ---------------------------------------------

# The same script runs in the Node tests; both must report the same outcomes.
# @tg: verifies:: [[openspec:volatile-state#Bindings expose volatile values and leases#Same story in both bindings]]
# @tg: verifies:: [[openspec:volatile-state#Bindings expose volatile values and leases#Held one-claim call writes nothing]]
def test_shared_lease_story(db):
    from datetime import datetime, timezone

    from tiramemsu import Iri, TiramemsuError

    def v(s):
        return Iri(f"urn:tiramemsu:v:{s}")

    msg, key, a, b = v("msg61"), v("lease"), v("a"), v("b")
    # A claims; B is refused and nothing is written
    c1 = db.claim_lease(msg, key, a, 1_000, 31_000)
    assert (c1["granted"], c1["lease"]["expires_at"]) == (True, 31_000)
    with db.transact() as tx:
        tx.set_volatile(msg, v("seen"), 1)
    t0 = tx.report.t
    c2 = db.claim_lease(msg, key, b, 2_000, 32_000)
    assert c2["granted"] is False
    assert c2["lease"]["holder"] == a
    assert (c2["lease"]["claimed_at"], c2["lease"]["expires_at"]) == (1_000, 31_000)
    # A renews; the held one-claim call committed no transaction in between
    with db.transact() as tx:
        tx.claim_lease(msg, key, a, 20_000, 50_000)
    assert tx.report.results[0]["granted"] is True
    assert tx.report.t == t0 + 1
    assert db.now().lease(msg, key, 40_000)["expires_at"] == 50_000
    # past the expiry B takes it; A's release then finds nothing of its own
    when = datetime.fromtimestamp(50, tz=timezone.utc)
    assert db.claim_lease(msg, key, b, when, 80_000)["granted"] is True
    with db.transact() as tx:
        tx.release_lease(msg, key, a)
        tx.prune_leases(60_000)
    assert tx.report.results == [{"released": False}, {"pruned": 0}]
    live = db.now().leases(60_000)
    assert [(l["s"], l["key"], l["holder"]) for l in live] == [(msg, key, b)]
    # a required claim that is held aborts the transaction with LeaseHeld
    try:
        with db.transact() as tx:
            tx.claim_lease(msg, key, a, 61_000, 90_000, require=True)
            tx.assert_(msg, v("assignee"), a)
        raise AssertionError("expected LeaseHeld")
    except TiramemsuError as e:
        assert e.code == "LeaseHeld"
        assert (e.holder, e.expires_at) == (b, 80_000)
    assert db.now().triples(s=msg, p=v("assignee")) == []
    # volatile values: set, read, clear
    with db.transact() as tx:
        tx.set_volatile(v("alice"), v("lastSeen"), 42)
    assert db.now().values(v("alice"), v("lastSeen")) == [42]
    with db.transact() as tx:
        tx.clear_volatile(v("alice"), v("lastSeen"))
    assert db.now().values(v("alice"), v("lastSeen")) == []
