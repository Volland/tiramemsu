//! Filtered export by named graphs (OpenSpec change `add-filtered-export`): exactly the events of
//! the named graphs in the range, nothing of the default graph or another graph, and a closure
//! that spans the boundary excluded whole and reported.

#![cfg(all(feature = "sparql", feature = "cypher"))]

use tiramemsu::*;

fn v(s: &str) -> Value {
    Value::iri(format!("urn:tiramemsu:v:{s}"))
}

struct Fleet {
    _dir: tempfile::TempDir,
    p: Db,
    a: Db,
}

/// The backends the contract holds on: SQLite always, redb when it is compiled in.
fn backends() -> Vec<Backend> {
    let mut b = vec![Backend::Sqlite];
    #[cfg(feature = "redb")]
    b.push(Backend::Redb);
    b
}

/// A root on SQLite and a peer fork of it on `backend`, the file the tests export from.
fn fleet(backend: Backend) -> Fleet {
    let dir = tempfile::tempdir().unwrap();
    let p = Db::open(dir.path().join("p.db"), OpenOptions::default()).unwrap();
    let info = p
        .fork(dir.path().join("a.src"), &ForkOptions::default())
        .unwrap();
    let a = if backend == Backend::Sqlite {
        Db::open(&info.path, OpenOptions::default()).unwrap()
    } else {
        tiramemsu::convert(&info.path, &dir.path().join("a.redb"), backend).unwrap();
        Db::open(
            dir.path().join("a.redb"),
            OpenOptions {
                backend,
                ..OpenOptions::default()
            },
        )
        .unwrap()
    };
    p.make_peer(&a).unwrap();
    Fleet { _dir: dir, p, a }
}

fn put(db: &Db, graph: Option<&str>, s: &str, p: &str, o: &str) -> Eid {
    let mut eid = Eid::new(0);
    db.transact(TxOptions::default(), |tx| {
        let a = tx.assert(v(s), v(p), Value::str(o), Valid::ALWAYS)?;
        eid = a.eid();
        if let Some(g) = graph {
            tx.add_to_graph(a.eid(), v(g), AssertOpts::default())?;
        }
        Ok(())
    })
    .unwrap();
    eid
}

fn only(g: &str) -> ExportOptions {
    ExportOptions {
        filter: Some(ExportFilter {
            graphs: vec![format!("urn:tiramemsu:v:{g}")],
            predicates: vec![],
        }),
        ..Default::default()
    }
}

fn counters(cs: &ChangeSet) -> Vec<u64> {
    cs.statements.iter().map(|s| s.id.counter).collect()
}

// @tg: verifies:: [[openspec:memory-merge#Filtered export by graph#Owner-custody graph excluded]]
#[test]
fn a_named_graph_export_has_that_graph_and_nothing_else() {
    for b in backends() {
        let f = fleet(b);
        let mark = f.a.last_t().unwrap();
        let g1 = put(&f.a, Some("g1"), "n", "p", "one");
        let g2 = put(&f.a, Some("g2"), "o", "p", "two");
        let plain = put(&f.a, None, "d", "p", "three");
        let cs = f.a.export_changes(mark, &only("g1")).unwrap();
        let got = counters(&cs);
        assert!(got.contains(&g1.n()), "the named graph travels");
        assert!(!got.contains(&g2.n()), "another graph does not");
        assert!(!got.contains(&plain.n()), "the default graph does not");
        assert!(cs.excluded.is_empty(), "nothing spans the boundary here");
    }
}

// @tg: verifies:: [[openspec:memory-merge#Filtered export by graph#Closure spanning two graphs]]
#[test]
fn a_closure_spanning_the_boundary_is_excluded_whole_and_reported() {
    for b in backends() {
        let f = fleet(b);
        let base = put(&f.a, Some("g2"), "x", "p", "o");
        let mark = f.a.last_t().unwrap();
        let mut layer = Eid::new(0);
        f.a.transact(TxOptions::default(), |tx| {
            let a = tx.assert(base, v("note"), Value::str("n"), Valid::ALWAYS)?;
            layer = a.eid();
            tx.add_to_graph(a.eid(), v("g1"), AssertOpts::default())?;
            Ok(())
        })
        .unwrap();
        let cs = f.a.export_changes(mark, &only("g1")).unwrap();
        let got = counters(&cs);
        assert!(!got.contains(&layer.n()), "the layer reaches into g2");
        assert!(!got.contains(&base.n()), "and the g2 base is not pulled in");
        assert!(
            cs.excluded.iter().any(|id| id.counter == layer.n()),
            "the cut closure is reported"
        );
        assert!(cs.excluded.iter().any(|id| id.counter == base.n()));
    }
}

