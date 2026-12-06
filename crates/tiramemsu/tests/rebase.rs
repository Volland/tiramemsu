//! Rebase of a fork onto its parent's present state (OpenSpec change `add-memory-rebase`).

use std::path::{Path, PathBuf};

use proptest::prelude::*;
use tiramemsu::*;

fn tmp(name: &str) -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join(name);
    (d, p)
}

fn backends() -> Vec<Backend> {
    let mut v = vec![Backend::Sqlite];
    if cfg!(feature = "redb") {
        v.push(Backend::Redb);
    }
    v
}

fn make(path: &Path, backend: Backend) -> Db {
    Db::create(path, backend, OpenOptions::default()).unwrap()
}

fn v(s: &str) -> Value {
    Value::iri(format!("urn:tiramemsu:v:{s}"))
}

fn put(db: &Db, s: &str, p: &str, o: Value) -> Eid {
    let mut eid = Eid::new(0);
    db.transact(TxOptions::default(), |tx| {
        eid = tx.assert(v(s), v(p), o, Valid::ALWAYS)?.eid();
        Ok(())
    })
    .unwrap();
    eid
}

fn declare_one(db: &Db, p: &str) {
    db.transact(TxOptions::default(), |tx| {
        tx.assert(
            v(p),
            Value::iri(vocab::SYS_CARDINALITY),
            Value::iri(vocab::SYS_ONE),
            Valid::ALWAYS,
        )?;
        Ok(())
    })
    .unwrap();
}

fn declare_unique(db: &Db, p: &str) {
    db.transact(TxOptions::default(), |tx| {
        tx.assert(
            v(p),
            Value::iri(vocab::SYS_UNIQUE),
            Value::Bool(true),
            Valid::ALWAYS,
        )?;
        Ok(())
    })
    .unwrap();
}

fn forked(db: &Db, dir: &Path, name: &str, label: Option<&str>) -> (ForkInfo, Db) {
    let info = db
        .fork(
            dir.join(name),
            &ForkOptions {
                label: label.map(str::to_string),
                ..ForkOptions::default()
            },
        )
        .unwrap();
    let child = Db::open(&info.path, OpenOptions::default()).unwrap();
    (info, child)
}

fn stmt_of(db: &Db, eid: Eid) -> Option<Triple> {
    db.history()
        .triples(None, None, None)
        .unwrap()
        .into_iter()
        .find(|t| t.eid == eid)
}

fn live_user_content(db: &Db) -> Vec<(String, String, String, Valid)> {
    let view = db.now();
    let mut out = Vec::new();
    for t in view.triples(None, None, None).unwrap() {
        let d = |o| match view.decode(o).unwrap() {
            Value::Iri(s) => s,
            other => format!("{other:?}"),
        };
        let p = d(t.p);
        if p.starts_with("urn:tiramemsu:v:") {
            out.push((d(t.s), p, d(t.o), t.valid()));
        }
    }
    out.sort_by(|a, b| {
        (&a.0, &a.1, &a.2, a.3.from, a.3.to).cmp(&(&b.0, &b.1, &b.2, b.3.from, b.3.to))
    });
    out
}

fn live_values_of(db: &Db, s: &str, p: &str) -> Vec<(Eid, Value)> {
    let view = db.now();
    let sid = view.encode(&v(s)).unwrap();
    let pid = view.encode(&v(p)).unwrap();
    let (Some(sid), Some(pid)) = (sid, pid) else {
        return Vec::new();
    };
    view.triples(Some(sid), Some(pid), None)
        .unwrap()
        .into_iter()
        .map(|t| (t.eid, view.decode(t.o).unwrap()))
        .collect()
}

// =========================================================================
// Core rebase scenarios
// =========================================================================

