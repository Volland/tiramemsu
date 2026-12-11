//! Peer sync (OpenSpec change `add-memory-merge`): origin registry, peers, change
//! sets and merge.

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
    let reg = |db: &Db| db.origins().unwrap().into_iter().map(|o| (o.n, o.uuid)).collect::<Vec<_>>();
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
    assert!(matches!(open(dir.path(), "q.db").set_origin(0), Err(Error::OriginConflict { .. })));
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
    assert!(matches!(p.make_peer(&merged), Err(Error::Unsupported { .. })));
    let peer = fork(&p, dir.path(), "peer.db");
    p.make_peer(&peer).unwrap();
    assert_one(&peer, "y", "p", "o");
    assert!(matches!(p.merge_back(&peer, &MergeBackOptions::default()), Err(Error::Unsupported { .. })));
}

// @tg: verifies:: [[openspec:memory-merge#Peer assignment refusals#Fork made at a checkpoint cannot become a peer]]
#[test]
fn a_fork_made_at_a_checkpoint_and_a_fork_of_a_fork_without_a_number() {
    let dir = tempfile::tempdir().unwrap();
    let p = open(dir.path(), "p.db");
    assert_one(&p, "a", "p", "o");
    p.transact(TxOptions::default(), |tx| tx.tag("early", &TxRef::Now).map(|_| ())).unwrap();
    assert_one(&p, "b", "p", "o");
    let info = p
        .fork(dir.path().join("at.db"), &ForkOptions { at: Some(TxRef::Tag("early".into())), ..Default::default() })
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
    assert!(matches!(p.make_peer(&other), Err(Error::UnknownFork { .. })));
}

fn notes(db: &Db, subject_iri: &str) -> Vec<Option<Value>> {
    db.now()
        .sparql(&format!("SELECT ?n WHERE {{ <{subject_iri}> <urn:tiramemsu:v:note> ?n }}"))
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
        .sparql(&format!("INSERT DATA {{ <{plain}> <urn:tiramemsu:v:note> \"before\" }}"))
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
        .sparql(&format!("INSERT DATA {{ <{dotted}> <urn:tiramemsu:v:note> \"after\" }}"))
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
    let r = p
        .now()
        .sparql(&format!("INSERT DATA {{ <{foreign}> <urn:tiramemsu:v:note> \"x\" }}"));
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
    let st = cs.statements.iter().find(|s| s.id.counter == e.n()).unwrap();
    assert_eq!(st.id.origin, 2);
    let r = f.p.merge(&cs, &MergeOptions::default()).unwrap();
    assert_eq!(r.inserted.len(), 1);
    // P holds it as origin 2, rendered with the dotted form
    assert_eq!(r.inserted[0].oid().origin(), Some(2));
    assert_eq!(Value::Stmt(r.inserted[0]).lexical(), format!("urn:tiramemsu:stmt:2.{}", e.n()));
    // B merges P's relay and holds the same canonical statement
    let relay = export(&f.p, 0);
    let rb = f.b.merge(&relay, &MergeOptions::default()).unwrap();
    assert!(rb.inserted.iter().any(|x| Value::Stmt(*x).lexical().ends_with(&format!("2.{}", e.n()))));
    // A still holds it as local
    assert_eq!(e.oid().origin(), Some(0));
    // and merging A's own change set at A inserts nothing (own statements come home)
    let back = f.a.merge(&export(&f.p, 0), &MergeOptions::default()).unwrap();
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
    let st = cs.statements.iter_mut().find(|s| matches!(&s.o, CTerm::Value(Value::Iri(i)) if i.ends_with(":o"))).unwrap();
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
    f.p.merge(&export(&f.a, 0), &MergeOptions::default()).unwrap();
    // P layers a note on A's statement, through the dotted form
    let iri = format!("urn:tiramemsu:stmt:2.{}", e.n());
    f.p.now().sparql(&format!("INSERT DATA {{ <{iri}> <urn:tiramemsu:v:note> \"x\" }}")).unwrap();
    // A retracts and P merges the retraction
    let since = f.a.last_t().unwrap();
    f.a.transact(TxOptions::default(), |tx| tx.retract(e).map(|_| ())).unwrap();
    let r = f.p.merge(&export(&f.a, since), &MergeOptions::default()).unwrap();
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
    let st = cs.statements.iter().find(|s| s.id.counter == e.n()).unwrap().clone();
    let r = f.p.merge(&cs, &MergeOptions::default()).unwrap();
    let merged = r.inserted[0];
    let t_add = f.p.history().triples(None, None, None).unwrap().into_iter().find(|t| t.eid == merged).unwrap().t_add;
    assert_eq!(t_add.0, f.p.last_t().unwrap());
    let rows = f.p.read_sql(&format!("SELECT origin, origin_t, origin_instant FROM merged_from WHERE eid = {}", merged.oid().raw())).unwrap();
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
    f.a.transact(TxOptions::default(), |tx| tx.retract(base).map(|_| ())).unwrap();
    let iri = format!("urn:tiramemsu:stmt:2.{}", base.n());
    let b_mark = f.b.last_t().unwrap();
    f.b.now().sparql(&format!("INSERT DATA {{ <{iri}> <urn:tiramemsu:v:note> \"late\" }}")).unwrap();
    let retraction = export(&f.a, a_mark);
    let layer = export(&f.b, b_mark);
    // P merges the retraction first, then the layer
    f.p.merge(&retraction, &MergeOptions::default()).unwrap();
    let r1 = f.p.merge(&layer, &MergeOptions::default()).unwrap();
    assert_eq!(r1.late_arrivals.len(), 1);
    // a fourth file would take them the other way round: use A itself
    let r2 = f.a.merge(&layer, &MergeOptions::default()).unwrap();
    assert_eq!(r2.late_arrivals.len(), 1, "the layer arrives over the retracted base in A too");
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
