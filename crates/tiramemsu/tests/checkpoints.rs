//! Memory checkpoints (OpenSpec change `add-memory-checkpoints`): tags,
//! references, net diff, revert and revert preview. Every scenario runs on
//! SQLite and, with the `redb` feature, on redb, and the two results must be
//! equal.

use std::collections::BTreeSet;
use std::sync::Arc;

use tiramemsu::*;

fn v(s: &str) -> Value {
    Value::iri(format!("urn:tiramemsu:v:{s}"))
}

fn backends() -> Vec<Backend> {
    #[allow(unused_mut)]
    let mut out = vec![Backend::Sqlite];
    #[cfg(feature = "redb")]
    out.push(Backend::Redb);
    out
}

fn open(dir: &tempfile::TempDir, b: Backend) -> Db {
    Db::open(
        dir.path().join(format!("c.{}", b.name())),
        OpenOptions {
            backend: b,
            clock: Arc::new(ManualClock::new(1_000)),
            ..OpenOptions::default()
        },
    )
    .unwrap()
}

/// Runs `scenario` on every backend and checks that the results agree.
fn each<R: std::fmt::Debug + PartialEq>(scenario: impl Fn(&Db) -> R) {
    let mut seen: Vec<(Backend, R)> = Vec::new();
    for b in backends() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(&dir, b);
        seen.push((b, scenario(&db)));
    }
    for (b, r) in &seen[1..] {
        assert_eq!(
            r,
            &seen[0].1,
            "{} differs from {}",
            b.name(),
            seen[0].0.name()
        );
    }
}

fn tx(db: &Db, f: impl FnOnce(&mut Tx<'_>) -> Result<()>) -> Result<TxReport> {
    db.transact(TxOptions::default(), f)
}

fn fact(db: &Db, s: &str, p: &str, o: &str) -> Eid {
    let mut e = None;
    tx(db, |t| {
        e = Some(t.assert(v(s), v(p), v(o), Valid::ALWAYS)?.eid());
        Ok(())
    })
    .unwrap();
    e.unwrap()
}

fn tag(db: &Db, name: &str, at: TxRef) -> Result<TxReport> {
    tx(db, |t| t.tag(name, &at).map(|_| ()))
}

/// The live content of a view as decoded `(s, p, o, valid)` rows, without
/// bookkeeping: statements about transactions and `sys:restoredFrom` links.
/// Statement references are rendered through the restored-from chain, so a
/// restored copy reads like its original.
fn content(db: &Db, view: &View<'_>) -> Vec<String> {
    let rf = db
        .now()
        .encode(&Value::iri(vocab::SYS_RESTORED_FROM))
        .unwrap();
    let links: std::collections::HashMap<ObjectId, ObjectId> = match rf {
        Some(rf) => db
            .history()
            .triples(None, Some(rf), None)
            .unwrap()
            .into_iter()
            .map(|t| (t.s, t.o))
            .collect(),
        None => Default::default(),
    };
    let canon = |mut id: ObjectId| {
        while let Some(o) = links.get(&id) {
            id = *o;
        }
        id
    };
    let render = |id: ObjectId| -> String {
        let id = canon(id);
        match id.tag().unwrap() {
            Tag::Stmt => {
                // a statement reference reads as its content
                let t = db
                    .history()
                    .triples(None, None, None)
                    .unwrap()
                    .into_iter()
                    .find(|t| t.eid.oid() == id)
                    .unwrap();
                format!(
                    "<<{:?} {:?} {:?}>>",
                    view.decode(t.s).unwrap(),
                    view.decode(t.p).unwrap(),
                    view.decode(t.o).unwrap()
                )
            }
            _ => format!("{:?}", view.decode(id).unwrap()),
        }
    };
    let all = db.history().triples(None, None, None).unwrap();
    // bookkeeping, and statements standing on it (annotations of history)
    fn bk(all: &[Triple], rf: Option<ObjectId>, t: &Triple) -> bool {
        if t.s.tag().unwrap() == Tag::Tx || Some(t.p) == rf {
            return true;
        }
        [t.s, t.o].iter().any(|id| {
            all.iter()
                .find(|b| b.eid.oid() == *id)
                .is_some_and(|b| bk(all, rf, b))
        })
    }
    let mut out: Vec<String> = view
        .triples(None, None, None)
        .unwrap()
        .into_iter()
        .filter(|t| !bk(&all, rf, t))
        .map(|t| {
            format!(
                "{} {} {} {:?}..{:?}",
                render(t.s),
                render(t.p),
                render(t.o),
                t.v_from,
                t.v_to
            )
        })
        .collect();
    out.sort();
    out
}

fn eids(entries: &[DiffEntry]) -> Vec<Eid> {
    entries.iter().map(|e| e.eid).collect()
}

// --- Tags name committed transactions -------------------------------------------

// @tg: verifies:: [[openspec:memory-checkpoints#Tags name committed transactions#Tag the current state]] {level: integration}
#[test]
fn tag_the_current_state() {
    each(|db| {
        for i in 0..5 {
            fact(db, &format!("s{i}"), "p", "o");
        }
        let r = tag(db, "before-import", TxRef::Tx(5)).unwrap();
        let tags = db.tags().unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].name, "before-import");
        assert_eq!(tags[0].t, TxId(5));
        assert_eq!(tags[0].tagged_in, r.t);
        (tags[0].t, tags[0].tagged_in)
    });
}

