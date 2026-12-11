//! Peer sync (OpenSpec change `add-memory-merge`): origin registry, peers, change
//! sets and merge.

use tiramemsu::*;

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
