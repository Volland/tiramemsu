//! Peer sync (OpenSpec change `add-memory-merge`): origin registry, peers, change
//! sets and merge.

#![cfg(all(feature = "sparql", feature = "cypher"))]

use tiramemsu::*;
use tm_core::SqlValue;

fn v(s: &str) -> Value {
    Value::iri(format!("urn:tiramemsu:v:{s}"))
}

fn open(dir: &std::path::Path, name: &str) -> Db {
    Db::open(dir.join(name), OpenOptions::default()).unwrap()
}

fn fork(db: &Db, dir: &std::path::Path, name: &str) -> Db {
    let info = db.fork(dir.join(name), &ForkOptions::default()).unwrap();
    Db::open(&info.path, OpenOptions::default()).unwrap()
}

fn assert_one(db: &Db, s: &str, p: &str, o: &str) -> Eid {
    let mut eid = None;
    db.transact(TxOptions::default(), |tx| {
        eid = Some(tx.assert(v(s), v(p), v(o), Valid::ALWAYS)?.eid());
        Ok(())
    })
    .unwrap();
    eid.unwrap()
}

// @tg: verifies:: [[openspec:memory-merge#Peers take origin numbers from their parent#Shared history keeps one name]]
#[test]
fn a_fork_becomes_a_peer_with_the_registry_and_inherited_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let p = open(dir.path(), "p.db");
    for i in 0..3 {
        assert_one(&p, "a", "p", &format!("o{i}"));
    }
    let c = fork(&p, dir.path(), "c.db");
    assert_eq!((p.origin().unwrap(), c.origin().unwrap()), (0, 0));
    let a = p.make_peer(&c).unwrap();
    assert_eq!((a.origin, a.new), (2, true));
    // the root took 1, the fork 2, and both files know both
    assert_eq!((p.origin().unwrap(), c.origin().unwrap()), (1, 2));
    let reg = |db: &Db| {
        db.origins()
            .unwrap()
            .into_iter()
            .map(|o| (o.n, o.uuid))
            .collect::<Vec<_>>()
    };
    assert_eq!(reg(&p), reg(&c));
    assert_eq!(reg(&p).len(), 2);
    // calling it again changes nothing
    let again = p.make_peer(&c).unwrap();
    assert_eq!((again.origin, again.new), (2, false));
    assert_eq!(reg(&p).len(), 2);
}

// @tg: verifies:: [[openspec:memory-merge#Origin registry#Duplicate number]]
#[test]
fn set_origin_numbers_a_file_once() {
    let dir = tempfile::tempdir().unwrap();
    let p = open(dir.path(), "p.db");
    p.set_origin(7).unwrap();
    assert_eq!(p.origin().unwrap(), 7);
    p.set_origin(7).unwrap();
    assert!(matches!(p.set_origin(8), Err(Error::OriginConflict { .. })));
    assert!(matches!(
        open(dir.path(), "q.db").set_origin(0),
        Err(Error::OriginConflict { .. })
    ));
    // a fork takes its number from its parent
    let c = fork(&p, dir.path(), "c.db");
    assert!(matches!(c.set_origin(9), Err(Error::OriginConflict { .. })));
}

// @tg: verifies:: [[openspec:memory-merge#Peer assignment refusals#Merged-back fork cannot become a peer]]
#[test]
fn a_merged_back_fork_cannot_become_a_peer_and_a_peer_cannot_merge_back() {
    let dir = tempfile::tempdir().unwrap();
    let p = open(dir.path(), "p.db");
    assert_one(&p, "a", "p", "o");
    let merged = fork(&p, dir.path(), "m.db");
    assert_one(&merged, "x", "p", "o");
    p.merge_back(&merged, &MergeBackOptions::default()).unwrap();
    assert!(matches!(
        p.make_peer(&merged),
        Err(Error::Unsupported { .. })
    ));
    let peer = fork(&p, dir.path(), "peer.db");
    p.make_peer(&peer).unwrap();
    assert_one(&peer, "y", "p", "o");
    assert!(matches!(
        p.merge_back(&peer, &MergeBackOptions::default()),
        Err(Error::Unsupported { .. })
    ));
}

// @tg: verifies:: [[openspec:memory-merge#Peer assignment refusals#Fork made at a checkpoint cannot become a peer]]
#[test]
fn a_fork_made_at_a_checkpoint_and_a_fork_of_a_fork_without_a_number() {
    let dir = tempfile::tempdir().unwrap();
    let p = open(dir.path(), "p.db");
    assert_one(&p, "a", "p", "o");
    p.transact(TxOptions::default(), |tx| {
        tx.tag("early", &TxRef::Now).map(|_| ())
    })
    .unwrap();
    assert_one(&p, "b", "p", "o");
    let info = p
        .fork(
            dir.path().join("at.db"),
            &ForkOptions {
                at: Some(TxRef::Tag("early".into())),
                ..Default::default()
            },
        )
        .unwrap();
    let at = Db::open(&info.path, OpenOptions::default()).unwrap();
    assert!(matches!(p.make_peer(&at), Err(Error::Unsupported { .. })));
    assert_eq!(p.origin().unwrap(), 0, "nothing was written");
    // a fork without a number cannot hand numbers out
    let c = fork(&p, dir.path(), "c.db");
    let g = fork(&c, dir.path(), "g.db");
    assert!(matches!(c.make_peer(&g), Err(Error::OriginUnset)));
    // and an unrelated file is not its fork
    let other = open(dir.path(), "other.db");
    assert!(matches!(
        p.make_peer(&other),
        Err(Error::UnknownFork { .. })
    ));
}

fn notes(db: &Db, subject_iri: &str) -> Vec<Option<Value>> {
    db.now()
        .sparql(&format!(
            "SELECT ?n WHERE {{ <{subject_iri}> <urn:tiramemsu:v:note> ?n }}"
        ))
        .unwrap()
        .solutions()
        .unwrap()
        .rows
        .iter()
        .map(|r| r[0].clone())
        .collect()
}

// @tg: verifies:: [[openspec:memory-merge#Skolem IRIs for foreign ids#Cited IRIs keep working]]
#[test]
fn cited_iris_keep_working_after_joining_a_fleet_and_dotted_forms_resolve() {
    let dir = tempfile::tempdir().unwrap();
    let p = open(dir.path(), "p.db");
    let e = assert_one(&p, "a", "p", "o");
    let plain = format!("urn:tiramemsu:stmt:{}", e.n());
    p.now()
        .sparql(&format!(
            "INSERT DATA {{ <{plain}> <urn:tiramemsu:v:note> \"before\" }}"
        ))
        .unwrap();
    let c = fork(&p, dir.path(), "c.db");
    p.make_peer(&c).unwrap();
    // P is origin 1: the plain and the dotted form name the same statement
    let dotted = format!("urn:tiramemsu:stmt:1.{}", e.n());
    assert_eq!(notes(&p, &plain), vec![Some(Value::str("before"))]);
    assert_eq!(notes(&p, &dotted), vec![Some(Value::str("before"))]);
    // the fork (origin 2) names the parent's statement by the parent's origin
    assert_eq!(notes(&c, &dotted), vec![Some(Value::str("before"))]);
    assert_eq!(notes(&c, &plain), vec![Some(Value::str("before"))]);
    // and a write through the dotted form lands on the same statement
    p.now()
        .sparql(&format!(
            "INSERT DATA {{ <{dotted}> <urn:tiramemsu:v:note> \"after\" }}"
        ))
        .unwrap();
    assert_eq!(notes(&p, &plain).len(), 2);
}