// @tg: verifies:: [[openspec:memory-checkpoints#Tags name committed transactions#Duplicate live name]] {level: integration}
#[test]
fn duplicate_live_name() {
    each(|db| {
        for i in 0..5 {
            fact(db, &format!("s{i}"), "p", "o");
        }
        tag(db, "before-import", TxRef::Tx(5)).unwrap();
        let before = db.events_since(0).unwrap().len();
        let r = tag(db, "before-import", TxRef::Tx(3));
        assert!(matches!(r, Err(Error::TagExists { .. })), "{r:?}");
        assert_eq!(db.events_since(0).unwrap().len(), before);
        assert_eq!(db.resolve(&TxRef::parse("before-import")).unwrap(), TxId(5));
    });
}

// @tg: verifies:: [[openspec:memory-checkpoints#Tags name committed transactions#Reuse after untag]] {level: integration}
#[test]
fn reuse_after_untag() {
    each(|db| {
        for i in 0..5 {
            fact(db, &format!("s{i}"), "p", "o");
        }
        tag(db, "before-import", TxRef::Tx(5)).unwrap(); // tx 6
        let untag = tx(db, |t| t.untag("before-import").map(|_| ())).unwrap(); // tx 7
        assert_eq!(untag.t, TxId(7));
        assert!(db.tags().unwrap().is_empty());
        tag(db, "before-import", TxRef::Tx(7)).unwrap(); // tx 8
        let name = TxRef::parse("before-import");
        assert_eq!(db.resolve(&name).unwrap(), TxId(7));
        assert_eq!(db.as_of(TimeRef::Tx(6)).resolve(&name).unwrap(), TxId(5));
        let r = tx(db, |t| t.untag("nope").map(|_| ()));
        assert!(matches!(r, Err(Error::TagNotFound { .. })));
    });
}

// @tg: verifies:: [[openspec:memory-checkpoints#Tags name committed transactions#Future transaction]] {level: integration}
#[test]
fn future_transaction() {
    each(|db| {
        for i in 0..9 {
            fact(db, &format!("s{i}"), "p", "o");
        }
        let r = tag(db, "later", TxRef::Tx(12));
        assert!(
            matches!(r, Err(Error::InvalidTx { t: 12, last: 9 })),
            "{r:?}"
        );
        assert!(matches!(
            tag(db, "zero", TxRef::Tx(0)),
            Err(Error::InvalidTx { .. })
        ));
        // a transaction may tag itself
        let r = tx(db, |t| {
            let me = t.t();
            t.tag("self", &TxRef::Tx(me.0)).map(|_| ())
        })
        .unwrap();
        assert_eq!(db.resolve(&TxRef::parse("self")).unwrap(), r.t);
        for bad in ["", "now", "42", "a\tb"] {
            assert!(
                matches!(tag(db, bad, TxRef::Now), Err(Error::InvalidTag { .. })),
                "{bad:?}"
            );
        }
    });
}