// @tg: verifies:: [[openspec:memory-merge#Filtered export by graph#Incremental cursor]]
#[test]
fn the_cursor_covers_the_range_and_only_the_named_graph_events_in_it() {
    for b in backends() {
        let f = fleet(b);
        let since = f.a.last_t().unwrap();
        let first = put(&f.a, Some("g1"), "a", "p", "1");
        let other = put(&f.a, Some("g2"), "b", "p", "2");
        let last = put(&f.a, Some("g1"), "c", "p", "3");
        let cs = f.a.export_changes(since, &only("g1")).unwrap();
        assert_eq!(cs.since_t, since);
        assert_eq!(cs.to_t, f.a.last_t().unwrap());
        let got = counters(&cs);
        assert!(got.contains(&first.n()) && got.contains(&last.n()));
        assert!(!got.contains(&other.n()));
        let _ = &f.p;
    }
}

fn membership_rows(cs: &ChangeSet) -> usize {
    cs.statements
        .iter()
        .filter(|s| s.p.lexical() == "urn:tiramemsu:sys:inGraph")
        .count()
}

// @tg: verifies:: [[openspec:memory-merge#Filtered export carries graph membership#Membership travels]]
#[test]
fn the_membership_of_an_exported_statement_travels_with_it() {
    for b in backends() {
        let f = fleet(b);
        let mark = f.a.last_t().unwrap();
        let g1 = put(&f.a, Some("g1"), "n", "p", "one");
        let cs = f.a.export_changes(mark, &only("g1")).unwrap();
        assert!(counters(&cs).contains(&g1.n()), "{b:?}");
        assert_eq!(membership_rows(&cs), 1, "{b:?}: the receiver can place the statement");
        // and a receiver that merges it sees the statement in the graph
        let r = f.p.merge(&cs, &MergeOptions::default()).unwrap();
        assert!(!r.inserted.is_empty(), "{b:?}");
        let back = f.p.export_changes(0, &only("g1")).unwrap();
        assert!(!counters(&back).is_empty(), "{b:?}: the merged statement is in g1 on the receiver");
    }
}

// @tg: verifies:: [[openspec:memory-merge#Filtered export carries graph membership#Retraction of a member travels]]
#[test]
fn the_retraction_of_a_member_in_the_range_travels() {
    for b in backends() {
        let f = fleet(b);
        let g1 = put(&f.a, Some("g1"), "n", "p", "one");
        let mark = f.a.last_t().unwrap();
        f.a.transact(TxOptions::default(), |tx| tx.retract(g1).map(|_| ()))
            .unwrap();
        let cs = f.a.export_changes(mark, &only("g1")).unwrap();
        assert!(
            cs.retractions.iter().any(|r| r.id.counter == g1.n()),
            "{b:?}: a receiver that holds the statement learns it was retracted"
        );
    }
}

// @tg: verifies:: [[openspec:memory-merge#Filtered export carries graph membership#Statement that left the graph]]
#[test]
fn a_statement_that_left_the_graph_is_not_exported_as_a_member() {
    for b in backends() {
        let f = fleet(b);
        let mark = f.a.last_t().unwrap();
        let moved = put(&f.a, Some("g1"), "n", "p", "one");
        f.a.transact(TxOptions::default(), |tx| {
            tx.remove_from_graph(moved, v("g1"))?;
            tx.add_to_graph(moved, v("g2"), AssertOpts::default())?;
            Ok(())
        })
        .unwrap();
        let cs = f.a.export_changes(mark, &only("g1")).unwrap();
        assert!(
            !counters(&cs).contains(&moved.n()),
            "{b:?}: a statement now in g2 does not leave through g1"
        );
    }
}