// @tg: verifies:: [[openspec:memory-merge#Skolem IRIs for foreign ids#Cited IRIs keep working]]
#[test]
fn an_unregistered_foreign_origin_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let p = open(dir.path(), "p.db");
    let e = assert_one(&p, "a", "p", "o");
    let foreign = format!("urn:tiramemsu:stmt:2.{}", e.n());
    let r = p.now().sparql(&format!(
        "INSERT DATA {{ <{foreign}> <urn:tiramemsu:v:note> \"x\" }}"
    ));
    assert!(matches!(r, Err(Error::Unsupported { .. })), "{r:?}");
}

// ---------------------------------------------------------------------------
// Change sets and merge

struct Fleet {
    _dir: tempfile::TempDir,
    p: Db,
    a: Db,
    b: Db,
}

/// A root P (origin 1) with two peer forks A (2) and B (3).
fn fleet() -> Fleet {
    let dir = tempfile::tempdir().unwrap();
    let p = open(dir.path(), "p.db");
    let a = fork(&p, dir.path(), "a.db");
    let b = fork(&p, dir.path(), "b.db");
    p.make_peer(&a).unwrap();
    p.make_peer(&b).unwrap();
    Fleet { _dir: dir, p, a, b }
}

fn export(db: &Db, since: u64) -> ChangeSet {
    db.export_changes(since, &ExportOptions::default()).unwrap()
}

fn all_of(db: &Db) -> Vec<(String, Value, Value, bool)> {
    // (canonical-looking id, predicate, object, retracted) for every user statement
    let mut out = Vec::new();
    let view = db.history();
    for t in view.triples(None, None, None).unwrap() {
        let p = view.decode(t.p).unwrap();
        if !p.lexical().starts_with("urn:tiramemsu:v:") {
            continue;
        }
        out.push((
            Value::Stmt(t.eid).lexical(),
            p,
            view.decode(t.o).unwrap(),
            t.t_ret.is_some(),
        ));
    }
    out.sort_by(|x, y| x.0.cmp(&y.0));
    out
}

// @tg: verifies:: [[openspec:memory-merge#Canonical ids and foreign identity#Statement keeps its id across files]]
#[test]
fn a_statement_keeps_one_canonical_id_across_files() {
    let f = fleet();
    let e = assert_one(&f.a, "x", "p", "o");
    let cs = export(&f.a, 0);
    assert_eq!(cs.origin, 2);
    let st = cs
        .statements
        .iter()
        .find(|s| s.id.counter == e.n())
        .unwrap();
    assert_eq!(st.id.origin, 2);
    let r = f.p.merge(&cs, &MergeOptions::default()).unwrap();
    assert_eq!(r.inserted.len(), 1);
    // P holds it as origin 2, rendered with the dotted form
    assert_eq!(r.inserted[0].oid().origin(), Some(2));
    assert_eq!(
        Value::Stmt(r.inserted[0]).lexical(),
        format!("urn:tiramemsu:stmt:2.{}", e.n())
    );
    // B merges P's relay and holds the same canonical statement
    let relay = export(&f.p, 0);
    let rb = f.b.merge(&relay, &MergeOptions::default()).unwrap();
    assert!(rb
        .inserted
        .iter()
        .any(|x| Value::Stmt(*x).lexical().ends_with(&format!("2.{}", e.n()))));
    // A still holds it as local
    assert_eq!(e.oid().origin(), Some(0));
    // and merging A's own change set at A inserts nothing (own statements come home)
    let back =
        f.a.merge(&export(&f.p, 0), &MergeOptions::default())
            .unwrap();
    assert!(back.inserted.is_empty(), "{back:?}");
}

// @tg: verifies:: [[openspec:memory-merge#Merge is union with earliest retraction#Content mismatch]]
#[test]
fn a_known_id_with_other_content_is_a_merge_conflict() {
    let f = fleet();
    assert_one(&f.a, "x", "p", "o");
    let mut cs = export(&f.a, 0);
    f.p.merge(&cs, &MergeOptions::default()).unwrap();
    let before = all_of(&f.p);
    let st = cs
        .statements
        .iter_mut()
        .find(|s| matches!(&s.o, CTerm::Value(Value::Iri(i)) if i.ends_with(":o")))
        .unwrap();
    st.o = CTerm::Value(v("different"));
    let err = f.p.merge(&cs, &MergeOptions::default()).unwrap_err();
    assert!(matches!(err, Error::MergeConflict { .. }), "{err}");
    assert_eq!(all_of(&f.p), before);
}

// @tg: verifies:: [[openspec:memory-merge#Merge is union with earliest retraction#Remote retraction cascades local layers]]
#[test]
fn a_remote_retraction_cascades_local_layers() {
    let f = fleet();
    let e = assert_one(&f.a, "x", "p", "o");
    f.p.merge(&export(&f.a, 0), &MergeOptions::default())
        .unwrap();
    // P layers a note on A's statement, through the dotted form
    let iri = format!("urn:tiramemsu:stmt:2.{}", e.n());
    f.p.now()
        .sparql(&format!(
            "INSERT DATA {{ <{iri}> <urn:tiramemsu:v:note> \"x\" }}"
        ))
        .unwrap();
    // A retracts and P merges the retraction
    let since = f.a.last_t().unwrap();
    f.a.transact(TxOptions::default(), |tx| tx.retract(e).map(|_| ()))
        .unwrap();
    let r =
        f.p.merge(&export(&f.a, since), &MergeOptions::default())
            .unwrap();
    assert_eq!(r.retracted.len(), 1);
    assert_eq!(r.retracted[0].1, RetKind::Explicit);
    assert_eq!(r.cascaded.len(), 1, "the local note");
    let kinds: Vec<(bool, Option<RetKind>)> = {
        let v = f.p.history();
        v.triples(None, None, None)
            .unwrap()
            .iter()
            .filter(|t| v.decode(t.p).unwrap() == v_p("note") || v.decode(t.p).unwrap() == v_p("p"))
            .map(|t| (t.t_ret.is_some(), t.ret_kind))
            .collect()
    };
    assert!(kinds.contains(&(true, Some(RetKind::Explicit))));
    assert!(kinds.contains(&(true, Some(RetKind::Cascade))));
}

fn v_p(s: &str) -> Value {
    v(s)
}

// @tg: verifies:: [[openspec:memory-merge#Merge keeps memory grounded and origins apart#Origin time kept]]
#[test]
fn origin_time_is_kept_and_t_add_is_the_merge_transaction() {
    let f = fleet();
    let e = assert_one(&f.a, "x", "p", "o");
    let cs = export(&f.a, 0);
    let st = cs
        .statements
        .iter()
        .find(|s| s.id.counter == e.n())
        .unwrap()
        .clone();
    let r = f.p.merge(&cs, &MergeOptions::default()).unwrap();
    let merged = r.inserted[0];
    let t_add =
        f.p.history()
            .triples(None, None, None)
            .unwrap()
            .into_iter()
            .find(|t| t.eid == merged)
            .unwrap()
            .t_add;
    assert_eq!(t_add.0, f.p.last_t().unwrap());
    let rows =
        f.p.read_sql(&format!(
            "SELECT origin, origin_t, origin_instant FROM merged_from WHERE eid = {}",
            merged.oid().raw()
        ))
        .unwrap();
    assert_eq!(rows[0][0], SqlValue::Integer(2));
    assert_eq!(rows[0][1], SqlValue::Integer(st.origin_t));
    assert_eq!(rows[0][2], SqlValue::Integer(st.origin_instant));
}