// @tg: verifies:: [[openspec:memory-checkpoints#Tags name committed transactions#Users cannot forge tags]] {level: integration}
#[test]
fn users_cannot_forge_tags() {
    each(|db| {
        fact(db, "a", "p", "o");
        for p in [
            vocab::SYS_TAG,
            vocab::SYS_RESTORED_FROM,
            vocab::SYS_REVERTED_TO,
        ] {
            let r = tx(db, |t| {
                t.assert(TxId(1), Value::iri(p), Value::str("x"), Valid::ALWAYS)
                    .map(|_| ())
            });
            assert!(matches!(r, Err(Error::ReservedNamespace(_))), "{p}: {r:?}");
            let r = tx(db, |t| {
                t.assert(v("a"), Value::iri(p), Value::str("x"), Valid::ALWAYS)
                    .map(|_| ())
            });
            assert!(matches!(r, Err(Error::ReservedNamespace(_))), "{p}: {r:?}");
        }
        assert!(db.tags().unwrap().is_empty());
    });
}

// --- References resolve to transactions -------------------------------------------

// @tg: verifies:: [[openspec:memory-checkpoints#References resolve to transactions#View at a tag equals asOf]] {level: integration}
#[test]
fn view_at_a_tag_equals_as_of() {
    each(|db| {
        let a = fact(db, "alice", "worksAt", "acme");
        fact(db, "bob", "worksAt", "acme");
        fact(db, "carol", "worksAt", "acme");
        fact(db, "dave", "worksAt", "acme");
        tag(db, "v1", TxRef::Tx(4)).unwrap();
        tx(db, |t| t.retract(a).map(|_| ())).unwrap();
        fact(db, "erin", "worksAt", "acme");
        let at = db.at_tag("v1").unwrap();
        let asof = db.as_of(TimeRef::Tx(4));
        let rows = at.triples(None, None, None).unwrap();
        assert_eq!(rows, asof.triples(None, None, None).unwrap());
        assert_eq!(rows.len(), 4);
        rows.len()
    });
}

// @tg: verifies:: [[openspec:memory-checkpoints#References resolve to transactions#Unknown reference]] {level: integration}
#[test]
fn unknown_reference() {
    each(|db| {
        fact(db, "a", "p", "o");
        let r = db.diff(&TxRef::parse("nope"), &TxRef::Now, &DiffOptions::default());
        assert!(matches!(r, Err(Error::TagNotFound { .. })), "{r:?}");
        assert!(matches!(db.at_tag("nope"), Err(Error::TagNotFound { .. })));
        let r = db.diff(&TxRef::Tx(9), &TxRef::Now, &DiffOptions::default());
        assert!(
            matches!(r, Err(Error::InvalidTx { t: 9, last: 1 })),
            "{r:?}"
        );
    });
}

// --- Net diff between two moments -------------------------------------------------

// @tg: verifies:: [[openspec:memory-checkpoints#Net diff between two moments#Assert, retract and supersede in range]] {level: integration}
#[test]
fn assert_retract_and_supersede_in_range() {
    each(|db| {
        let mut e = Vec::new();
        tx(db, |t| {
            e.push(
                t.assert(v("alice"), v("worksAt"), v("acme"), Valid::ALWAYS)?
                    .eid(),
            );
            e.push(
                t.assert(v("bob"), v("worksAt"), v("acme"), Valid::ALWAYS)?
                    .eid(),
            );
            e.push(
                t.assert(v("carol"), v("worksAt"), v("acme"), Valid::ALWAYS)?
                    .eid(),
            );
            Ok(())
        })
        .unwrap();
        tag(db, "a", TxRef::Now).unwrap();
        let (mut e5, mut e6) = (None, None);
        tx(db, |t| {
            e5 = Some(
                t.assert(v("dave"), v("worksAt"), v("acme"), Valid::ALWAYS)?
                    .eid(),
            );
            t.retract(e[1])?;
            e6 = Some(t.supersede(
                e[2],
                Patch {
                    o: Some(v("initech")),
                    ..Patch::default()
                },
            )?);
            Ok(())
        })
        .unwrap();
        let (e5, e6) = (e5.unwrap(), e6.unwrap());
        let d = db
            .diff(&TxRef::parse("a"), &TxRef::Now, &DiffOptions::default())
            .unwrap();
        let added: BTreeSet<Eid> = eids(&d.added).into_iter().collect();
        assert!(added.contains(&e5) && added.contains(&e6), "{d:?}");
        // the supersede link is a statement too; nothing else was added
        assert_eq!(
            d.added
                .iter()
                .filter(|x| x.p != Value::iri(vocab::SYS_SUPERSEDES))
                .count(),
            2
        );
        assert_eq!(eids(&d.removed), vec![e[1], e[2]]);
        assert_eq!(d.removed[0].kind, Some(RetKind::Explicit));
        assert_eq!(d.removed[1].kind, Some(RetKind::Supersede));
        assert_eq!(d.superseded, vec![(e[2], e6)]);
        assert!(d.complete);
        (eids(&d.added), eids(&d.removed), d.superseded)
    });
}