// @tg: verifies:: [[openspec:memory-rebase#Rebase re-forks and replays#Fork catches up]] {level: integration}
#[test]
fn fork_catches_up_on_rebase() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        put(&parent, "base", "k", v("v0"));
        let (_info, old) = forked(&parent, d.path(), "old.db", Some("feat"));

        put(&old, "alice", "likes", v("tea"));
        put(&parent, "bob", "likes", v("coffee"));
        let parent_last = parent.last_t().unwrap();
        let old_last_before = old.last_t().unwrap();

        let new_path = d.path().join("new.db");
        let rep = parent
            .rebase(&old, &new_path, &RebaseOptions::default())
            .unwrap();
        assert!(rep.applied, "{b:?}");
        assert_eq!(rep.fork_t, parent_last, "{b:?}");
        assert_eq!(rep.inserted.len(), 1, "{b:?}");
        // Old fork untouched
        assert_eq!(old.last_t().unwrap(), old_last_before, "{b:?}");

        let new_db = Db::open(&new_path, OpenOptions::default()).unwrap();
        assert_eq!(
            new_db.identity().unwrap().parent.unwrap().fork_t,
            parent_last,
            "{b:?}"
        );
        assert_eq!(live_values_of(&new_db, "alice", "likes").len(), 1, "{b:?}");
        assert_eq!(live_values_of(&new_db, "bob", "likes").len(), 1, "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-rebase#Rebase re-forks and replays#Already merged work is not replayed]] {level: integration}
#[test]
fn already_merged_work_is_inherited_not_replayed() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (_info, old) = forked(&parent, d.path(), "old.db", Some("inc"));
        put(&old, "alice", "step", Value::Int(1));
        parent
            .merge_back(&old, &MergeBackOptions::default())
            .unwrap();
        put(&old, "alice", "step", Value::Int(2));
        put(&parent, "bob", "step", Value::Int(99));

        let new_path = d.path().join("new.db");
        let rep = parent
            .rebase(&old, &new_path, &RebaseOptions::default())
            .unwrap();
        assert_eq!(rep.inserted.len(), 1, "{b:?}: {:?}", rep.inserted);
        assert_eq!(rep.inserted[0].o, Value::Int(2), "{b:?}");
        let new_db = Db::open(&new_path, OpenOptions::default()).unwrap();
        assert_eq!(live_values_of(&new_db, "alice", "step").len(), 2, "{b:?}");
        assert_eq!(live_values_of(&new_db, "bob", "step").len(), 1, "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-rebase#Rebase re-forks and replays#A fork made at a checkpoint is brought forward]] {level: integration}
#[test]
fn checkpoint_fork_is_brought_forward_without_retracting_later_parent_work() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        put(&parent, "a", "k", Value::Int(1));
        parent
            .transact(TxOptions::default(), |tx| {
                tx.tag("t1", &TxRef::Now)?;
                Ok(())
            })
            .unwrap();
        put(&parent, "b", "k", Value::Int(2));
        put(&parent, "c", "k", Value::Int(3));

        let old_path = d.path().join("cp.db");
        parent
            .fork(
                &old_path,
                &ForkOptions {
                    label: Some("from-t1".to_string()),
                    at: Some(TxRef::Tag("t1".to_string())),
                    ..ForkOptions::default()
                },
            )
            .unwrap();
        let old = Db::open(&old_path, OpenOptions::default()).unwrap();
        put(&old, "d", "k", Value::Int(4));

        let new_path = d.path().join("new.db");
        let rep = parent
            .rebase(&old, &new_path, &RebaseOptions::default())
            .unwrap();
        assert!(rep.retracted.is_empty(), "{b:?}: {:?}", rep.retracted);
        assert_eq!(rep.inserted.len(), 1, "{b:?}");

        let new_db = Db::open(&new_path, OpenOptions::default()).unwrap();
        assert_eq!(live_values_of(&new_db, "a", "k").len(), 1, "{b:?}");
        assert_eq!(live_values_of(&new_db, "b", "k").len(), 1, "{b:?}");
        assert_eq!(live_values_of(&new_db, "c", "k").len(), 1, "{b:?}");
        assert_eq!(live_values_of(&new_db, "d", "k").len(), 1, "{b:?}");
    }
}

// =========================================================================
// Conflicts in the branch & unique clashes
// =========================================================================