// @tg: verifies:: [[openspec:memory-merge#Merge keeps memory grounded and origins apart#Late arrival on a retracted base]]
#[test]
fn a_late_arrival_on_a_retracted_base_converges_in_either_order() {
    let f = fleet();
    // A asserts the base; everyone gets it
    let base = assert_one(&f.a, "x", "p", "o");
    let first = export(&f.a, 0);
    f.p.merge(&first, &MergeOptions::default()).unwrap();
    f.b.merge(&first, &MergeOptions::default()).unwrap();
    // A retracts the base, B layers a note on it
    let a_mark = f.a.last_t().unwrap();
    f.a.transact(TxOptions::default(), |tx| tx.retract(base).map(|_| ()))
        .unwrap();
    let iri = format!("urn:tiramemsu:stmt:2.{}", base.n());
    let b_mark = f.b.last_t().unwrap();
    f.b.now()
        .sparql(&format!(
            "INSERT DATA {{ <{iri}> <urn:tiramemsu:v:note> \"late\" }}"
        ))
        .unwrap();
    let retraction = export(&f.a, a_mark);
    let layer = export(&f.b, b_mark);
    // P merges the retraction first, then the layer
    f.p.merge(&retraction, &MergeOptions::default()).unwrap();
    let r1 = f.p.merge(&layer, &MergeOptions::default()).unwrap();
    assert_eq!(r1.late_arrivals.len(), 1);
    // a fourth file would take them the other way round: use A itself
    let r2 = f.a.merge(&layer, &MergeOptions::default()).unwrap();
    assert_eq!(
        r2.late_arrivals.len(),
        1,
        "the layer arrives over the retracted base in A too"
    );
    let note_state = |db: &Db| {
        let v = db.history();
        v.triples(None, None, None)
            .unwrap()
            .into_iter()
            .filter(|t| v.decode(t.p).unwrap() == v_p("note"))
            .map(|t| (t.t_ret.is_some(), t.ret_kind))
            .collect::<Vec<_>>()
    };
    assert_eq!(note_state(&f.p), vec![(true, Some(RetKind::Cascade))]);
    assert_eq!(note_state(&f.a), vec![(true, Some(RetKind::Cascade))]);
}

fn exchange(from: &Db, to: &Db, since: u64) -> MergeReport {
    to.merge(&export(from, since), &MergeOptions::default())
        .unwrap()
}

type Content = Vec<(String, Value, Value, bool)>;

/// The (canonical id, predicate, object, retracted) set of the user statements.
fn content(db: &Db) -> Content {
    all_of(db)
}

// @tg: verifies:: [[openspec:memory-merge#Merge is union with earliest retraction#Order does not matter]]
#[test]
fn files_converge_whatever_the_order_and_repetition_of_merges() {
    let build = || {
        let f = fleet();
        let e1 = assert_one(&f.a, "x", "p", "one");
        assert_one(&f.b, "y", "p", "two");
        assert_one(&f.p, "z", "p", "three");
        f.a.transact(TxOptions::default(), |tx| tx.retract(e1).map(|_| ()))
            .unwrap();
        f
    };
    let order1 = build();
    for (from, to) in [
        (&order1.a, &order1.p),
        (&order1.b, &order1.p),
        (&order1.p, &order1.a),
        (&order1.p, &order1.b),
    ] {
        exchange(from, to, 0);
    }
    exchange(&order1.a, &order1.b, 0);
    exchange(&order1.b, &order1.a, 0);
    let order2 = build();
    for (from, to) in [
        (&order2.b, &order2.a),
        (&order2.a, &order2.b),
        (&order2.p, &order2.b),
        (&order2.b, &order2.p),
        (&order2.a, &order2.p),
        (&order2.p, &order2.a),
    ] {
        exchange(from, to, 0);
    }
    // repeating changes nothing
    for (from, to) in [
        (&order2.a, &order2.p),
        (&order2.b, &order2.p),
        (&order2.p, &order2.a),
    ] {
        exchange(from, to, 0);
    }
    // compare by predicate/object/retracted (ids are rendered per file, so compare canonical text)
    let norm = |db: &Db| -> Vec<(String, Value, bool)> {
        let mut v: Vec<_> = content(db)
            .into_iter()
            .map(|(id, _p, o, r)| (id, o, r))
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    };
    let _ = Content::new();
    let want = norm(&order1.p);
    assert_eq!(want.len(), 3);
    for db in [&order1.a, &order1.b] {
        assert_eq!(
            norm(db)
                .iter()
                .map(|x| (&x.1, x.2))
                .collect::<Vec<_>>()
                .len(),
            3
        );
    }
    // canonical ids differ in rendering only for own statements: compare objects and retraction
    let objs = |db: &Db| {
        let mut v: Vec<(String, bool)> = content(db)
            .into_iter()
            .map(|(_, _, o, r)| (o.lexical(), r))
            .collect();
        v.sort();
        v
    };
    for db in [
        &order1.a, &order1.b, &order1.p, &order2.a, &order2.b, &order2.p,
    ] {
        assert_eq!(objs(db), objs(&order1.p));
    }
    assert!(objs(&order1.p).contains(&("urn:tiramemsu:v:one".to_string(), true)));
}