// @tg: verifies:: [[openspec:memory-checkpoints#Net diff between two moments#Transient statement]] {level: integration}
#[test]
fn transient_statement() {
    each(|db| {
        fact(db, "alice", "worksAt", "acme");
        tag(db, "a", TxRef::Now).unwrap();
        let e = fact(db, "temp", "is", "here");
        tx(db, |t| t.retract(e).map(|_| ())).unwrap();
        let d = db
            .diff(&TxRef::parse("a"), &TxRef::Now, &DiffOptions::default())
            .unwrap();
        assert!(d.is_empty() && d.transient.is_empty(), "{d:?}");
        let opts = DiffOptions {
            include_transient: true,
            ..DiffOptions::default()
        };
        let d = db.diff(&TxRef::parse("a"), &TxRef::Now, &opts).unwrap();
        assert!(d.is_empty());
        assert_eq!(eids(&d.transient), vec![e]);
    });
}

// @tg: verifies:: [[openspec:memory-checkpoints#Net diff between two moments#Reversed range]] {level: integration}
#[test]
fn reversed_range() {
    each(|db| {
        let a = fact(db, "alice", "worksAt", "acme");
        tag(db, "a", TxRef::Now).unwrap();
        let b = fact(db, "bob", "worksAt", "acme");
        tx(db, |t| t.retract(a).map(|_| ())).unwrap();
        let fwd = db
            .diff(&TxRef::parse("a"), &TxRef::Now, &DiffOptions::default())
            .unwrap();
        let back = db
            .diff(&TxRef::Now, &TxRef::parse("a"), &DiffOptions::default())
            .unwrap();
        assert_eq!(eids(&fwd.added), vec![b]);
        assert_eq!(eids(&fwd.removed), vec![a]);
        assert_eq!(eids(&back.added), eids(&fwd.removed));
        assert_eq!(eids(&back.removed), eids(&fwd.added));
    });
}

// @tg: verifies:: [[openspec:memory-checkpoints#Net diff between two moments#Content mode hides a revert]] {level: integration}
#[test]
fn content_mode_hides_a_revert() {
    each(|db| {
        let a = fact(db, "alice", "worksAt", "acme");
        tag(db, "a", TxRef::Now).unwrap();
        tx(db, |t| t.retract(a).map(|_| ())).unwrap();
        let r = db
            .revert_to(&TxRef::parse("a"), &RevertOptions::default())
            .unwrap();
        assert_eq!(r.restored.len(), 1);
        let restored = r.restored[0].1;
        let d = db
            .diff(&TxRef::parse("a"), &TxRef::Now, &DiffOptions::default())
            .unwrap();
        assert_eq!(eids(&d.removed), vec![a]);
        assert_eq!(eids(&d.added), vec![restored]);
        let by_content = DiffOptions {
            by_content: true,
            ..DiffOptions::default()
        };
        let d = db
            .diff(&TxRef::parse("a"), &TxRef::Now, &by_content)
            .unwrap();
        assert!(d.is_empty(), "{d:?}");
    });
}

// --- Revert restores content without deleting history ---------------------------

/// A source memory with one root fact and 39 layers on it: a 40-statement bundle.
fn bad_bundle(dir: &tempfile::TempDir) -> Bundle {
    let src = Db::open(dir.path().join("src.db"), OpenOptions::default()).unwrap();
    let mut root = None;
    tx(&src, |t| {
        let e = t
            .assert(v("mallory"), v("worksAt"), v("acme"), Valid::ALWAYS)?
            .eid();
        for i in 0..39 {
            t.assert(e, v(&format!("note{i}")), Value::Int(i), Valid::ALWAYS)?;
        }
        root = Some(e);
        Ok(())
    })
    .unwrap();
    src.now().bundle(root.unwrap()).unwrap()
}