// @tg: verifies:: [[openspec:memory-rebase#Conflicts land in the branch#Concurrent value kept in the branch]] {level: integration}
// @tg: verifies:: [[openspec:memory-rebase#Conflicts land in the branch#Resolved in the branch]] {level: integration}
#[test]
fn conflicts_land_in_branch_and_can_be_resolved_there() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        declare_one(&parent, "age");
        put(&parent, "alice", "age", Value::Int(30));

        let (_info, old) = forked(&parent, d.path(), "old.db", Some("age"));
        put(&old, "alice", "age", Value::Int(31));
        let parent_32 = put(&parent, "alice", "age", Value::Int(32));

        let new_path = d.path().join("new.db");
        let rep = parent
            .rebase(&old, &new_path, &RebaseOptions::default())
            .unwrap();
        assert_eq!(rep.conflicts.len(), 1, "{b:?}");
        // Parent is unchanged (still only 32 live).
        assert_eq!(live_values_of(&parent, "alice", "age").len(), 1, "{b:?}");

        // New fork has both 31 and 32 live, and View::conflicts reports them.
        let new_db = Db::open(&new_path, OpenOptions::default()).unwrap();
        assert_eq!(live_values_of(&new_db, "alice", "age").len(), 2, "{b:?}");
        assert_eq!(
            new_db
                .now()
                .conflicts(&ConflictQuery::default())
                .unwrap()
                .len(),
            1,
            "{b:?}"
        );

        // Agent resolves by asserting 31 again (or retracting 32) in the new fork.
        new_db
            .transact(TxOptions::default(), |tx| {
                tx.retract(parent_32)?;
                Ok(())
            })
            .unwrap();
        assert!(
            new_db
                .now()
                .conflicts(&ConflictQuery::default())
                .unwrap()
                .is_empty(),
            "{b:?}"
        );
        // Merge-back preview lists retraction of parent's 32 for review.
        let prev = parent
            .preview_merge_back(&new_db, &MergeBackOptions::default())
            .unwrap();
        assert!(!prev.clean, "{b:?}");
        assert!(
            prev.retracted.iter().any(|r| r.eid == parent_32),
            "{b:?}: {:?}",
            prev.retracted
        );
    }
}

#[test]
fn unique_clash_aborts_rebase_and_cleans_up_file() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        declare_unique(&parent, "email");
        let (_info, old) = forked(&parent, d.path(), "old.db", Some("u"));
        put(&parent, "alice", "email", Value::str("a@x.org"));
        put(&old, "bob", "email", Value::str("a@x.org"));

        let before = parent.last_t().unwrap();
        let new_path = d.path().join("new.db");
        let err = parent
            .rebase(&old, &new_path, &RebaseOptions::default())
            .unwrap_err();
        assert!(
            matches!(err, Error::MergeConflictUnresolved { .. }),
            "{b:?}: {err:?}"
        );
        assert!(!new_path.exists(), "new file cleaned up on failure");
        assert_eq!(parent.last_t().unwrap(), before, "parent untouched");
    }
}

// =========================================================================
// New ids mapped, composed across multiple rebases & inherited ids unchanged
// =========================================================================