// @tg: verifies:: [[openspec:memory-merge#Incremental change sets#Only new changes are sent]]
#[test]
fn only_new_changes_are_sent() {
    let f = fleet();
    assert_one(&f.a, "x", "p", "old");
    let first = export(&f.a, 0);
    let mark = first.to_t;
    assert_one(&f.a, "y", "p", "new1");
    assert_one(&f.a, "z", "p", "new2");
    let next = export(&f.a, mark);
    let user: Vec<String> = next
        .statements
        .iter()
        .filter_map(|s| match &s.o {
            CTerm::Value(Value::Iri(i)) if i.starts_with("urn:tiramemsu:v:") => Some(i.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        user,
        vec![
            "urn:tiramemsu:v:new1".to_string(),
            "urn:tiramemsu:v:new2".to_string()
        ]
    );
    assert_eq!((next.since_t, next.to_t), (mark, mark + 2));
}

// @tg: verifies:: [[openspec:memory-merge#A peer is not sent its own assertions#A peer is not sent its own statements]]
#[test]
fn a_peer_is_not_sent_its_own_assertions_but_its_retractions() {
    let f = fleet();
    let e = assert_one(&f.b, "x", "p", "o");
    let merged =
        f.p.merge(&export(&f.b, 0), &MergeOptions::default())
            .unwrap()
            .inserted[0];
    let mark = f.p.last_t().unwrap();
    // P retracts B's merged statement and exports for B
    f.p.transact(TxOptions::default(), |tx| tx.retract(merged).map(|_| ()))
        .unwrap();
    let uuid = f.b.identity().unwrap().uuid;
    let cs =
        f.p.export_changes_for(&uuid, &ExportOptions::default())
            .unwrap();
    let _ = mark;
    assert!(
        cs.statements.iter().all(|s| s.id.origin != 3),
        "no assertion of B's own statements"
    );
    assert!(cs
        .retractions
        .iter()
        .any(|r| r.id.origin == 3 && r.id.counter == e.n()));
    // the cursor recorded what was sent
    let peers = f.p.sync_peers().unwrap();
    assert_eq!(
        peers.iter().find(|p| p.uuid == uuid).unwrap().sent_to_t,
        cs.to_t
    );
}

// @tg: verifies:: [[openspec:memory-merge#Merge preview#Preview matches apply]]
#[test]
fn a_preview_reports_what_the_merge_does_and_commits_nothing() {
    let f = fleet();
    let e = assert_one(&f.a, "x", "p", "o");
    assert_one(&f.a, "y", "p", "o2");
    f.a.transact(TxOptions::default(), |tx| tx.retract(e).map(|_| ()))
        .unwrap();
    let cs = export(&f.a, 0);
    let before = (content(&f.p), f.p.last_t().unwrap());
    let pv = f.p.preview_merge(&cs, &MergeOptions::default()).unwrap();
    assert!(pv.would_commit());
    assert_eq!(
        (content(&f.p), f.p.last_t().unwrap()),
        before,
        "nothing committed"
    );
    assert_eq!(f.p.sync_peers().unwrap().len(), 0, "no cursor moved");
    let m = pv.merge.unwrap();
    let applied = f.p.merge(&cs, &MergeOptions::default()).unwrap();
    assert_eq!(m.inserted.len(), applied.inserted.len());
    assert_eq!(m.retracted, applied.retracted);
    assert_eq!(m.cascaded, applied.cascaded);
    assert_eq!(m.late_arrivals, applied.late_arrivals);
}

// @tg: verifies:: [[openspec:memory-merge#Retractions of local statements are shown and bounded#A peer retracts this file's statements]]
#[test]
fn retractions_of_local_statements_are_listed_and_can_be_refused() {
    let f = fleet();
    let mine: Vec<Eid> = (0..3)
        .map(|i| assert_one(&f.p, "x", "p", &format!("m{i}")))
        .collect();
    // A and B must hold P's statements to retract them: fork after the writes
    let dir = tempfile::tempdir().unwrap();
    let c = fork(&f.p, dir.path(), "c.db");
    f.p.make_peer(&c).unwrap();
    let mark = c.last_t().unwrap();
    for e in &mine {
        c.transact(TxOptions::default(), |tx| tx.retract(*e).map(|_| ()))
            .unwrap();
    }
    let cs = export(&c, mark);
    let pv =
        f.p.preview_merge(
            &cs,
            &MergeOptions {
                max_retracts_local: Some(0),
            },
        )
        .unwrap();
    assert!(
        matches!(
            pv.failure,
            Some(Error::MergeRefused {
                retracts_local: 3,
                max: 0
            })
        ),
        "{:?}",
        pv.failure
    );
    let before = content(&f.p);
    let err =
        f.p.merge(
            &cs,
            &MergeOptions {
                max_retracts_local: Some(0),
            },
        )
        .unwrap_err();
    assert!(matches!(err, Error::MergeRefused { .. }));
    assert_eq!(content(&f.p), before);
    assert!(f.p.sync_peers().unwrap().is_empty(), "the cursor stays");
    // unlimited merges, and reports them apart
    let ok =
        f.p.preview_merge(&cs, &MergeOptions::default())
            .unwrap()
            .merge
            .unwrap();
    assert_eq!(ok.retracts_local.len(), 3);
}

// @tg: verifies:: [[openspec:memory-merge#Origin registry#Duplicate number]]
#[test]
fn a_number_held_by_another_uuid_fails_the_merge_and_leaves_no_trace() {
    let dir = tempfile::tempdir().unwrap();
    let a = open(dir.path(), "a.db");
    let b = open(dir.path(), "b.db");
    let c = open(dir.path(), "c.db");
    a.set_origin(2).unwrap();
    b.set_origin(2).unwrap();
    c.set_origin(5).unwrap();
    assert_one(&b, "x", "p", "o");
    let cs = export(&b, 0);
    let before = a.origins().unwrap();
    // A is origin 2 itself, and the change set claims 2: refused as a conflict
    let err = a.merge(&cs, &MergeOptions::default()).unwrap_err();
    assert!(
        matches!(err, Error::OriginConflict { origin: 2, .. }),
        "{err}"
    );
    assert_eq!(a.origins().unwrap(), before);
    // C registers B as 2, then refuses another file's number 2
    c.merge(&cs, &MergeOptions::default()).unwrap();
    let d = open(dir.path(), "d.db");
    d.set_origin(2).unwrap();
    assert_one(&d, "q", "p", "o");
    let err = c
        .merge(&export(&d, 0), &MergeOptions::default())
        .unwrap_err();
    assert!(
        matches!(err, Error::OriginConflict { origin: 2, .. }),
        "{err}"
    );
}

// @tg: verifies:: [[openspec:memory-merge#Bookkeeping and derivations in sync#Tags stay local]]
#[test]
fn tags_stay_local() {
    let f = fleet();
    for db in [&f.a, &f.p] {
        db.transact(TxOptions::default(), |tx| {
            tx.tag("baseline", &TxRef::Now).map(|_| ())
        })
        .unwrap();
    }
    assert_one(&f.a, "x", "p", "o");
    let cs = export(&f.a, 0);
    assert!(cs
        .statements
        .iter()
        .all(|s| s.p.lexical() != "urn:tiramemsu:sys:tag"));
    f.p.merge(&cs, &MergeOptions::default()).unwrap();
    f.a.merge(&export(&f.p, 0), &MergeOptions::default())
        .unwrap();
    for db in [&f.a, &f.p] {
        assert_eq!(db.tags().unwrap().len(), 1);
    }
}

fn tx_with_author(db: &Db, s: &str, author: &str) -> Eid {
    let mut eid = None;
    db.transact(TxOptions::default(), |tx| {
        eid = Some(tx.assert(v(s), v("p"), v("o"), Valid::ALWAYS)?.eid());
        tx.meta(Value::iri("urn:tiramemsu:sys:author"), v(author))?;
        Ok(())
    })
    .unwrap();
    eid.unwrap()
}

// @tg: verifies:: [[openspec:memory-merge#Authorship survives sync#Which peer's agent wrote this]]
#[test]
fn authorship_survives_a_sync() {
    let f = fleet();
    let e = tx_with_author(&f.a, "x", "agent7");
    let cs = export(&f.a, 0);
    assert!(
        cs.statements.iter().any(|s| matches!(&s.s, CTerm::Tx(_))),
        "the metadata travels"
    );
    let merged = f.p.merge(&cs, &MergeOptions::default()).unwrap().inserted;
    let stmt = merged
        .iter()
        .find(|m| m.oid().counter() == Some(e.n()))
        .unwrap();
    let q = format!(
        "SELECT ?t ?a WHERE {{ <{}> <urn:tiramemsu:tm:mergedFrom> ?t . ?t <urn:tiramemsu:sys:author> ?a }}",
        Value::Stmt(*stmt).lexical()
    );
    let rows =
        f.p.now()
            .sparql(&q)
            .unwrap()
            .solutions()
            .unwrap()
            .rows
            .clone();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0][1], Some(v("agent7")));
    let t = rows[0][0].clone().unwrap().lexical();
    assert!(t.starts_with("urn:tiramemsu:tx:2."), "{t}");
    // no row of P's tx table exists for the foreign transaction
    let n = f.p.read_sql("SELECT count(*) FROM tx").unwrap();
    assert_eq!(n[0][0], SqlValue::Integer(f.p.last_t().unwrap() as i64));
}