// @tg: verifies:: [[openspec:memory-checkpoints#Revert restores content without deleting history#Undo a bad import]] {level: integration}
#[test]
fn undo_a_bad_import() {
    let srcdir = tempfile::tempdir().unwrap();
    let bundle = bad_bundle(&srcdir);
    assert_eq!(bundle.statements.len(), 40);
    each(|db| {
        let mut held = Vec::new();
        tx(db, |t| {
            for who in ["alice", "bob", "carol", "dave"] {
                held.push(
                    t.assert(v(who), v("worksAt"), v("acme"), Valid::ALWAYS)?
                        .eid(),
                );
            }
            Ok(())
        })
        .unwrap();
        tag(db, "clean", TxRef::Now).unwrap();
        let clean = content(db, &db.at_tag("clean").unwrap());
        tx(db, |t| {
            t.import_bundle(&bundle)?;
            for e in &held[..3] {
                t.supersede(
                    *e,
                    Patch {
                        o: Some(v("evilcorp")),
                        ..Patch::default()
                    },
                )?;
            }
            Ok(())
        })
        .unwrap();
        assert_ne!(content(db, &db.now()), clean);
        let r = db
            .revert_to(&TxRef::parse("clean"), &RevertOptions::default())
            .unwrap();
        // 40 imported + 3 new versions + 3 supersede links
        assert_eq!(r.retracted.len(), 46, "{r:?}");
        assert_eq!(r.restored.len(), 3);
        assert_eq!(
            r.restored.iter().map(|p| p.0).collect::<Vec<_>>(),
            held[..3].to_vec()
        );
        assert_eq!(content(db, &db.now()), clean);
        let by_content = DiffOptions {
            by_content: true,
            ..DiffOptions::default()
        };
        let d = db
            .diff(&TxRef::parse("clean"), &TxRef::Now, &by_content)
            .unwrap();
        assert!(d.is_empty(), "{d:?}");
        // the revert is recorded on its transaction
        let rt = db
            .now()
            .encode(&Value::iri(vocab::SYS_REVERTED_TO))
            .unwrap()
            .unwrap();
        let rec = db.now().triples(Some(r.t.oid()), Some(rt), None).unwrap();
        assert_eq!(rec.len(), 1);
        assert_eq!(rec[0].o, r.target.oid());
        (r.retracted.len(), r.restored.len())
    });
}

// @tg: verifies:: [[openspec:memory-checkpoints#Revert restores content without deleting history#Layers and graph memberships come back]] {level: integration}
#[test]
fn layers_and_graph_memberships_come_back() {
    each(|db| {
        let mut e1 = None;
        tx(db, |t| {
            let e = t
                .assert(v("alice"), v("worksAt"), v("acme"), Valid::ALWAYS)?
                .eid();
            t.assert(e, v("confidence"), Value::Double(0.8), Valid::ALWAYS)?;
            t.add_to_graph(e, v("g"), AssertOpts::default())?;
            e1 = Some(e);
            Ok(())
        })
        .unwrap();
        let e1 = e1.unwrap();
        tag(db, "t", TxRef::Now).unwrap();
        let before = content(db, &db.at_tag("t").unwrap());
        let cascade = tx(db, |t| t.retract(e1).map(|_| ())).unwrap();
        assert!(cascade.retracted.len() + cascade.memberships_retracted.len() >= 3);
        assert_eq!(
            db.now()
                .graph_members(db.now().encode(&v("g")).unwrap().unwrap())
                .unwrap()
                .len(),
            0
        );
        let r = db
            .revert_to(&TxRef::parse("t"), &RevertOptions::default())
            .unwrap();
        let new = r.restored.iter().find(|p| p.0 == e1).unwrap().1;
        let now = db.now();
        let conf = now.encode(&v("confidence")).unwrap().unwrap();
        let layer = now.triples(Some(new.oid()), Some(conf), None).unwrap();
        assert_eq!(layer.len(), 1);
        assert_eq!(now.decode(layer[0].o).unwrap(), Value::Double(0.8));
        let g = now.encode(&v("g")).unwrap().unwrap();
        assert_eq!(now.graph_members(g).unwrap(), vec![new]);
        assert_eq!(content(db, &now), before);
        r.restored.len()
    });
}