// @tg: verifies:: [[openspec:memory-rebase#New ids are mapped and resolvable#Old citation still found]] {level: integration}
// @tg: verifies:: [[openspec:memory-rebase#New ids are mapped and resolvable#Citation survives two rebases]] {level: integration}
#[test]
fn citations_survive_one_and_two_rebases_and_merge_back() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (info1, f1) = forked(&parent, d.path(), "f1.db", Some("chain"));
        let e1 = put(&f1, "alice", "note", Value::str("hello"));
        let iri1 = codec::skolem_iri(ObjectId::from(e1)).unwrap();

        put(&parent, "p", "step", Value::Int(1));
        let p2 = d.path().join("f2.db");
        let rep1 = parent.rebase(&f1, &p2, &RebaseOptions::default()).unwrap();
        let f2 = Db::open(&p2, OpenOptions::default()).unwrap();

        // After 1st rebase: resolve_rebased finds the statement with same content.
        let r1 = f2
            .now()
            .resolve_rebased(&info1.uuid, &iri1)
            .unwrap()
            .unwrap();
        let row1 = stmt_of(&f2, Eid::from_oid(r1).unwrap()).unwrap();
        assert_eq!(
            f2.now().decode(row1.o).unwrap(),
            Value::str("hello"),
            "{b:?}"
        );

        // 2nd rebase
        put(&parent, "p", "step", Value::Int(2));
        let p3 = d.path().join("f3.db");
        parent.rebase(&f2, &p3, &RebaseOptions::default()).unwrap();
        let f3 = Db::open(&p3, OpenOptions::default()).unwrap();

        // After 2nd rebase: first fork's UUID STILL resolves in f3!
        let r2 = f3
            .now()
            .resolve_rebased(&info1.uuid, &iri1)
            .unwrap()
            .unwrap();
        let row2 = stmt_of(&f3, Eid::from_oid(r2).unwrap()).unwrap();
        assert_eq!(
            f3.now().decode(row2.o).unwrap(),
            Value::str("hello"),
            "{b:?}"
        );

        // And after merge-back of f3 into parent, parent's resolve_merged resolves info1 AND rep1.new_fork!
        parent
            .merge_back(&f3, &MergeBackOptions::default())
            .unwrap();
        let rm = parent
            .now()
            .resolve_merged(&info1.uuid, &iri1)
            .unwrap()
            .unwrap();
        let row_p = stmt_of(&parent, Eid::from_oid(rm).unwrap()).unwrap();
        assert_eq!(
            parent.now().decode(row_p.o).unwrap(),
            Value::str("hello"),
            "{b:?}"
        );
        let _ = rep1;
    }
}

// @tg: verifies:: [[openspec:memory-rebase#New ids are mapped and resolvable#Inherited ids unchanged]] {level: integration}
#[test]
fn inherited_ids_stay_unchanged_after_rebase() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let inh = put(&parent, "alice", "role", Value::str("eng"));
        let (_info, old) = forked(&parent, d.path(), "old.db", Some("inh"));
        old.transact(TxOptions::default(), |tx| {
            tx.assert(inh, v("note"), Value::str("checked"), Valid::ALWAYS)?;
            Ok(())
        })
        .unwrap();
        put(&parent, "bob", "role", Value::str("pm"));

        let new_path = d.path().join("new.db");
        let rep = parent
            .rebase(&old, &new_path, &RebaseOptions::default())
            .unwrap();
        let note_eid = rep.inserted[0].parent_eid;
        let new_db = Db::open(&new_path, OpenOptions::default()).unwrap();
        let row = stmt_of(&new_db, note_eid).unwrap();
        assert_eq!(row.s, ObjectId::from(inh), "{b:?}");
    }
}

// =========================================================================
// Lineage, ForkRebased, undo rebase, ForkHasForks & stranded
// =========================================================================

// @tg: verifies:: [[openspec:memory-rebase#Lineage records the rebase#Old fork cannot be merged twice]] {level: integration}
// @tg: verifies:: [[openspec:memory-rebase#Lineage records the rebase#Undo a rebase]] {level: integration}
#[test]
fn old_fork_cannot_merge_twice_and_discarding_new_restores_old() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (info, old) = forked(&parent, d.path(), "old.db", Some("plan-a"));
        put(&old, "alice", "likes", v("tea"));
        // Pending request on old fork should be cleared by rebase.
        parent.request_merge_back(&old, Some("wip")).unwrap();
        assert_eq!(parent.merge_requests().unwrap().len(), 1, "{b:?}");

        let new_path = d.path().join("new.db");
        let rep = parent
            .rebase(&old, &new_path, &RebaseOptions::default())
            .unwrap();
        assert!(parent.merge_requests().unwrap().is_empty(), "{b:?}");

        // Old fork is listed as `rebased` and refused by merge_back.
        let before = parent.last_t().unwrap();
        let err = parent
            .merge_back(&old, &MergeBackOptions::default())
            .unwrap_err();
        assert!(matches!(err, Error::ForkRebased { .. }), "{b:?}: {err:?}");
        assert_eq!(parent.last_t().unwrap(), before);

        // Discarding the new fork restores old fork to `active` and lets it merge back!
        parent
            .discard_fork(&rep.new_fork, &DiscardOptions::default())
            .unwrap();
        let old_entry = parent
            .forks()
            .unwrap()
            .into_iter()
            .find(|f| f.uuid == info.uuid)
            .unwrap();
        assert_eq!(old_entry.state, ForkState::Active, "{b:?}");

        let merged = parent
            .merge_back(&old, &MergeBackOptions::default())
            .unwrap();
        assert!(merged.applied, "{b:?}");
        assert_eq!(live_values_of(&parent, "alice", "likes").len(), 1, "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-rebase#Rebase strands nothing silently#Grandchild in the way]] {level: integration}
#[test]
fn rebase_refuses_fork_with_active_grandchild() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (_info, old) = forked(&parent, d.path(), "old.db", Some("parent-f"));
        let (_ginfo, _grand) = forked(&old, d.path(), "grand.db", Some("grand-f"));

        let new_path = d.path().join("new.db");
        let before = parent.last_t().unwrap();
        let err = parent
            .rebase(&old, &new_path, &RebaseOptions::default())
            .unwrap_err();
        match err {
            Error::ForkHasForks { children, .. } => {
                assert!(
                    children.iter().any(|c| c == "grand-f"),
                    "{b:?}: {children:?}"
                );
            }
            other => panic!("expected ForkHasForks, got {other:?}"),
        }
        assert!(!new_path.exists());
        assert_eq!(parent.last_t().unwrap(), before);
    }
}