// @tg: verifies:: [[openspec:memory-merge#Authorship survives sync#Metadata withheld]]
#[test]
fn metadata_can_be_withheld() {
    let f = fleet();
    tx_with_author(&f.a, "x", "agent7");
    let cs =
        f.a.export_changes(
            0,
            &ExportOptions {
                metadata: false,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(cs.statements.iter().all(|s| !matches!(&s.s, CTerm::Tx(_))));
    f.p.merge(&cs, &MergeOptions::default()).unwrap();
    let rows =
        f.p.now()
            .sparql("SELECT ?x WHERE { ?t <urn:tiramemsu:sys:author> ?x }")
            .unwrap()
            .solutions()
            .unwrap()
            .rows
            .clone();
    assert!(rows.is_empty());
}

// ---------------------------------------------------------------------------
// Convergence

/// A tiny deterministic generator, so a failing seed replays.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// The (canonical id, predicate, object, retracted) set of a file, read from a full export.
fn canonical_set(db: &Db) -> Vec<(String, String, String, bool)> {
    let cs = export(db, 0);
    let retracted: std::collections::HashSet<CanonId> =
        cs.retractions.iter().map(|r| r.id).collect();
    let show = |t: &CTerm| match t {
        CTerm::Value(v) => v.lexical(),
        CTerm::Stmt(c) => format!("stmt:{c}"),
        CTerm::Node(c) => format!("node:{c}"),
        CTerm::BNode(c) => format!("bnode:{c}"),
        CTerm::Tx(c) => format!("tx:{c}"),
    };
    let mut out: Vec<_> = cs
        .statements
        .iter()
        .filter(|s| !matches!(s.s, CTerm::Tx(_)))
        .map(|s| {
            (
                s.id.to_string(),
                format!("{}|{}", show(&s.s), s.p.lexical()),
                show(&s.o),
                retracted.contains(&s.id),
            )
        })
        .collect();
    out.sort();
    out
}

fn live_statements(db: &Db) -> Vec<Eid> {
    let view = db.now();
    view.triples(None, None, None)
        .unwrap()
        .into_iter()
        .filter(|t| {
            view.decode(t.p)
                .unwrap()
                .lexical()
                .starts_with("urn:tiramemsu:v:")
        })
        .map(|t| t.eid)
        .collect()
}

// @tg: verifies:: [[openspec:memory-merge#Merge is union with earliest retraction#Order does not matter]]
#[test]
fn four_files_converge_over_random_writes_retractions_layers_and_merges() {
    for seed in 1..=24u64 {
        let f = fleet();
        let dir = tempfile::tempdir().unwrap();
        let d = open(dir.path(), "d.db"); // an unrelated file with its own number
        d.set_origin(9).unwrap();
        let files = [&f.p, &f.a, &f.b, &d];
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut fresh = 0;
        for _ in 0..40 {
            match rng.below(10) {
                0..=3 => {
                    let db = files[rng.below(4)];
                    fresh += 1;
                    assert_one(db, &format!("s{}", rng.below(4)), "p", &format!("o{fresh}"));
                }
                4 => {
                    let db = files[rng.below(4)];
                    let live = live_statements(db);
                    if !live.is_empty() {
                        let e = live[rng.below(live.len())];
                        db.transact(TxOptions::default(), |tx| tx.retract(e).map(|_| ()))
                            .unwrap();
                    }
                }
                5 => {
                    // a layer on a live statement
                    let db = files[rng.below(4)];
                    let live = live_statements(db);
                    if !live.is_empty() {
                        let e = live[rng.below(live.len())];
                        fresh += 1;
                        db.transact(TxOptions::default(), |tx| {
                            tx.assert(e, v("note"), Value::str(format!("n{fresh}")), Valid::ALWAYS)
                                .map(|_| ())
                        })
                        .unwrap();
                    }
                }
                _ => {
                    let (i, j) = (rng.below(4), rng.below(4));
                    if i != j {
                        // a failed merge (a conflict between unrelated files) must leave nothing
                        let cs = export(files[i], 0);
                        let before = canonical_set(files[j]);
                        if files[j].merge(&cs, &MergeOptions::default()).is_err() {
                            assert_eq!(canonical_set(files[j]), before, "seed {seed}");
                        }
                    }
                }
            }
        }
        // a full mesh, twice, brings everything everywhere
        for _ in 0..2 {
            for i in 0..4 {
                for j in 0..4 {
                    if i != j {
                        files[j]
                            .merge(&export(files[i], 0), &MergeOptions::default())
                            .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
                    }
                }
            }
        }
        let want = canonical_set(&f.p);
        for (k, db) in files.iter().enumerate() {
            assert_eq!(canonical_set(db), want, "seed {seed}, file {k}");
        }
        // merging again changes nothing
        let again =
            f.a.merge(&export(&f.p, 0), &MergeOptions::default())
                .unwrap();
        assert!(
            again.inserted.is_empty() && again.retracted.is_empty(),
            "seed {seed}"
        );
    }
}

// @tg: verifies:: [[openspec:memory-merge#Merge is union with earliest retraction#Order does not matter]]
#[test]
fn a_locally_retracted_statement_stays_retracted_when_the_change_set_has_it_live() {
    let f = fleet();
    let e = assert_one(&f.a, "x", "p", "o");
    let cs = export(&f.a, 0);
    let merged = f.p.merge(&cs, &MergeOptions::default()).unwrap().inserted;
    let mine = *merged
        .iter()
        .find(|m| m.oid().counter() == Some(e.n()))
        .unwrap();
    f.p.transact(TxOptions::default(), |tx| tx.retract(mine).map(|_| ()))
        .unwrap();
    // merging the same (live) change set again leaves the retraction in place
    let r = f.p.merge(&cs, &MergeOptions::default()).unwrap();
    assert!(r.inserted.is_empty() && r.retracted.is_empty());
    assert!(f
        .p
        .now()
        .triples(None, None, None)
        .unwrap()
        .iter()
        .all(|t| t.eid != mine));
}

// @tg: verifies:: [[openspec:memory-merge#Origin registry#Duplicate number]]
#[test]
fn merge_refuses_a_copy_a_numberless_file_and_a_claim_on_its_own_number() {
    let f = fleet();
    assert_one(&f.a, "x", "p", "o");
    let cs = export(&f.a, 0);
    // a file cannot merge its own change set (same identity)
    assert!(matches!(
        f.a.merge(&cs, &MergeOptions::default()),
        Err(Error::SameIdentity { .. })
    ));
    // a numberless file can neither merge nor export
    let dir = tempfile::tempdir().unwrap();
    let plain = open(dir.path(), "plain.db");
    assert!(matches!(
        plain.merge(&cs, &MergeOptions::default()),
        Err(Error::OriginUnset)
    ));
    assert!(matches!(
        plain.export_changes(0, &ExportOptions::default()),
        Err(Error::OriginUnset)
    ));
    // the change set of an unregistered source must register itself
    let mut forged = cs.clone();
    forged.origins.retain(|o| o.n != forged.origin);
    assert!(matches!(
        f.p.merge(&forged, &MergeOptions::default()),
        Err(Error::OriginConflict { .. })
    ));
}

fn one_schema_fleet() -> Fleet {
    let dir = tempfile::tempdir().unwrap();
    let p = open(dir.path(), "p.db");
    p.transact(TxOptions::default(), |tx| {
        tx.assert(
            v("age"),
            Value::iri("urn:tiramemsu:sys:cardinality"),
            Value::iri("urn:tiramemsu:sys:one"),
            Valid::ALWAYS,
        )
        .map(|_| ())
    })
    .unwrap();
    let a = fork(&p, dir.path(), "a.db");
    let b = fork(&p, dir.path(), "b.db");
    p.make_peer(&a).unwrap();
    p.make_peer(&b).unwrap();
    Fleet { _dir: dir, p, a, b }
}

fn age(db: &Db, n: i64) -> Eid {
    let mut eid = None;
    db.transact(TxOptions::default(), |tx| {
        eid = Some(
            tx.assert(v("alice"), v("age"), Value::Int(n), Valid::ALWAYS)?
                .eid(),
        );
        Ok(())
    })
    .unwrap();
    eid.unwrap()
}

// @tg: verifies:: [[openspec:memory-merge#Cross-origin cardinality as read policies#Conflict after merge]]
#[test]
fn a_cross_origin_sys_one_violation_is_listed_as_a_conflict_with_origins() {
    let f = one_schema_fleet();
    age(&f.a, 30);
    age(&f.b, 31);
    f.a.merge(&export(&f.b, 0), &MergeOptions::default())
        .unwrap();
    let live = |db: &Db| {
        let view = db.now();
        view.triples(None, None, None)
            .unwrap()
            .iter()
            .filter(|t| view.decode(t.p).unwrap() == v("age"))
            .count()
    };
    assert_eq!(
        live(&f.a),
        2,
        "a merge applies no cardinality across origins"
    );
    let all = f.a.now().conflicts(&ConflictQuery::default()).unwrap();
    assert_eq!(all.len(), 1);
    let origins: std::collections::BTreeSet<u16> = all[0]
        .values
        .iter()
        .flat_map(|x| x.statements.iter().map(|s| s.origin))
        .collect();
    assert_eq!(origins, [2u16, 3].into_iter().collect());
    let only_cross =
        f.a.now()
            .conflicts(&ConflictQuery {
                cross_origin: true,
                ..Default::default()
            })
            .unwrap();
    assert_eq!(only_cross.len(), 1);
    // a conflict within one file is not cross-origin
    age(&f.p, 1);
    age(&f.p, 2);
    let none =
        f.p.now()
            .conflicts(&ConflictQuery {
                cross_origin: true,
                ..Default::default()
            })
            .unwrap();
    assert!(none.is_empty(), "{none:?}");
}

// @tg: verifies:: [[openspec:memory-merge#Cross-origin cardinality as read policies#Local write resolves and syncs]]
#[test]
fn a_local_sys_one_write_retracts_foreign_values_and_the_retraction_syncs() {
    let f = one_schema_fleet();
    age(&f.a, 30);
    age(&f.b, 31);
    f.a.merge(&export(&f.b, 0), &MergeOptions::default())
        .unwrap();
    let mark = f.a.last_t().unwrap();
    age(&f.a, 32);
    let live = |db: &Db| -> Vec<Value> {
        let view = db.now();
        view.triples(None, None, None)
            .unwrap()
            .iter()
            .filter(|t| view.decode(t.p).unwrap() == v("age"))
            .map(|t| view.decode(t.o).unwrap())
            .collect()
    };
    assert_eq!(live(&f.a), vec![Value::Int(32)]);
    f.b.merge(&export(&f.a, mark), &MergeOptions::default())
        .unwrap();
    let mut b = live(&f.b);
    b.sort_by_key(|x| x.lexical());
    assert_eq!(b, vec![Value::Int(32)]);
}

// @tg: verifies:: [[openspec:memory-merge#Merge is union with earliest retraction#Order does not matter]]
#[test]
fn reference_cycles_merge() {
    let f = fleet();
    let me = f.p.origin().unwrap();
    let _ = me;
    // two statements that annotate each other: only a hand-made change set can say so
    let a = CanonId {
        origin: 2,
        counter: 900,
    };
    let b = CanonId {
        origin: 2,
        counter: 901,
    };
    let mut cs = export(&f.a, 0);
    cs.statements.push(ChangeStatement {
        id: a,
        s: CTerm::Stmt(b),
        p: v("note"),
        o: CTerm::Value(Value::str("a")),
        valid: Valid::ALWAYS,
        origin_t: 1,
        origin_instant: 0,
    });
    cs.statements.push(ChangeStatement {
        id: b,
        s: CTerm::Stmt(a),
        p: v("note"),
        o: CTerm::Value(Value::str("b")),
        valid: Valid::ALWAYS,
        origin_t: 1,
        origin_instant: 0,
    });
    let r = f.p.merge(&cs, &MergeOptions::default()).unwrap();
    assert_eq!(r.inserted.len(), 2);
    // and the same change set again changes nothing
    assert!(f
        .p
        .merge(&cs, &MergeOptions::default())
        .unwrap()
        .inserted
        .is_empty());
}

// @tg: verifies:: [[openspec:memory-merge#Bookkeeping and derivations in sync#Independent derivations]]
#[test]
fn independent_derivations_both_stay_and_fall_with_their_support() {
    let dir = tempfile::tempdir().unwrap();
    let p = open(dir.path(), "p.db");
    let support = assert_one(&p, "alice", "worksAt", "acme");
    let a = fork(&p, dir.path(), "a.db");
    let b = fork(&p, dir.path(), "b.db");
    p.make_peer(&a).unwrap();
    p.make_peer(&b).unwrap();
    for db in [&a, &b] {
        db.transact(TxOptions::default(), |tx| {
            tx.derive(
                v("alice"),
                v("risk"),
                Value::str("high"),
                Valid::ALWAYS,
                &[support],
            )
            .map(|_| ())
        })
        .unwrap();
    }
    a.merge(&export(&b, 0), &MergeOptions::default()).unwrap();
    b.merge(&export(&a, 0), &MergeOptions::default()).unwrap();
    let risks = |db: &Db| {
        let view = db.now();
        view.triples(None, None, None)
            .unwrap()
            .iter()
            .filter(|t| view.decode(t.p).unwrap() == v("risk"))
            .count()
    };
    assert_eq!(
        (risks(&a), risks(&b)),
        (2, 2),
        "both derivations stay in both files"
    );
    // retracting the support retracts both
    let since = a.last_t().unwrap();
    a.transact(TxOptions::default(), |tx| tx.retract(support).map(|_| ()))
        .unwrap();
    assert_eq!(risks(&a), 0);
    b.merge(&export(&a, since), &MergeOptions::default())
        .unwrap();
    assert_eq!(risks(&b), 0);
}

// @tg: verifies:: [[openspec:memory-merge#Incremental change sets#Filter keeps closures]]
#[test]
fn a_filtered_export_still_carries_what_a_selected_statement_references() {
    let f = fleet();
    let base = assert_one(&f.a, "x", "p", "o");
    // a layer on the base in another predicate: the filter selects only the layer
    let mark = f.a.last_t().unwrap();
    f.a.transact(TxOptions::default(), |tx| {
        tx.assert(base, v("note"), Value::str("n"), Valid::ALWAYS)
            .map(|_| ())
    })
    .unwrap();
    let cs =
        f.a.export_changes(
            mark,
            &ExportOptions {
                filter: Some(ExportFilter {
                    predicates: vec!["urn:tiramemsu:v:note".into()],
                    graphs: vec![],
                }),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(
        cs.statements.iter().any(|s| s.id.counter == base.n()),
        "the referenced base travels"
    );
    // so the receiver can merge it, even though it never saw the base
    let r = f.p.merge(&cs, &MergeOptions::default()).unwrap();
    assert!(r.inserted.len() >= 2);
}

// @tg: verifies:: [[openspec:memory-merge#Merge preview#Constraint refuses a merge]]
#[cfg(feature = "datalog")]
#[test]
fn a_constraint_refuses_a_merge_and_the_cursor_stays() {
    let dir = tempfile::tempdir().unwrap();
    let p = open(dir.path(), "p.db");
    p.transact(TxOptions::default(), |tx| {
        tx.store_program(
            v("policies"),
            "constraint one_ceo error :- v:role(X, v:CEO), v:role(Y, v:CEO), X != Y.\n",
        )?;
        tx.enforce(v("policies"), true)?;
        Ok(())
    })
    .unwrap();
    let a = fork(&p, dir.path(), "a.db");
    let b = fork(&p, dir.path(), "b.db");
    p.make_peer(&a).unwrap();
    p.make_peer(&b).unwrap();
    assert_one(&a, "x", "role", "CEO");
    assert_one(&b, "y", "role", "CEO");
    let cs = export(&b, 0);
    let before = content(&a);
    let pv = a.preview_merge(&cs, &MergeOptions::default()).unwrap();
    assert!(!pv.would_commit(), "the preview reports the violation");
    let err = a.merge(&cs, &MergeOptions::default()).unwrap_err();
    assert!(matches!(err, Error::ConstraintViolated { .. }), "{err}");
    assert_eq!(content(&a), before);
    assert!(
        a.sync_peers().unwrap().is_empty(),
        "the cursor did not move"
    );
}

// @tg: verifies:: [[openspec:memory-merge#Cross-origin cardinality as read policies#Read-time precedence]]
#[test]
fn origin_precedence_hides_lower_ranked_sys_one_values_on_every_surface() {
    let f = one_schema_fleet();
    age(&f.a, 30);
    age(&f.b, 31);
    f.a.merge(&export(&f.b, 0), &MergeOptions::default())
        .unwrap();
    let sparql = |view: &View<'_>| -> Vec<Value> {
        view.sparql("SELECT ?a WHERE { <urn:tiramemsu:v:alice> <urn:tiramemsu:v:age> ?a }")
            .unwrap()
            .solutions()
            .unwrap()
            .rows
            .iter()
            .filter_map(|r| r[0].clone())
            .collect()
    };
    let cypher = |view: &View<'_>| -> Vec<String> {
        let r = view
            .cypher(
                "MATCH (n) WHERE n.age IS NOT NULL RETURN n.age AS age",
                &Default::default(),
            )
            .unwrap()
            .to_json();
        let mut v: Vec<String> = r["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x[0].to_string())
            .collect();
        v.sort();
        v
    };
    let rust = |view: &View<'_>| -> Vec<Value> {
        view.triples(None, None, None)
            .unwrap()
            .iter()
            .filter(|t| view.decode(t.p).unwrap() == v("age"))
            .map(|t| view.decode(t.o).unwrap())
            .collect()
    };
    // no policy: both values
    let plain = f.a.now();
    let mut both = sparql(&plain);
    both.sort_by_key(|x| x.lexical());
    assert_eq!(both, vec![Value::Int(30), Value::Int(31)]);
    // B outranks A: only 31, on every surface
    let b_first = f.a.now().with_origin_precedence(&[3, 2]).unwrap();
    assert_eq!(sparql(&b_first), vec![Value::Int(31)]);
    assert_eq!(rust(&b_first), vec![Value::Int(31)]);
    assert_eq!(cypher(&b_first), vec!["31".to_string()]);
    assert_eq!(
        cypher(&f.a.now()),
        vec!["[30,31]".to_string()],
        "both values, as a list"
    );
    // A outranks B: only 30; an unlisted origin ranks last
    let a_first = f.a.now().with_origin_precedence(&[2]).unwrap();
    assert_eq!(sparql(&a_first), vec![Value::Int(30)]);
    assert_eq!(rust(&a_first), vec![Value::Int(30)]);
    assert_eq!(cypher(&a_first), vec!["30".to_string()]);
    // the data is untouched
    assert_eq!(rust(&f.a.now()).len(), 2);
    // the list is validated
    assert!(f.a.now().with_origin_precedence(&[0]).is_err());
    assert!(f.a.now().with_origin_precedence(&[1; 9]).is_err());
}

// @tg: verifies:: [[openspec:memory-merge#Merge is union with earliest retraction#Order does not matter]]
#[test]
fn a_merged_store_costs_a_few_bytes_more_per_foreign_statement() {
    const N: usize = 3000;
    let size = |db: Db, path: std::path::PathBuf| {
        drop(db);
        // a closed database is one self-contained file
        std::fs::metadata(path).unwrap().len() as f64
    };
    let dir = tempfile::tempdir().unwrap();
    let f = fleet();
    let write = |db: &Db| {
        db.transact(TxOptions::default(), |tx| {
            for i in 0..N {
                tx.assert(
                    v(&format!("s{}", i % 50)),
                    v("p"),
                    Value::Int(i as i64),
                    Valid::ALWAYS,
                )?;
            }
            Ok(())
        })
        .unwrap();
    };
    write(&f.a);
    let cs = export(&f.a, 0);
    // one file receives the statements by sync (foreign ids), another writes them itself
    let merged = open(dir.path(), "merged.db");
    merged.set_origin(7).unwrap();
    merged.merge(&cs, &MergeOptions::default()).unwrap();
    let local = open(dir.path(), "local.db");
    write(&local);
    let m = size(merged, dir.path().join("merged.db"));
    let l = size(local, dir.path().join("local.db"));
    let per_row = (m - l) / N as f64;
    // measured at about 78 bytes a row (3 000 statements, SQLite): the 8-byte foreign ids
    // in the row and its indexes (the design's +9) and the `merged_from` row with its
    // origin transaction and instant. A ceiling that notices a regression, not a target.
    assert!(per_row < 128.0, "{per_row} bytes more per merged statement");
}

// ---------------------------------------------------------------------------
// Both backends

#[cfg(feature = "redb")]
mod backends {
    use super::*;

    fn open_on(dir: &std::path::Path, name: &str, b: Backend) -> Db {
        Db::open(
            dir.join(name),
            OpenOptions {
                backend: b,
                ..OpenOptions::default()
            },
        )
        .unwrap()
    }

    /// A fork of `db` on backend `b`: forked in place, then converted when it differs.
    fn fork_on(db: &Db, dir: &std::path::Path, name: &str, b: Backend) -> Db {
        if db.backend() == b {
            return fork(db, dir, name);
        }
        let src = format!("{name}.src");
        let info = db.fork(dir.join(&src), &ForkOptions::default()).unwrap();
        tiramemsu::convert(&info.path, &dir.join(name), b).unwrap();
        open_on(dir, name, b)
    }

    /// A root on `bs[0]` with peer forks on `bs[1]` and `bs[2]`, and an unrelated file on `bs[3]`.
    fn fleet_on(bs: [Backend; 4]) -> (tempfile::TempDir, [Db; 4]) {
        let dir = tempfile::tempdir().unwrap();
        let p = open_on(dir.path(), "p.db", bs[0]);
        let a = fork_on(&p, dir.path(), "a.db", bs[1]);
        let b = fork_on(&p, dir.path(), "b.db", bs[2]);
        p.make_peer(&a).unwrap();
        p.make_peer(&b).unwrap();
        let d = open_on(dir.path(), "d.db", bs[3]);
        d.set_origin(9).unwrap();
        (dir, [p, a, b, d])
    }

    const COMBOS: [[Backend; 4]; 4] = [
        [Backend::Sqlite, Backend::Redb, Backend::Redb, Backend::Redb],
        [
            Backend::Redb,
            Backend::Sqlite,
            Backend::Redb,
            Backend::Sqlite,
        ],
        [Backend::Redb, Backend::Redb, Backend::Redb, Backend::Redb],
        [
            Backend::Sqlite,
            Backend::Redb,
            Backend::Sqlite,
            Backend::Redb,
        ],
    ];

    // @tg: verifies:: [[openspec:memory-merge#Peer sync on both backends#A fleet mixes backends]]
    #[test]
    fn a_fleet_mixes_backends_and_converges() {
        for bs in COMBOS {
            let (_dir, files) = fleet_on(bs);
            let [p, a, b, d] = &files;
            assert_eq!(
                (
                    p.origin().unwrap(),
                    a.origin().unwrap(),
                    b.origin().unwrap()
                ),
                (1, 2, 3)
            );
            assert_eq!(p.origins().unwrap().len(), 3);
            let ea = assert_one(a, "x", "p", "from-a");
            let eb = assert_one(b, "y", "p", "from-b");
            assert_one(p, "z", "p", "from-p");
            assert_one(d, "w", "p", "from-d");
            a.transact(TxOptions::default(), |tx| tx.retract(ea).map(|_| ()))
                .unwrap();
            let _ = eb;
            for _ in 0..2 {
                for (i, j) in (0..4)
                    .flat_map(|i| (0..4).map(move |j| (i, j)))
                    .filter(|(i, j)| i != j)
                {
                    files[j]
                        .merge(&export(&files[i], 0), &MergeOptions::default())
                        .unwrap_or_else(|e| panic!("{bs:?} {i}->{j}: {e}"));
                }
            }
            let want = canonical_set(p);
            assert_eq!(want.len(), 4, "{bs:?}");
            for (k, f) in files.iter().enumerate() {
                assert_eq!(canonical_set(f), want, "{bs:?} file {k}");
            }
            let again = a.merge(&export(p, 0), &MergeOptions::default()).unwrap();
            assert!(
                again.inserted.is_empty() && again.retracted.is_empty(),
                "{bs:?}"
            );
            // authorship and cursors work on every backend
            assert!(!a.sync_peers().unwrap().is_empty());
        }
    }

    // @tg: verifies:: [[openspec:memory-merge#Peer sync on both backends#A fleet mixes backends]]
    #[test]
    fn the_random_fleet_converges_on_mixed_backends() {
        for (round, bs) in COMBOS.iter().enumerate() {
            for seed in 1..=6u64 {
                let (_dir, files) = fleet_on(*bs);
                let mut rng =
                    Rng((seed + 100 * round as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
                let mut fresh = 0;
                for _ in 0..30 {
                    match rng.below(10) {
                        0..=3 => {
                            fresh += 1;
                            assert_one(
                                &files[rng.below(4)],
                                &format!("s{}", rng.below(4)),
                                "p",
                                &format!("o{fresh}"),
                            );
                        }
                        4 => {
                            let db = &files[rng.below(4)];
                            let live = live_statements(db);
                            if !live.is_empty() {
                                let e = live[rng.below(live.len())];
                                db.transact(TxOptions::default(), |tx| tx.retract(e).map(|_| ()))
                                    .unwrap();
                            }
                        }
                        5 => {
                            let db = &files[rng.below(4)];
                            let live = live_statements(db);
                            if !live.is_empty() {
                                let e = live[rng.below(live.len())];
                                fresh += 1;
                                db.transact(TxOptions::default(), |tx| {
                                    tx.assert(
                                        e,
                                        v("note"),
                                        Value::str(format!("n{fresh}")),
                                        Valid::ALWAYS,
                                    )
                                    .map(|_| ())
                                })
                                .unwrap();
                            }
                        }
                        _ => {
                            let (i, j) = (rng.below(4), rng.below(4));
                            if i != j {
                                let _ =
                                    files[j].merge(&export(&files[i], 0), &MergeOptions::default());
                            }
                        }
                    }
                }
                for _ in 0..2 {
                    for i in 0..4 {
                        for j in 0..4 {
                            if i != j {
                                files[j]
                                    .merge(&export(&files[i], 0), &MergeOptions::default())
                                    .unwrap_or_else(|e| panic!("{bs:?} seed {seed}: {e}"));
                            }
                        }
                    }
                }
                let want = canonical_set(&files[0]);
                for (k, f) in files.iter().enumerate() {
                    assert_eq!(canonical_set(f), want, "{bs:?} seed {seed} file {k}");
                }
            }
        }
    }

    // @tg: verifies:: [[openspec:memory-merge#Peer sync on both backends#Converting a peer keeps its identity]]
    #[test]
    fn converting_a_peer_keeps_its_identity() {
        let dir = tempfile::tempdir().unwrap();
        let (p, a) = {
            let p = open_on(dir.path(), "p.db", Backend::Sqlite);
            let a = fork(&p, dir.path(), "a.db");
            p.make_peer(&a).unwrap();
            (p, a)
        };
        assert_one(&p, "x", "p", "one");
        assert_one(&a, "y", "p", "two");
        a.merge(&export(&p, 0), &MergeOptions::default()).unwrap();
        p.merge(&export(&a, 0), &MergeOptions::default()).unwrap();
        let (origin, origins, peers, set) = (
            a.origin().unwrap(),
            a.origins().unwrap(),
            a.sync_peers().unwrap(),
            canonical_set(&a),
        );
        drop(a);
        tiramemsu::convert(
            &dir.path().join("a.db"),
            &dir.path().join("a.redb"),
            Backend::Redb,
        )
        .unwrap();
        tiramemsu::convert(
            &dir.path().join("a.redb"),
            &dir.path().join("a2.db"),
            Backend::Sqlite,
        )
        .unwrap();
        for (name, b) in [("a.redb", Backend::Redb), ("a2.db", Backend::Sqlite)] {
            let c = open_on(dir.path(), name, b);
            assert_eq!(c.origin().unwrap(), origin, "{name}");
            assert_eq!(c.origins().unwrap(), origins, "{name}");
            assert_eq!(c.sync_peers().unwrap(), peers, "{name}");
            assert_eq!(canonical_set(&c), set, "{name}");
            // and it still syncs with its old parent
            assert_one(&p, "q", "p", &format!("after-{name}"));
            c.merge(&export(&p, 0), &MergeOptions::default()).unwrap();
        }
    }

    // @tg: verifies:: [[openspec:memory-merge#Peer sync on both backends#Origin precedence on redb]]
    #[test]
    fn origin_precedence_reads_the_same_on_every_backend() {
        for b in [Backend::Sqlite, Backend::Redb] {
            let dir = tempfile::tempdir().unwrap();
            let p = open_on(dir.path(), "p.db", b);
            p.transact(TxOptions::default(), |tx| {
                tx.assert(
                    v("age"),
                    Value::iri("urn:tiramemsu:sys:cardinality"),
                    Value::iri("urn:tiramemsu:sys:one"),
                    Valid::ALWAYS,
                )
                .map(|_| ())
            })
            .unwrap();
            let a = fork_on(&p, dir.path(), "a.db", b);
            let c = fork_on(&p, dir.path(), "c.db", b);
            p.make_peer(&a).unwrap();
            p.make_peer(&c).unwrap();
            age(&a, 30);
            age(&c, 31);
            a.merge(&export(&c, 0), &MergeOptions::default()).unwrap();
            let sparql = |view: &View<'_>| -> Vec<Value> {
                view.sparql("SELECT ?a WHERE { <urn:tiramemsu:v:alice> <urn:tiramemsu:v:age> ?a }")
                    .unwrap()
                    .solutions()
                    .unwrap()
                    .rows
                    .iter()
                    .filter_map(|r| r[0].clone())
                    .collect()
            };
            let cypher = |view: &View<'_>| -> String {
                let r = view
                    .cypher(
                        "MATCH (n) WHERE n.age IS NOT NULL RETURN n.age AS age",
                        &Default::default(),
                    )
                    .unwrap()
                    .to_json();
                r["rows"][0][0].to_string()
            };
            let rust = |view: &View<'_>| -> Vec<Value> {
                view.triples(None, None, None)
                    .unwrap()
                    .iter()
                    .filter(|t| view.decode(t.p).unwrap() == v("age"))
                    .map(|t| view.decode(t.o).unwrap())
                    .collect()
            };
            assert_eq!(sparql(&a.now()).len(), 2, "{b:?}");
            let c_first = a.now().with_origin_precedence(&[3, 2]).unwrap();
            assert_eq!(sparql(&c_first), vec![Value::Int(31)], "{b:?}");
            assert_eq!(rust(&c_first), vec![Value::Int(31)], "{b:?}");
            assert_eq!(cypher(&c_first), "31", "{b:?}");
            let a_first = a.now().with_origin_precedence(&[2]).unwrap();
            assert_eq!(sparql(&a_first), vec![Value::Int(30)], "{b:?}");
            assert_eq!(rust(&a_first), vec![Value::Int(30)], "{b:?}");
            assert_eq!(cypher(&a_first), "30", "{b:?}");
            assert_eq!(rust(&a.now()).len(), 2, "the data is untouched on {b:?}");
        }
    }
}