// @tg: verifies:: [[openspec:memory-checkpoints#Revert restores content without deleting history#History is kept]] {level: integration}
#[test]
fn history_is_kept() {
    each(|db| {
        let a = fact(db, "alice", "worksAt", "acme");
        tag(db, "t", TxRef::Now).unwrap();
        fact(db, "bob", "worksAt", "acme");
        tx(db, |t| t.retract(a).map(|_| ())).unwrap();
        let last = db.resolve(&TxRef::Now).unwrap().0;
        let snapshot = |db: &Db| -> Vec<Vec<Triple>> {
            (1..=last)
                .map(|t| db.as_of(TimeRef::Tx(t)).triples(None, None, None).unwrap())
                .collect()
        };
        let before = snapshot(db);
        let rows_before = db.history().triples(None, None, None).unwrap();
        db.revert_to(&TxRef::parse("t"), &RevertOptions::default())
            .unwrap();
        assert_eq!(snapshot(db), before);
        let rows_after = db.history().triples(None, None, None).unwrap();
        // every old row is still there, unchanged except for retractions made now
        for old in &rows_before {
            let now = rows_after
                .iter()
                .find(|r| r.eid == old.eid)
                .expect("row kept");
            assert_eq!(
                (now.s, now.p, now.o, now.t_add),
                (old.s, old.p, old.o, old.t_add)
            );
            if old.t_ret.is_some() {
                assert_eq!(now.t_ret, old.t_ret);
            }
        }
        rows_after.len() - rows_before.len()
    });
}

// @tg: verifies:: [[openspec:memory-checkpoints#Revert restores content without deleting history#Revert can be undone]] {level: integration}
#[test]
fn revert_can_be_undone() {
    each(|db| {
        let a = fact(db, "alice", "worksAt", "acme");
        tag(db, "t", TxRef::Now).unwrap();
        fact(db, "bob", "worksAt", "acme");
        tx(db, |t| t.retract(a).map(|_| ())).unwrap();
        let before = content(db, &db.now());
        let opts = RevertOptions {
            tag_before: Some("pre-revert".into()),
        };
        db.revert_to(&TxRef::parse("t"), &opts).unwrap();
        assert_ne!(content(db, &db.now()), before);
        db.revert_to(&TxRef::parse("pre-revert"), &RevertOptions::default())
            .unwrap();
        assert_eq!(content(db, &db.now()), before);
        let by_content = DiffOptions {
            by_content: true,
            ..DiffOptions::default()
        };
        let d = db
            .diff(&TxRef::parse("pre-revert"), &TxRef::Now, &by_content)
            .unwrap();
        assert!(d.is_empty(), "{d:?}");
    });
}

// --- Revert respects constraints ----------------------------------------------------

// @tg: verifies:: [[openspec:memory-checkpoints#Revert respects constraints and erasure#Unique conflict with a later statement]] {level: integration}
#[test]
fn unique_conflict_with_a_later_statement() {
    each(|db| {
        tx(db, |t| {
            t.assert(
                v("email"),
                Value::iri(vocab::SYS_UNIQUE),
                Value::Bool(true),
                Valid::ALWAYS,
            )?;
            Ok(())
        })
        .unwrap();
        let mut e = None;
        tx(db, |t| {
            e = Some(
                t.assert(v("alice"), v("email"), Value::str("a@x"), Valid::ALWAYS)?
                    .eid(),
            );
            Ok(())
        })
        .unwrap();
        tag(db, "t", TxRef::Now).unwrap();
        tx(db, |t| t.retract(e.unwrap()).map(|_| ())).unwrap();
        tx(db, |t| {
            t.assert(v("mallory"), v("email"), Value::str("a@x"), Valid::ALWAYS)
                .map(|_| ())
        })
        .unwrap();
        let r = db
            .revert_to(&TxRef::parse("t"), &RevertOptions::default())
            .unwrap();
        assert_eq!(r.retracted.len(), 1);
        let email = db.now().encode(&v("email")).unwrap().unwrap();
        let holders = db.now().triples(None, Some(email), None).unwrap();
        assert_eq!(holders.len(), 1);
        assert_eq!(db.now().decode(holders[0].s).unwrap(), v("alice"));
    });
}

// --- Revert preview -----------------------------------------------------------------