// @tg: verifies:: [[openspec:memory-rebase#Rebase strands nothing silently#Late write to the old fork]] {level: integration}
#[test]
fn late_write_to_rebased_fork_is_reported_stranded() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (_info, old) = forked(&parent, d.path(), "old.db", Some("str"));
        put(&old, "a", "k", Value::Int(1));

        let new_path = d.path().join("new.db");
        parent
            .rebase(&old, &new_path, &RebaseOptions::default())
            .unwrap();
        assert_eq!(parent.fork_status(&old).unwrap().stranded, 0, "{b:?}");

        // Late write to the old fork after rebase
        put(&old, "a", "late", Value::Int(2));
        assert_eq!(parent.fork_status(&old).unwrap().stranded, 1, "{b:?}");
    }
}

// =========================================================================
// Provenance across rebase & preview
// =========================================================================

// @tg: verifies:: [[openspec:memory-rebase#Provenance survives rebase#Author after rebase and merge-back]] {level: integration}
#[test]
fn provenance_names_original_author_after_rebase_and_merge_back() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (info, old) = forked(&parent, d.path(), "old.db", Some("prov"));
        let tx_rep = old
            .transact(TxOptions::default(), |tx| {
                tx.meta(Value::iri(vocab::SYS_AUTHOR), v("agent7"))?;
                tx.assert(v("alice"), v("skill"), Value::str("rust"), Valid::ALWAYS)?;
                Ok(())
            })
            .unwrap();
        let orig_t = tx_rep.t;

        put(&parent, "other", "k", Value::Int(1));
        let new_path = d.path().join("new.db");
        parent
            .rebase(&old, &new_path, &RebaseOptions::default())
            .unwrap();
        let new_db = Db::open(&new_path, OpenOptions::default()).unwrap();

        let merged = parent
            .merge_back(&new_db, &MergeBackOptions::default())
            .unwrap();
        let parent_eid = merged.inserted[0].parent_eid;
        let srcs = parent.now().merge_source(parent_eid).unwrap();
        assert_eq!(srcs.len(), 1, "{b:?}");
        assert_eq!(srcs[0].fork, info.uuid, "{b:?}");
        assert_eq!(srcs[0].child_t, orig_t.t() as i64, "{b:?}");

        // And SPARQL `tm:mergedFrom` finds `v:agent7`!
        #[cfg(feature = "sparql")]
        {
            let res = parent
                .now()
                .sparql(
                    "SELECT ?a WHERE { \
                        ?r rdf:reifies <<( v:alice v:skill \"rust\" )>> . \
                        ?r tm:mergedFrom ?t . \
                        ?t sys:author ?a \
                    }",
                )
                .unwrap();
            let SparqlResult::Solutions(sol) = res else {
                panic!("expected Solutions");
            };
            assert_eq!(sol.rows.len(), 1, "{b:?}");
            assert_eq!(sol.rows[0][0], Some(v("agent7")), "{b:?}");
        }
    }
}