// @tg: verifies:: [[openspec:memory-checkpoints#Revert preview#Preview matches the revert]] {level: integration}
#[test]
fn preview_matches_the_revert() {
    each(|db| {
        let a = fact(db, "alice", "worksAt", "acme");
        tag(db, "t", TxRef::Now).unwrap();
        fact(db, "bob", "worksAt", "acme");
        tx(db, |t| t.retract(a).map(|_| ())).unwrap();
        let events = db.events_since(0).unwrap().len();
        let last = db.resolve(&TxRef::Now).unwrap();
        let p = db
            .preview_revert(&TxRef::parse("t"), &RevertOptions::default())
            .unwrap();
        assert!(p.would_commit());
        assert_eq!(db.events_since(0).unwrap().len(), events);
        assert_eq!(db.resolve(&TxRef::Now).unwrap(), last);
        let pr = p.report.unwrap();
        let r = db
            .revert_to(&TxRef::parse("t"), &RevertOptions::default())
            .unwrap();
        assert_eq!(pr.retracted, r.retracted);
        assert_eq!(
            pr.restored.iter().map(|x| x.0).collect::<Vec<_>>(),
            r.restored.iter().map(|x| x.0).collect::<Vec<_>>()
        );
        // the preview's ids were burned
        assert_ne!(pr.restored[0].1, r.restored[0].1);
        assert_eq!(pr.t, r.t);
    });
}

// @tg: verifies:: [[openspec:memory-checkpoints#Revert preview#Preview reports a failure]] {level: integration}
#[test]
fn preview_reports_a_failure() {
    each(|db| {
        fact(db, "alice", "worksAt", "acme");
        tag(db, "t", TxRef::Now).unwrap();
        tag(db, "taken", TxRef::Now).unwrap();
        fact(db, "bob", "worksAt", "acme");
        let events = db.events_since(0).unwrap().len();
        let opts = RevertOptions {
            tag_before: Some("taken".into()),
        };
        let p = db.preview_revert(&TxRef::parse("t"), &opts).unwrap();
        assert!(!p.would_commit());
        assert!(matches!(p.failure, Some(Error::TagExists { .. })), "{p:?}");
        assert!(p.report.is_none());
        assert_eq!(db.events_since(0).unwrap().len(), events);
        // an unknown target is an error, not an outcome
        assert!(db
            .preview_revert(&TxRef::parse("nope"), &RevertOptions::default())
            .is_err());
    });
}

// --- Checkpoint surfaces ------------------------------------------------------------

// @tg: verifies:: [[openspec:memory-checkpoints#Checkpoint surfaces#Same result on both backends]] {level: integration}
#[test]
fn same_result_on_both_backends() {
    // `each` compares every backend's result with SQLite's
    each(|db| {
        let a = fact(db, "alice", "worksAt", "acme");
        tag(db, "v1", TxRef::Now).unwrap();
        let b = fact(db, "bob", "worksAt", "acme");
        tx(db, |t| {
            t.supersede(
                a,
                Patch {
                    o: Some(v("initech")),
                    ..Patch::default()
                },
            )?;
            t.assert(b, v("confidence"), Value::Double(0.5), Valid::ALWAYS)?;
            Ok(())
        })
        .unwrap();
        let d = db
            .diff(&TxRef::parse("v1"), &TxRef::Now, &DiffOptions::default())
            .unwrap();
        let p = db
            .preview_revert(&TxRef::parse("v1"), &RevertOptions::default())
            .unwrap();
        let r = db
            .revert_to(&TxRef::parse("v1"), &RevertOptions::default())
            .unwrap();
        let after = db
            .diff(
                &TxRef::parse("v1"),
                &TxRef::Now,
                &DiffOptions {
                    by_content: true,
                    ..DiffOptions::default()
                },
            )
            .unwrap();
        assert!(after.is_empty());
        (
            d,
            p.report.map(|x| x.retracted),
            r,
            db.tags().unwrap(),
            content(db, &db.now()),
        )
    });
}

// --- Properties ---------------------------------------------------------------------

mod props {
    use super::*;
    use proptest::prelude::*;

    #[derive(Clone, Debug)]
    enum Op {
        Assert(u8, u8, u8),
        Layer(usize, u8),
        Retract(usize),
        Supersede(usize, u8),
        Revert(usize),
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            (0u8..4, 0u8..3, 0u8..4).prop_map(|(s, p, o)| Op::Assert(s, p, o)),
            (any::<usize>(), 0u8..3).prop_map(|(i, o)| Op::Layer(i, o)),
            any::<usize>().prop_map(Op::Retract),
            (any::<usize>(), 0u8..4).prop_map(|(i, o)| Op::Supersede(i, o)),
            any::<usize>().prop_map(Op::Revert),
        ]
    }

    /// Applies one operation as one transaction; refused operations are skipped.
    fn apply(db: &Db, op: &Op) {
        if let Op::Revert(i) = op {
            let last = db.resolve(&TxRef::Now).map(|t| t.0).unwrap_or(0);
            if last >= 1 {
                let target = 1 + (*i as u64 % last);
                db.revert_to(&TxRef::Tx(target), &RevertOptions::default())
                    .unwrap();
            }
            return;
        }
        let live: Vec<Eid> = db
            .now()
            .triples(None, None, None)
            .unwrap()
            .iter()
            .filter(|t| t.s.tag().unwrap() != Tag::Tx)
            .map(|t| t.eid)
            .collect();
        let pick = |i: usize| live.get(i % live.len().max(1)).copied();
        let _ = tx(db, |t| match op {
            Op::Assert(s, p, o) => t
                .assert(
                    v(&format!("s{s}")),
                    v(&format!("p{p}")),
                    v(&format!("o{o}")),
                    Valid::ALWAYS,
                )
                .map(|_| ()),
            Op::Layer(i, o) => match pick(*i) {
                Some(e) => t
                    .assert(e, v("note"), Value::Int(*o as i64), Valid::ALWAYS)
                    .map(|_| ()),
                None => Ok(()),
            },
            Op::Retract(i) => match pick(*i) {
                Some(e) => t.retract(e).map(|_| ()),
                None => Ok(()),
            },
            Op::Supersede(i, o) => match pick(*i) {
                Some(e) => t
                    .supersede(
                        e,
                        Patch {
                            o: Some(v(&format!("o{o}"))),
                            ..Patch::default()
                        },
                    )
                    .map(|_| ()),
                None => Ok(()),
            },
            Op::Revert(_) => unreachable!(),
        });
    }

    fn eid_set(view: &View<'_>) -> BTreeSet<Eid> {
        view.triples(None, None, None)
            .unwrap()
            .iter()
            .map(|t| t.eid)
            .collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: std::env::var("CHECKPOINT_CASES").ok().and_then(|c| c.parse().ok()).unwrap_or(48), ..ProptestConfig::default() })]

        // @tg: verifies:: [[openspec:memory-checkpoints#Net diff between two moments#Diff replays exactly]] {level: integration}
        #[test]
        fn diff_replays_exactly(ops in prop::collection::vec(op(), 1..30), a in any::<usize>(), b in any::<usize>()) {
            let dir = tempfile::tempdir().unwrap();
            let db = open(&dir, Backend::Sqlite);
            for o in &ops {
                apply(&db, o);
            }
            let last = db.resolve(&TxRef::Now).map(|t| t.0).unwrap_or(0);
            prop_assume!(last >= 1);
            let (a, b) = (1 + (a as u64 % last), 1 + (b as u64 % last));
            let opts = DiffOptions { include_bookkeeping: true, ..DiffOptions::default() };
            let d = db.diff(&TxRef::Tx(a), &TxRef::Tx(b), &opts).unwrap();
            let mut s = eid_set(&db.as_of(TimeRef::Tx(a)));
            for r in &d.removed {
                prop_assert!(s.remove(&r.eid), "removed {:?} was not live at {a}", r.eid);
            }
            for r in &d.added {
                prop_assert!(s.insert(r.eid), "added {:?} was live at {a}", r.eid);
            }
            prop_assert_eq!(s, eid_set(&db.as_of(TimeRef::Tx(b))));
        }

        // @tg: verifies:: [[openspec:memory-checkpoints#Revert restores content without deleting history#Revert equals the past]] {level: integration}
        #[test]
        fn revert_equals_the_past(ops in prop::collection::vec(op(), 1..30), at in any::<usize>()) {
            let dir = tempfile::tempdir().unwrap();
            let db = open(&dir, Backend::Sqlite);
            for o in &ops {
                apply(&db, o);
            }
            let last = db.resolve(&TxRef::Now).map(|t| t.0).unwrap_or(0);
            prop_assume!(last >= 1);
            let target = 1 + (at as u64 % last);
            let past = content(&db, &db.as_of(TimeRef::Tx(target)));
            db.revert_to(&TxRef::Tx(target), &RevertOptions::default()).unwrap();
            prop_assert_eq!(content(&db, &db.now()), past);
            let d = db
                .diff(&TxRef::Tx(target), &TxRef::Now, &DiffOptions { by_content: true, ..DiffOptions::default() })
                .unwrap();
            prop_assert!(d.is_empty(), "{:?}", d);
        }
    }
}