// @tg: verifies:: [[openspec:memory-rebase#Rebase preview writes nothing#Preview leaves no trace]] {level: integration}
#[test]
fn preview_rebase_leaves_no_file_or_lineage() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (_info, old) = forked(&parent, d.path(), "old.db", Some("prev"));
        put(&old, "alice", "likes", v("tea"));
        put(&parent, "bob", "likes", v("coffee"));

        let before_t = parent.last_t().unwrap();
        let before_forks = parent.forks().unwrap();
        let files_before = std::fs::read_dir(d.path()).unwrap().count();

        let rep = parent
            .preview_rebase(&old, &RebaseOptions::default())
            .unwrap();
        assert!(!rep.applied, "{b:?}");
        assert_eq!(rep.inserted.len(), 1, "{b:?}");
        assert_eq!(parent.last_t().unwrap(), before_t, "{b:?}");
        assert_eq!(parent.forks().unwrap(), before_forks, "{b:?}");
        assert_eq!(
            std::fs::read_dir(d.path()).unwrap().count(),
            files_before,
            "no temporary file left behind"
        );
    }
}

// =========================================================================
// Property tests (Tasks 4.2 - 4.5)
// =========================================================================

proptest! {
    #![proptest_config(ProptestConfig { cases: 12, ..ProptestConfig::default() })]

    // Task 4.2: Without conflicts, rebase then merge-back gives the parent the same live content
    // as a direct merge-back.
    #[test]
    fn prop_rebase_then_merge_equals_direct_merge(
        parent_ops in prop::collection::vec((0u8..3, 0u8..3, 0u8..5), 1..5),
        child_ops in prop::collection::vec((3u8..6, 0u8..3, 0u8..5), 1..5),
    ) {
        let (d, p1) = tmp("p1.db");
        let p_direct = make(&p1, Backend::Sqlite);
        let p_rebase = make(&d.path().join("p2.db"), Backend::Sqlite);
        put(&p_direct, "s0", "p0", Value::Int(0));
        put(&p_rebase, "s0", "p0", Value::Int(0));

        let (_, c1) = forked(&p_direct, d.path(), "c1.db", Some("c"));
        let (_, c2) = forked(&p_rebase, d.path(), "c2.db", Some("c"));

        for (s, p, o) in &parent_ops {
            put(&p_direct, &format!("s{s}"), &format!("p{p}"), Value::Int(i64::from(*o)));
            put(&p_rebase, &format!("s{s}"), &format!("p{p}"), Value::Int(i64::from(*o)));
        }
        for (s, p, o) in &child_ops {
            put(&c1, &format!("s{s}"), &format!("p{p}"), Value::Int(i64::from(*o)));
            put(&c2, &format!("s{s}"), &format!("p{p}"), Value::Int(i64::from(*o)));
        }

        p_direct.merge_back(&c1, &MergeBackOptions::default()).unwrap();
        let rb_path = d.path().join("c2_rb.db");
        p_rebase.rebase(&c2, &rb_path, &RebaseOptions::default()).unwrap();
        let c2_rb = Db::open(&rb_path, OpenOptions::default()).unwrap();
        p_rebase.merge_back(&c2_rb, &MergeBackOptions::default()).unwrap();

        prop_assert_eq!(live_user_content(&p_direct), live_user_content(&p_rebase));
    }

    // Task 4.3: Rebasing twice in a row with no new writes changes no live content in the 2nd fork.
    #[test]
    fn prop_rebase_twice_preserves_live_content(
        child_ops in prop::collection::vec((0u8..3, 0u8..2, 0u8..5), 1..5),
    ) {
        let (d, p) = tmp("p43.db");
        let parent = make(&p, Backend::Sqlite);
        put(&parent, "base", "k", Value::Int(0));
        let (_, f1) = forked(&parent, d.path(), "f1.db", Some("rb2"));
        for (s, p, o) in &child_ops {
            put(&f1, &format!("s{s}"), &format!("p{p}"), Value::Int(i64::from(*o)));
        }
        put(&parent, "p", "k", Value::Int(99));

        let p2 = d.path().join("f2.db");
        parent.rebase(&f1, &p2, &RebaseOptions::default()).unwrap();
        let f2 = Db::open(&p2, OpenOptions::default()).unwrap();
        let content_f2 = live_user_content(&f2);

        let p3 = d.path().join("f3.db");
        parent.rebase(&f2, &p3, &RebaseOptions::default()).unwrap();
        let f3 = Db::open(&p3, OpenOptions::default()).unwrap();
        prop_assert_eq!(live_user_content(&f3), content_f2);
    }

    // Task 4.4: After 1..=3 rebases, every id the first fork created resolves via resolve_rebased
    // and after merge-back via resolve_merged.
    #[test]
    fn prop_citations_resolve_across_n_rebases(
        hops in 1usize..=3,
        vals in prop::collection::vec(0i64..20, 1..4),
    ) {
        let (d, p) = tmp("p44.db");
        let parent = make(&p, Backend::Sqlite);
        let (info0, mut cur) = forked(&parent, d.path(), "f0.db", Some("chain"));
        let mut created: Vec<(String, i64)> = Vec::new();
        for (idx, &val) in vals.iter().enumerate() {
            let e = put(&cur, &format!("s{idx}"), "val", Value::Int(val));
            created.push((codec::skolem_iri(ObjectId::from(e)).unwrap(), val));
        }
        for step in 1..=hops {
            put(&parent, &format!("par{step}"), "tick", Value::Int(step as i64));
            let next_p = d.path().join(format!("f{step}.db"));
            parent.rebase(&cur, &next_p, &RebaseOptions::default()).unwrap();
            cur = Db::open(&next_p, OpenOptions::default()).unwrap();
        }
        for (iri, expected) in &created {
            let id = cur.now().resolve_rebased(&info0.uuid, iri).unwrap();
            prop_assert!(id.is_some(), "missing resolve_rebased for {iri}");
            let row = stmt_of(&cur, Eid::from_oid(id.unwrap()).unwrap()).unwrap();
            prop_assert_eq!(cur.now().decode(row.o).unwrap(), Value::Int(*expected));
        }
        parent.merge_back(&cur, &MergeBackOptions::default()).unwrap();
        for (iri, expected) in &created {
            let id = parent.now().resolve_merged(&info0.uuid, iri).unwrap();
            prop_assert!(id.is_some(), "missing resolve_merged for {iri}");
            let row = stmt_of(&parent, Eid::from_oid(id.unwrap()).unwrap()).unwrap();
            prop_assert_eq!(parent.now().decode(row.o).unwrap(), Value::Int(*expected));
        }
    }

    // Task 4.5: A rebase that kept both values of a sys:one predicate, merged back unresolved
    // with KeepBoth, never retracts the parent's value.
    #[test]
    fn prop_unresolved_rebase_conflict_never_retracts_parent_value(
        parent_val in 1i64..50,
        child_val in 51i64..100,
    ) {
        let (d, p) = tmp("p45.db");
        let parent = make(&p, Backend::Sqlite);
        declare_one(&parent, "age");
        put(&parent, "alice", "age", Value::Int(0));
        let (_, f1) = forked(&parent, d.path(), "f1.db", Some("c"));
        let parent_eid = put(&parent, "alice", "age", Value::Int(parent_val));
        put(&f1, "alice", "age", Value::Int(child_val));

        let p2 = d.path().join("f2.db");
        parent.rebase(&f1, &p2, &RebaseOptions::default()).unwrap();
        let f2 = Db::open(&p2, OpenOptions::default()).unwrap();

        let rep = parent.merge_back(&f2, &MergeBackOptions::default()).unwrap();
        prop_assert!(!rep.conflicts.is_empty());
        // Parent's value MUST still be live!
        let row = stmt_of(&parent, parent_eid).unwrap();
        prop_assert!(row.t_ret.is_none(), "parent value was retracted!");
        let live: Vec<Value> = live_values_of(&parent, "alice", "age")
            .into_iter()
            .map(|(_, v)| v)
            .collect();
        prop_assert!(live.contains(&Value::Int(parent_val)));
        prop_assert!(live.contains(&Value::Int(child_val)));
    }
}
