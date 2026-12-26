//! Merge-back from a fork into its parent (OpenSpec change `add-memory-merge-back`).

use std::path::{Path, PathBuf};
use std::time::Duration;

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

fn put_in_graph(db: &Db, g: &str, s: &str, p: &str, o: Value) -> Eid {
    let mut eid = Eid::new(0);
    db.transact(TxOptions::default(), |tx| {
        let a = tx.assert(v(s), v(p), o, Valid::ALWAYS)?;
        eid = a.eid();
        tx.add_to_graph(a.eid(), v(g), AssertOpts::default())?;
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

fn tag_target(db: &Db, name: &str) -> Option<u64> {
    db.tags()
        .unwrap()
        .into_iter()
        .find(|t| t.name == name)
        .map(|t| t.t.t())
}

/// Live user statements (`v:*` predicates), normalized by decoded `(s, p, o, valid)`.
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
// Net change & snapshot reading
// =========================================================================

// @tg: verifies:: [[openspec:memory-merge-back#Merge-back applies the child's net change#Child work arrives]] {level: integration}
#[test]
fn child_work_arrives() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        put(&parent, "alice", "knows", v("bob"));
        let (_info, child) = forked(&parent, d.path(), "c.db", Some("work"));
        put(&child, "alice", "likes", v("tea"));

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert!(rep.applied, "{b:?}");
        assert_eq!(rep.inserted.len(), 1, "{b:?}");
        let merge_t = rep.merge_t.unwrap();
        let inserted_eid = rep.inserted[0].parent_eid;
        let meta = stmt_of(&parent, inserted_eid).unwrap();
        assert_eq!(meta.t_add.t(), merge_t, "{b:?}");
        assert_eq!(meta.t_ret, None, "{b:?}");
        let likes = live_values_of(&parent, "alice", "likes");
        assert_eq!(likes.len(), 1, "{b:?}");
        assert_eq!(likes[0].1, v("tea"), "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Merge-back applies the child's net change#Child revert merges as nothing]] {level: integration}
#[test]
fn child_revert_merges_as_nothing() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let base_eid = put(&parent, "alice", "likes", v("coffee"));
        let (info, child) = forked(&parent, d.path(), "c.db", Some("rev"));

        child
            .transact(TxOptions::default(), |tx| {
                tx.retract(base_eid)?;
                Ok(())
            })
            .unwrap();
        child
            .transact(TxOptions::default(), |tx| {
                tx.revert_to(&TxRef::Tx(info.fork_t), &RevertOptions::default())?;
                Ok(())
            })
            .unwrap();

        let prev = parent
            .preview_merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert!(prev.inserted.is_empty(), "{b:?}: {:?}", prev.inserted);
        assert!(prev.retracted.is_empty(), "{b:?}: {:?}", prev.retracted);
        assert!(prev.clean, "{b:?}: {:?}", prev.review_reasons);
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Merge-back applies the child's net change#Not this parent's fork]] {level: integration}
#[test]
fn foreign_fork_is_refused_as_unknown_fork() {
    for b in backends() {
        let (d, p1) = tmp("p1.db");
        let parent1 = make(&p1, b);
        let parent2 = make(&d.path().join("p2.db"), b);
        let (_info, child_of_2) = forked(&parent2, d.path(), "c2.db", Some("other"));
        put(&child_of_2, "a", "p", v("b"));

        let before = parent1.last_t().unwrap();
        let err = parent1
            .merge_back(&child_of_2, &MergeBackOptions::default())
            .unwrap_err();
        assert!(matches!(err, Error::UnknownFork { .. }), "{b:?}: {err:?}");
        assert_eq!(parent1.last_t().unwrap(), before);
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Merge-back reads one snapshot of the child#Child keeps writing during the merge]] {level: integration}
#[test]
fn merge_back_reads_through_snapshot_while_child_moves_ahead() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        put(&parent, "a", "p", v("0"));
        let (_info, child) = forked(&parent, d.path(), "c.db", Some("snap"));
        put(&child, "a", "p", v("1"));
        let through_t = child.last_t().unwrap();
        put(&child, "a", "p", v("2"));

        let opts = MergeBackOptions {
            through: Some(through_t),
            ..MergeBackOptions::default()
        };
        let rep = parent.merge_back(&child, &opts).unwrap();
        assert_eq!(rep.through, through_t, "{b:?}");
        assert_eq!(rep.inserted.len(), 1, "{b:?}");
        let vals = live_values_of(&parent, "a", "p");
        assert_eq!(vals.len(), 2, "{b:?}");

        let st = parent.fork_status(&child).unwrap();
        assert_eq!(st.ahead, 1, "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#A fork's own lineage is not merged#A fork's own forks stay its own]] {level: integration}
#[test]
fn childs_own_lineage_is_excluded() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        put(&parent, "a", "p", v("base"));
        let (_info, child) = forked(&parent, d.path(), "child.db", Some("c1"));
        put(&child, "a", "p", v("child-fact"));
        // Child makes its own grandchild fork.
        let _grand = forked(&child, d.path(), "grand.db", Some("g1"));

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert_eq!(rep.inserted.len(), 1, "{b:?}");
        assert!(rep.skipped.lineage >= 1, "{b:?}: {:?}", rep.skipped);
        // Parent's forks list still contains only `c1`, never `g1`.
        let forks = parent.forks().unwrap();
        assert_eq!(forks.len(), 1, "{b:?}");
        assert_eq!(forks[0].label.as_deref(), Some("c1"));
    }
}

// =========================================================================
// Identity mapping, resolution, incremental merge & dedup
// =========================================================================

// @tg: verifies:: [[openspec:memory-merge-back#Inherited ids are kept and new ids are mapped#Layer on an inherited statement]] {level: integration}
#[test]
fn layer_on_inherited_statement_refers_to_parent_eid() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let inherited = put(&parent, "alice", "role", Value::str("engineer"));
        let (_info, child) = forked(&parent, d.path(), "c.db", Some("layer"));
        child
            .transact(TxOptions::default(), |tx| {
                tx.assert(inherited, v("note"), Value::str("checked"), Valid::ALWAYS)?;
                Ok(())
            })
            .unwrap();

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert_eq!(rep.inserted.len(), 1, "{b:?}");
        let note_eid = rep.inserted[0].parent_eid;
        let row = stmt_of(&parent, note_eid).unwrap();
        assert_eq!(row.s, ObjectId::from(inherited), "{b:?}");
        assert_eq!(parent.now().decode(row.o).unwrap(), Value::str("checked"));
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Inherited ids are kept and new ids are mapped#Second merge-back is incremental]] {level: integration}
#[test]
fn second_merge_back_is_incremental_and_retracts_mapped_statement() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (_info, child) = forked(&parent, d.path(), "c.db", Some("inc"));
        let child_eid = put(&child, "alice", "note", Value::str("draft"));

        let r1 = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert_eq!(r1.inserted.len(), 1, "{b:?}");
        let parent_eid = r1.inserted[0].parent_eid;

        // Child retracts the statement it minted before the first merge-back.
        child
            .transact(TxOptions::default(), |tx| {
                tx.retract(child_eid)?;
                Ok(())
            })
            .unwrap();

        let r2 = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert!(r2.inserted.is_empty(), "{b:?}");
        assert_eq!(r2.retracted.len(), 1, "{b:?}");
        assert_eq!(r2.retracted[0].eid, parent_eid, "{b:?}");
        assert!(live_values_of(&parent, "alice", "note").is_empty(), "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Child ids resolve in the parent#Citation from the fork]] {level: integration}
#[test]
fn resolve_merged_maps_child_skolem_iri() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (info, child) = forked(&parent, d.path(), "c.db", Some("cite"));
        let child_eid = put(&child, "alice", "likes", v("matcha"));
        let child_iri = codec::skolem_iri(ObjectId::from(child_eid)).unwrap();

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        let parent_eid = rep.inserted[0].parent_eid;

        let resolved = parent.now().resolve_merged(&info.uuid, &child_iri).unwrap();
        assert_eq!(resolved, Some(ObjectId::from(parent_eid)), "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Child ids resolve in the parent#Citation from before a rebase]] {level: integration}
#[test]
fn resolve_merged_resolves_pre_rebase_citations() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (info_v2, child_v2) = forked(&parent, d.path(), "c2.db", Some("rebased"));
        let v2_eid = put(&child_v2, "alice", "likes", v("sencha"));
        let old_fork_uuid = "11111111-1111-4111-8111-111111111111";
        let old_child_eid = Eid::new(777);
        let old_iri = codec::skolem_iri(ObjectId::from(old_child_eid)).unwrap();

        // Record a rebase_map row in child_v2 as rebase does, mapping old_child_eid -> v2_eid.
        child_v2
            .transact(TxOptions::default(), |tx| {
                tx.put_rebase_map(&tm_core::lineage::RebaseMapRow {
                    fork: old_fork_uuid.to_string(),
                    kind: tm_core::lineage::MapKind::Stmt,
                    old_id: ObjectId::from(old_child_eid).raw(),
                    new_id: ObjectId::from(v2_eid).raw(),
                })
            })
            .unwrap();

        let rep = parent
            .merge_back(&child_v2, &MergeBackOptions::default())
            .unwrap();
        let parent_eid = rep.inserted[0].parent_eid;

        // Resolving via the new fork works, AND resolving via the pre-rebase fork UUID works.
        assert_eq!(
            parent
                .now()
                .resolve_merged(
                    &info_v2.uuid,
                    &codec::skolem_iri(ObjectId::from(v2_eid)).unwrap(),
                )
                .unwrap(),
            Some(ObjectId::from(parent_eid)),
            "{b:?}"
        );
        assert_eq!(
            parent
                .now()
                .resolve_merged(old_fork_uuid, &old_iri)
                .unwrap(),
            Some(ObjectId::from(parent_eid)),
            "{b:?}"
        );
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Content the parent already holds is not duplicated#Two agents find the same fact]] {level: integration}
#[test]
fn two_forks_asserting_same_fact_dedup_and_share_provenance() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (info_a, fork_a) = forked(&parent, d.path(), "a.db", Some("a"));
        let (info_b, fork_b) = forked(&parent, d.path(), "b.db", Some("b"));
        put(&fork_a, "alice", "worksAt", v("acme"));
        put(&fork_b, "alice", "worksAt", v("acme"));

        let ra = parent
            .merge_back(&fork_a, &MergeBackOptions::default())
            .unwrap();
        assert_eq!(ra.inserted.len(), 1, "{b:?}");
        let eid = ra.inserted[0].parent_eid;

        let rb = parent
            .merge_back(&fork_b, &MergeBackOptions::default())
            .unwrap();
        assert!(rb.inserted.is_empty(), "{b:?}");
        assert_eq!(rb.existing.len(), 1, "{b:?}");
        assert_eq!(rb.existing[0].parent_eid, eid, "{b:?}");

        assert_eq!(
            live_values_of(&parent, "alice", "worksAt").len(),
            1,
            "{b:?}"
        );
        let sources = parent.now().merge_source(eid).unwrap();
        let mut forks: Vec<String> = sources.into_iter().map(|r| r.fork).collect();
        forks.sort();
        let mut expected = vec![info_a.uuid, info_b.uuid];
        expected.sort();
        assert_eq!(forks, expected, "{b:?}");
    }
}

// =========================================================================
// Cardinality, conflict resolution & divergent corrections
// =========================================================================

// @tg: verifies:: [[openspec:memory-merge-back#Merge-back never replaces a parent value by cardinality#Both changed the same value]] {level: integration}
#[test]
fn keep_both_leaves_both_sys_one_values_live_and_reports_conflict() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        declare_one(&parent, "age");
        put(&parent, "alice", "age", Value::Int(30));

        let (_info, child) = forked(&parent, d.path(), "c.db", Some("age-c"));
        put(&parent, "alice", "age", Value::Int(32));
        put(&child, "alice", "age", Value::Int(31));

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert_eq!(rep.conflicts.len(), 1, "{b:?}: {:?}", rep.conflicts);
        assert_eq!(rep.conflicts[0].kind, MergeConflictKind::CardinalityOne);
        assert!(!rep.conflicts[0].resolved);
        let mut vals: Vec<i64> = live_values_of(&parent, "alice", "age")
            .into_iter()
            .map(|(_, v)| match v {
                Value::Int(n) => n,
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        vals.sort();
        assert_eq!(vals, vec![31, 32], "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Merge-back never replaces a parent value by cardinality#Unresolved rebase conflict is not a silent win]] {level: integration}
#[test]
fn unresolved_rebase_conflict_is_not_a_silent_win() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        declare_one(&parent, "age");
        put(&parent, "alice", "age", Value::Int(32));

        // Simulate a rebased fork inheriting 32 from the parent and also holding its own 31
        // inserted without cardinality replacement (as rebase does under KeepBoth).
        let (_info, child) = forked(&parent, d.path(), "rebased.db", Some("rebased"));
        child
            .transact(TxOptions::default(), |tx| {
                tx.insert_merged(
                    v("alice"),
                    v("age"),
                    Value::Int(31),
                    Valid::ALWAYS,
                    false,
                    false,
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(live_values_of(&child, "alice", "age").len(), 2, "{b:?}");

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert_eq!(rep.conflicts.len(), 1, "{b:?}: {:?}", rep.conflicts);
        let mut vals: Vec<i64> = live_values_of(&parent, "alice", "age")
            .into_iter()
            .map(|(_, v)| match v {
                Value::Int(n) => n,
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        vals.sort();
        assert_eq!(vals, vec![31, 32], "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Merge-back never replaces a parent value by cardinality#Sibling forks in either order]] {level: integration}
#[test]
fn sibling_forks_commute_under_keep_both() {
    for b in backends() {
        let (d, p1) = tmp("p1.db");
        let p_ab = make(&p1, b);
        declare_one(&p_ab, "age");
        put(&p_ab, "alice", "age", Value::Int(30));

        let p_ba = make(&d.path().join("p2.db"), b);
        declare_one(&p_ba, "age");
        put(&p_ba, "alice", "age", Value::Int(30));

        let (_, a1) = forked(&p_ab, d.path(), "a1.db", Some("a"));
        let (_, b1) = forked(&p_ab, d.path(), "b1.db", Some("b"));
        put(&a1, "alice", "age", Value::Int(31));
        put(&a1, "bob", "note", Value::str("from-a"));
        put(&b1, "alice", "age", Value::Int(32));
        put(&b1, "carol", "note", Value::str("from-b"));

        let (_, a2) = forked(&p_ba, d.path(), "a2.db", Some("a"));
        let (_, b2) = forked(&p_ba, d.path(), "b2.db", Some("b"));
        put(&a2, "alice", "age", Value::Int(31));
        put(&a2, "bob", "note", Value::str("from-a"));
        put(&b2, "alice", "age", Value::Int(32));
        put(&b2, "carol", "note", Value::str("from-b"));

        p_ab.merge_back(&a1, &MergeBackOptions::default()).unwrap();
        p_ab.merge_back(&b1, &MergeBackOptions::default()).unwrap();

        p_ba.merge_back(&b2, &MergeBackOptions::default()).unwrap();
        p_ba.merge_back(&a2, &MergeBackOptions::default()).unwrap();

        assert_eq!(live_user_content(&p_ab), live_user_content(&p_ba), "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#A preference resolves conflicts explicitly#Prefer the child]] {level: integration}
#[test]
fn prefer_child_and_prefer_parent_resolve_conflicts() {
    for b in backends() {
        // PreferChild
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        declare_one(&parent, "age");
        put(&parent, "alice", "age", Value::Int(30));
        let (_, child) = forked(&parent, d.path(), "c.db", Some("c"));
        let parent_32 = put(&parent, "alice", "age", Value::Int(32));
        put(&child, "alice", "age", Value::Int(31));

        let rep = parent
            .merge_back(
                &child,
                &MergeBackOptions {
                    on_conflict: OnConflict::PreferChild,
                    ..MergeBackOptions::default()
                },
            )
            .unwrap();
        assert_eq!(rep.conflicts.len(), 1, "{b:?}");
        assert!(rep.conflicts[0].resolved);
        let live = live_values_of(&parent, "alice", "age");
        assert_eq!(live.len(), 1, "{b:?}");
        assert_eq!(live[0].1, Value::Int(31));
        let old = stmt_of(&parent, parent_32).unwrap();
        assert_eq!(old.ret_kind, Some(RetKind::Cardinality), "{b:?}");

        // PreferParent
        let parent2 = make(&d.path().join("parent2.db"), b);
        declare_one(&parent2, "age");
        put(&parent2, "alice", "age", Value::Int(30));
        let (_, child2) = forked(&parent2, d.path(), "c2.db", Some("c2"));
        put(&parent2, "alice", "age", Value::Int(32));
        put(&child2, "alice", "age", Value::Int(31));

        let rep2 = parent2
            .merge_back(
                &child2,
                &MergeBackOptions {
                    on_conflict: OnConflict::PreferParent,
                    ..MergeBackOptions::default()
                },
            )
            .unwrap();
        assert_eq!(rep2.conflicts.len(), 1, "{b:?}");
        assert!(rep2.conflicts[0].resolved);
        let live2 = live_values_of(&parent2, "alice", "age");
        assert_eq!(live2.len(), 1, "{b:?}");
        assert_eq!(live2[0].1, Value::Int(32));
        // Child's value is still in history with RetKind::Cardinality.
        let child_mapped = rep2.inserted[0].parent_eid;
        let hist = stmt_of(&parent2, child_mapped).unwrap();
        assert_eq!(hist.ret_kind, Some(RetKind::Cardinality), "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#A preference resolves conflicts explicitly#Unique clash names its statements]] {level: integration}
#[test]
fn unique_clash_fails_under_keep_both_and_names_statements() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        declare_unique(&parent, "email");
        let (_, child) = forked(&parent, d.path(), "c.db", Some("uniq"));
        let alice_eid = put(&parent, "alice", "email", Value::str("a@example.com"));
        let bob_eid = put(&child, "bob", "email", Value::str("a@example.com"));

        let before = parent.last_t().unwrap();
        let err = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap_err();
        match err {
            Error::MergeConflictUnresolved {
                parent_eid,
                child_eid,
                ..
            } => {
                assert_eq!(parent_eid, alice_eid, "{b:?}");
                assert_eq!(child_eid, bob_eid, "{b:?}");
            }
            other => panic!("expected MergeConflictUnresolved, got {other:?}"),
        }
        assert_eq!(parent.last_t().unwrap(), before, "nothing written");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Corrections on both sides are reported#Two corrections of one fact]] {level: integration}
#[test]
fn divergent_corrections_on_both_sides_are_reported() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let orig = put(&parent, "alice", "name", Value::str("Alcie"));
        let (_, child) = forked(&parent, d.path(), "c.db", Some("fix"));

        parent
            .transact(TxOptions::default(), |tx| {
                tx.supersede(orig, Patch::object(Value::str("Alicia")))?;
                Ok(())
            })
            .unwrap();
        child
            .transact(TxOptions::default(), |tx| {
                tx.supersede(orig, Patch::object(Value::str("Alice")))?;
                Ok(())
            })
            .unwrap();

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert!(
            rep.conflicts
                .iter()
                .any(|c| c.kind == MergeConflictKind::DivergentCorrection
                    && c.inherited_eid == Some(orig)),
            "{b:?}: {:?}",
            rep.conflicts
        );
        let mut names: Vec<String> = live_values_of(&parent, "alice", "name")
            .into_iter()
            .map(|(_, v)| match v {
                Value::Str(lex) => lex,
                other => panic!("{other:?}"),
            })
            .collect();
        names.sort();
        assert_eq!(names, vec!["Alice", "Alicia"], "{b:?}");
    }
}

// =========================================================================
// Late arrivals, supersede links, lost layers & derivations
// =========================================================================

// @tg: verifies:: [[openspec:memory-merge-back#Late arrivals are kept but not live#Note on a fact the parent dropped]] {level: integration}
#[test]
fn late_arrival_on_parent_retracted_statement_is_cascaded() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let fact = put(&parent, "alice", "status", Value::str("pending"));
        let (_, child) = forked(&parent, d.path(), "c.db", Some("note"));

        parent
            .transact(TxOptions::default(), |tx| {
                tx.retract(fact)?;
                Ok(())
            })
            .unwrap();
        child
            .transact(TxOptions::default(), |tx| {
                tx.assert(fact, v("note"), Value::str("verified"), Valid::ALWAYS)?;
                Ok(())
            })
            .unwrap();

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert_eq!(rep.late_arrivals.len(), 1, "{b:?}");
        let note_eid = rep.late_arrivals[0].parent_eid;
        assert!(
            rep.cascaded.contains(&note_eid),
            "{b:?}: {:?}",
            rep.cascaded
        );
        let row = stmt_of(&parent, note_eid).unwrap();
        assert_eq!(row.ret_kind, Some(RetKind::Cascade), "{b:?}");
        assert!(row.t_ret.is_some());
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Late arrivals are kept but not live#Supersede link survives]] {level: integration}
#[test]
fn supersede_link_to_retracted_inherited_statement_survives_live() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let orig = put(&parent, "alice", "city", Value::str("Paris"));
        let (_, child) = forked(&parent, d.path(), "c.db", Some("move"));

        child
            .transact(TxOptions::default(), |tx| {
                tx.supersede(orig, Patch::object(Value::str("Lyon")))?;
                Ok(())
            })
            .unwrap();

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert!(
            rep.late_arrivals.is_empty(),
            "{b:?}: {:?}",
            rep.late_arrivals
        );
        let live = live_values_of(&parent, "alice", "city");
        assert_eq!(live.len(), 1, "{b:?}");
        assert_eq!(live[0].1, Value::str("Lyon"));
        let new_eid = live[0].0;

        // `sys:supersedes` link from `new_eid` to retracted `orig` is LIVE.
        let view = parent.now();
        let sup_pred = view
            .encode(&Value::iri(vocab::SYS_SUPERSEDES))
            .unwrap()
            .unwrap();
        let links = view
            .triples(Some(ObjectId::from(new_eid)), Some(sup_pred), None)
            .unwrap();
        assert_eq!(links.len(), 1, "{b:?}");
        assert_eq!(links[0].o, ObjectId::from(orig), "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Parent layers lost to a child retraction are reported#Confirmation on a fact the child corrected]] {level: integration}
#[test]
fn parent_layers_lost_to_child_retraction_are_reported() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let fact = put(&parent, "alice", "role", Value::str("intern"));
        let (_, child) = forked(&parent, d.path(), "c.db", Some("promote"));

        let mut conf_eid = Eid::new(0);
        parent
            .transact(TxOptions::default(), |tx| {
                conf_eid = tx
                    .assert(
                        fact,
                        v("confidence"),
                        Value::literal("0.9", Some(vocab::XSD_DOUBLE), None),
                        Valid::ALWAYS,
                    )?
                    .eid();
                Ok(())
            })
            .unwrap();
        child
            .transact(TxOptions::default(), |tx| {
                tx.supersede(fact, Patch::object(Value::str("staff")))?;
                Ok(())
            })
            .unwrap();

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert!(
            rep.layers_lost.contains(&conf_eid),
            "{b:?}: {:?}",
            rep.layers_lost
        );
        let row = stmt_of(&parent, conf_eid).unwrap();
        assert_eq!(row.ret_kind, Some(RetKind::Cascade), "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Derivations are reused#Same conclusion on both sides]] {level: integration}
#[test]
fn derivations_with_same_supports_are_reused() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let s1 = put(&parent, "alice", "score", Value::Int(95));
        let (_, child) = forked(&parent, d.path(), "c.db", Some("derive"));

        let mut parent_der = Eid::new(0);
        parent
            .transact(TxOptions::default(), |tx| {
                parent_der = tx
                    .derive(
                        v("alice"),
                        v("risk"),
                        Value::str("high"),
                        Valid::ALWAYS,
                        &[s1],
                    )?
                    .eid();
                Ok(())
            })
            .unwrap();
        child
            .transact(TxOptions::default(), |tx| {
                tx.derive(
                    v("alice"),
                    v("risk"),
                    Value::str("high"),
                    Valid::ALWAYS,
                    &[s1],
                )?;
                Ok(())
            })
            .unwrap();

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert!(rep.inserted.is_empty(), "{b:?}: {:?}", rep.inserted);
        assert!(
            rep.existing.iter().any(|m| m.parent_eid == parent_der),
            "{b:?}: {:?}",
            rep.existing
        );
        assert_eq!(live_values_of(&parent, "alice", "risk").len(), 1, "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Derivations are reused#Derivations left to the parent]] {level: integration}
#[test]
fn derived_skip_leaves_derivations_out() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (_, child) = forked(&parent, d.path(), "c.db", Some("skip-d"));

        child
            .transact(TxOptions::default(), |tx| {
                let fact = tx
                    .assert(v("alice"), v("flag"), Value::Bool(true), Valid::ALWAYS)?
                    .eid();
                tx.derive(
                    v("alice"),
                    v("risk"),
                    Value::str("high"),
                    Valid::ALWAYS,
                    &[fact],
                )?;
                Ok(())
            })
            .unwrap();

        let rep = parent
            .merge_back(
                &child,
                &MergeBackOptions {
                    derived: DerivedMode::Skip,
                    ..MergeBackOptions::default()
                },
            )
            .unwrap();
        assert_eq!(rep.inserted.len(), 1, "{b:?}");
        assert_eq!(rep.skipped.derivations, 1, "{b:?}");
        assert_eq!(live_values_of(&parent, "alice", "flag").len(), 1, "{b:?}");
        assert!(live_values_of(&parent, "alice", "risk").is_empty(), "{b:?}");
    }
}

// =========================================================================
// Bookkeeping, provenance, queryable tm:mergedFrom & reserved namespace
// =========================================================================

// @tg: verifies:: [[openspec:memory-merge-back#Bookkeeping stays and provenance is recorded#Where did this come from]] {level: integration}
#[test]
fn merge_source_records_fork_child_tx_and_instant() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (info, child) = forked(&parent, d.path(), "c.db", Some("prov"));
        let tx_rep = child
            .transact(TxOptions::default(), |tx| {
                tx.meta(Value::iri(vocab::SYS_AUTHOR), v("agent7"))?;
                tx.assert(v("alice"), v("likes"), v("oolong"), Valid::ALWAYS)?;
                Ok(())
            })
            .unwrap();
        let child_t = tx_rep.t;

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        let parent_eid = rep.inserted[0].parent_eid;
        let srcs = parent.now().merge_source(parent_eid).unwrap();
        assert_eq!(srcs.len(), 1, "{b:?}");
        assert_eq!(srcs[0].fork, info.uuid);
        assert_eq!(srcs[0].child_t, child_t.t() as i64);
        assert!(srcs[0].child_instant > 0);
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Bookkeeping stays and provenance is recorded#Tags stay in the child]] {level: integration}
#[test]
fn tags_stay_in_child_and_are_counted_skipped() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        put(&parent, "a", "p", Value::str("1"));
        parent
            .transact(TxOptions::default(), |tx| {
                tx.tag("baseline", &TxRef::Now)?;
                Ok(())
            })
            .unwrap();
        let parent_baseline = tag_target(&parent, "baseline").unwrap();

        let (_, child) = forked(&parent, d.path(), "c.db", Some("tags"));
        put(&child, "a", "q", Value::str("2"));
        child
            .transact(TxOptions::default(), |tx| {
                tx.untag("baseline")?;
                tx.tag("baseline", &TxRef::Now)?;
                Ok(())
            })
            .unwrap();

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert!(rep.skipped.tags >= 1, "{b:?}: {:?}", rep.skipped);
        assert_eq!(tag_target(&parent, "baseline"), Some(parent_baseline));
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Bookkeeping stays and provenance is recorded#Provenance survives a correction]] {level: integration}
#[test]
fn provenance_survives_supersede_in_parent() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (info, child) = forked(&parent, d.path(), "c.db", Some("corr"));
        put(&child, "alice", "city", Value::str("Berln"));

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        let merged_eid = rep.inserted[0].parent_eid;

        let mut fixed_eid = Eid::new(0);
        parent
            .transact(TxOptions::default(), |tx| {
                fixed_eid = tx.supersede(merged_eid, Patch::object(Value::str("Berlin")))?;
                Ok(())
            })
            .unwrap();

        let srcs = parent.now().merge_source(fixed_eid).unwrap();
        assert_eq!(srcs.len(), 1, "{b:?}");
        assert_eq!(srcs[0].fork, info.uuid);
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Provenance is queryable#Which agent learned this]] {level: integration}
#[test]
fn provenance_is_queryable_via_sparql_and_cypher() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (_info, child) = forked(&parent, d.path(), "c.db", Some("q"));
        child
            .transact(TxOptions::default(), |tx| {
                tx.meta(Value::iri(vocab::SYS_AUTHOR), v("agent7"))?;
                tx.meta(v("session"), Value::str("s-12"))?;
                tx.assert(v("alice"), v("skill"), Value::str("rust"), Valid::ALWAYS)?;
                tx.assert(v("alice"), v("knows"), v("bob"), Valid::ALWAYS)?;
                Ok(())
            })
            .unwrap();

        parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();

        let view = parent.now();
        #[cfg(feature = "sparql")]
        {
            let res = view
                .sparql(
                    "SELECT ?a ?s WHERE { \
                        ?r rdf:reifies <<( v:alice v:skill \"rust\" )>> . \
                        ?r tm:mergedFrom ?t . \
                        ?t sys:author ?a . \
                        ?t v:session ?s \
                    }",
                )
                .unwrap();
            let SparqlResult::Solutions(sol) = res else {
                panic!("expected Solutions");
            };
            assert_eq!(sol.rows.len(), 1, "{b:?}");
            assert_eq!(sol.rows[0][0], Some(v("agent7")), "{b:?}");
            assert_eq!(sol.rows[0][1], Some(Value::str("s-12")), "{b:?}");
        }

        // Also check Cypher `tiramemsu.mergedFrom(r)` on an edge
        #[cfg(feature = "cypher")]
        {
            let cres = view
                .cypher(
                    "MATCH (a)-[r:knows]->(o) \
                     WITH tiramemsu.mergedFrom(r) AS srcs \
                     RETURN size(srcs) AS n",
                    &CypherParams::default(),
                )
                .unwrap();
            assert_eq!(cres.rows.len(), 1, "{b:?}");
            assert_eq!(cres.rows[0][0], CypherValue::Integer(1), "{b:?}");
        }
        let _ = view;
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Provenance is queryable#Evidence names the agent, not the reviewer]] {level: integration}
#[test]
fn conflict_evidence_names_source_agent_not_just_reviewer() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        declare_one(&parent, "age");
        put(&parent, "alice", "age", Value::Int(30));

        let (_info, child) = forked(&parent, d.path(), "c.db", Some("ev"));
        parent
            .transact(TxOptions::default(), |tx| {
                tx.meta(Value::iri(vocab::SYS_AUTHOR), v("parent_author"))?;
                tx.assert(v("alice"), v("age"), Value::Int(32), Valid::ALWAYS)?;
                Ok(())
            })
            .unwrap();
        child
            .transact(TxOptions::default(), |tx| {
                tx.meta(Value::iri(vocab::SYS_AUTHOR), v("agent7"))?;
                tx.assert(v("alice"), v("age"), Value::Int(31), Valid::ALWAYS)?;
                Ok(())
            })
            .unwrap();

        // Reviewer `v:rev1` merges the fork.
        parent
            .transact(TxOptions::default(), |tx| {
                tx.meta(Value::iri(vocab::SYS_AUTHOR), v("rev1"))?;
                tx.merge_back(&parent, &child, &MergeBackOptions::default())?;
                Ok(())
            })
            .unwrap();

        let view = parent.now();
        let conflicts = view.conflicts(&ConflictQuery::default()).unwrap();
        assert_eq!(conflicts.len(), 1, "{b:?}");
        let val_31 = conflicts[0]
            .values
            .iter()
            .find(|cv| view.decode(cv.o).unwrap() == Value::Int(31))
            .expect("value 31 in conflict");
        let authors: Vec<Value> = val_31.statements[0]
            .authors
            .iter()
            .map(|&id| view.decode(id).unwrap())
            .collect();
        assert!(
            authors.contains(&v("agent7")),
            "{b:?}: expected agent7 in {authors:?}"
        );
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Provenance cannot be forged#Forged source transaction]] {level: integration}
#[test]
fn forged_fork_namespace_subject_is_refused() {
    for b in backends() {
        let (_d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let before = parent.last_t().unwrap();
        let err = parent
            .transact(TxOptions::default(), |tx| {
                tx.assert(
                    Value::iri("urn:tiramemsu:fork:x/tx/1"),
                    Value::iri(vocab::SYS_AUTHOR),
                    v("human"),
                    Valid::ALWAYS,
                )?;
                Ok(())
            })
            .unwrap_err();
        assert!(
            matches!(err, Error::ReservedNamespace { .. }),
            "{b:?}: {err:?}"
        );
        assert_eq!(parent.last_t().unwrap(), before);
    }
}

// =========================================================================
// Automatic tag, revert, selective undo & preview undo
// =========================================================================

// @tg: verifies:: [[openspec:memory-merge-back#Merge-back is undoable#Revert a merge-back]] {level: integration}
#[test]
fn revert_to_auto_tag_does_not_reinsert_on_second_merge() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        put(&parent, "a", "p", Value::str("base"));
        let (_info, child) = forked(&parent, d.path(), "c.db", Some("plan-a"));
        put(&child, "a", "q", Value::str("child-work"));

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        let tag = rep.tag.clone().expect("automatic tag");
        assert!(tag.contains("plan-a"), "{tag}");
        assert!(tag.contains(&rep.merge_t.unwrap().to_string()), "{tag}");

        parent
            .transact(TxOptions::default(), |tx| {
                tx.revert_to(&TxRef::Tag(tag.clone()), &RevertOptions::default())?;
                Ok(())
            })
            .unwrap();
        assert!(live_values_of(&parent, "a", "q").is_empty(), "{b:?}");

        // Merging the unchanged child again inserts nothing (cursor already advanced).
        let rep2 = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert!(rep2.inserted.is_empty(), "{b:?}");
        assert!(live_values_of(&parent, "a", "q").is_empty(), "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Merge-back is undoable#Reused label]] {level: integration}
#[test]
fn reused_label_produces_distinct_auto_tags() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (info1, c1) = forked(&parent, d.path(), "c1.db", Some("plan-a"));
        put(&c1, "a", "p", Value::str("1"));
        let r1 = parent
            .merge_back(&c1, &MergeBackOptions::default())
            .unwrap();
        parent
            .discard_fork(&info1.uuid, &DiscardOptions::default())
            .unwrap();

        let (_info2, c2) = forked(&parent, d.path(), "c2.db", Some("plan-a"));
        put(&c2, "a", "p", Value::str("2"));
        let r2 = parent
            .merge_back(&c2, &MergeBackOptions::default())
            .unwrap();
        assert!(r1.tag.is_some() && r2.tag.is_some(), "{b:?}");
        assert_ne!(r1.tag, r2.tag, "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#One merge-back can be undone#Take out one agent's merge]] {level: integration}
#[test]
fn undo_one_merge_leaves_others_intact() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (_, fa) = forked(&parent, d.path(), "a.db", Some("a"));
        let (ib, fb) = forked(&parent, d.path(), "b.db", Some("b"));
        let (_, fc) = forked(&parent, d.path(), "c.db", Some("c"));
        put(&fa, "a", "val", Value::str("A"));
        put(&fb, "b", "val", Value::str("B"));
        put(&fc, "c", "val", Value::str("C"));

        parent
            .merge_back(&fa, &MergeBackOptions::default())
            .unwrap();
        let rb = parent
            .merge_back(&fb, &MergeBackOptions::default())
            .unwrap();
        parent
            .merge_back(&fc, &MergeBackOptions::default())
            .unwrap();

        let undone = parent
            .undo_merge_back(&ib.uuid, rb.merge_t.unwrap())
            .unwrap();
        assert_eq!(undone.retracted.len(), 1, "{b:?}");
        assert_eq!(live_values_of(&parent, "a", "val").len(), 1, "{b:?}");
        assert!(live_values_of(&parent, "b", "val").is_empty(), "{b:?}");
        assert_eq!(live_values_of(&parent, "c", "val").len(), 1, "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#One merge-back can be undone#Work built on the undone merge falls]] {level: integration}
#[test]
fn work_built_on_undone_merge_cascades() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (ib, fb) = forked(&parent, d.path(), "b.db", Some("b"));
        put(&fb, "b", "val", Value::str("B"));
        let rb = parent
            .merge_back(&fb, &MergeBackOptions::default())
            .unwrap();
        let b_eid = rb.inserted[0].parent_eid;

        let mut note_eid = Eid::new(0);
        parent
            .transact(TxOptions::default(), |tx| {
                note_eid = tx
                    .assert(b_eid, v("note"), Value::str("annot"), Valid::ALWAYS)?
                    .eid();
                Ok(())
            })
            .unwrap();

        let undone = parent
            .undo_merge_back(&ib.uuid, rb.merge_t.unwrap())
            .unwrap();
        assert!(
            undone.cascaded.contains(&note_eid),
            "{b:?}: {:?}",
            undone.cascaded
        );
        let row = stmt_of(&parent, note_eid).unwrap();
        assert_eq!(row.ret_kind, Some(RetKind::Cascade), "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#An undone merge-back stays undone#Merged again after an undo]] {level: integration}
#[test]
fn undone_merge_stays_undone_when_child_merged_again() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (info, child) = forked(&parent, d.path(), "c.db", Some("u"));
        put(&child, "a", "p", Value::str("x"));

        let r1 = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        parent
            .undo_merge_back(&info.uuid, r1.merge_t.unwrap())
            .unwrap();
        let r2 = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert!(r2.inserted.is_empty(), "{b:?}");
        assert!(live_values_of(&parent, "a", "p").is_empty(), "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#An undone merge-back stays undone#Undo preview]] {level: integration}
#[test]
fn preview_undo_matches_undo_and_commits_nothing() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let base = put(&parent, "a", "old", Value::str("v0"));
        let (info, child) = forked(&parent, d.path(), "c.db", Some("up"));
        child
            .transact(TxOptions::default(), |tx| {
                tx.retract(base)?;
                tx.assert(v("a"), v("new"), Value::str("v1"), Valid::ALWAYS)?;
                Ok(())
            })
            .unwrap();

        let r = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        let merge_t = r.merge_t.unwrap();
        let before = parent.last_t().unwrap();

        let prev = parent.preview_undo_merge_back(&info.uuid, merge_t).unwrap();
        assert_eq!(parent.last_t().unwrap(), before, "preview writes nothing");
        assert_eq!(prev.retracted.len(), 1, "{b:?}");
        assert_eq!(prev.restored.len(), 1, "{b:?}");

        let actual = parent.undo_merge_back(&info.uuid, merge_t).unwrap();
        assert_eq!(actual.retracted, prev.retracted, "{b:?}");
        assert_eq!(actual.cascaded, prev.cascaded, "{b:?}");
        assert_eq!(
            actual.restored.iter().map(|(o, _)| *o).collect::<Vec<_>>(),
            prev.restored.iter().map(|(o, _)| *o).collect::<Vec<_>>(),
            "{b:?}"
        );
    }
}

// =========================================================================
// Preview, digest, PreviewStale & MergePolicy
// =========================================================================

// @tg: verifies:: [[openspec:memory-merge-back#Preview equals apply#Preview matches apply]] {level: integration}
#[test]
fn preview_matches_apply_exactly() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let base = put(&parent, "a", "old", Value::str("v0"));
        let (_, child) = forked(&parent, d.path(), "c.db", Some("prev"));
        child
            .transact(TxOptions::default(), |tx| {
                tx.retract(base)?;
                tx.assert(v("a"), v("new"), Value::str("v1"), Valid::ALWAYS)?;
                Ok(())
            })
            .unwrap();

        let before = parent.last_t().unwrap();
        let prev = parent
            .preview_merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert_eq!(parent.last_t().unwrap(), before);
        assert!(!prev.applied);

        let app = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert!(app.applied);
        assert_eq!(app.inserted.len(), prev.inserted.len(), "{b:?}");
        assert_eq!(app.retracted.len(), prev.retracted.len(), "{b:?}");
        assert_eq!(app.cascaded.len(), prev.cascaded.len(), "{b:?}");
        assert_eq!(app.digest, prev.digest, "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Approval is bound to what was reviewed#Child changed after review]] {level: integration}
#[test]
fn expect_digest_fails_when_child_changes() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (_, child) = forked(&parent, d.path(), "c.db", Some("stale1"));
        put(&child, "a", "p", Value::str("1"));

        let prev = parent
            .preview_merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        put(&child, "a", "q", Value::str("2"));

        let before = parent.last_t().unwrap();
        let err = parent
            .merge_back(
                &child,
                &MergeBackOptions {
                    expect: Some(prev.digest),
                    ..MergeBackOptions::default()
                },
            )
            .unwrap_err();
        assert!(matches!(err, Error::PreviewStale { .. }), "{b:?}: {err:?}");
        assert_eq!(parent.last_t().unwrap(), before);
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Approval is bound to what was reviewed#Unrelated parent write]] {level: integration}
#[test]
fn expect_digest_succeeds_across_unrelated_parent_write() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (_, child) = forked(&parent, d.path(), "c.db", Some("unrel"));
        put(&child, "alice", "note", Value::str("hi"));

        let prev = parent
            .preview_merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        put(&parent, "bob", "other", Value::str("unrelated"));

        let app = parent
            .merge_back(
                &child,
                &MergeBackOptions {
                    expect: Some(prev.digest),
                    ..MergeBackOptions::default()
                },
            )
            .unwrap();
        assert!(app.applied, "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Approval is bound to what was reviewed#Parent write that changes the outcome]] {level: integration}
#[test]
fn expect_digest_fails_when_parent_write_changes_outcome() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let fact = put(&parent, "alice", "role", Value::str("eng"));
        let (_, child) = forked(&parent, d.path(), "c.db", Some("ch"));
        child
            .transact(TxOptions::default(), |tx| {
                tx.assert(fact, v("note"), Value::str("ok"), Valid::ALWAYS)?;
                Ok(())
            })
            .unwrap();

        let prev = parent
            .preview_merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        parent
            .transact(TxOptions::default(), |tx| {
                tx.retract(fact)?;
                Ok(())
            })
            .unwrap();

        let err = parent
            .merge_back(
                &child,
                &MergeBackOptions {
                    expect: Some(prev.digest),
                    ..MergeBackOptions::default()
                },
            )
            .unwrap_err();
        assert!(matches!(err, Error::PreviewStale { .. }), "{b:?}: {err:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Only a clean preview applies without review#Deleting parent facts needs review]] {level: integration}
#[test]
fn deleting_parent_fact_needs_review_and_writes_nothing() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let fact = put(&parent, "alice", "role", Value::str("eng"));
        let (_, child) = forked(&parent, d.path(), "c.db", Some("del"));
        child
            .transact(TxOptions::default(), |tx| {
                tx.retract(fact)?;
                Ok(())
            })
            .unwrap();

        let before = parent.last_t().unwrap();
        let rep = parent
            .merge_back_if_clean(&child, &MergePolicy::default())
            .unwrap();
        assert!(!rep.clean, "{b:?}");
        assert!(rep.needs_review, "{b:?}");
        assert!(!rep.applied, "{b:?}");
        assert!(
            rep.review_reasons
                .iter()
                .any(|r| r.kind == ReviewReasonKind::RetractsParent),
            "{b:?}: {:?}",
            rep.review_reasons
        );
        assert_eq!(parent.last_t().unwrap(), before);
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#The policy defines clean#Out of scope]] {level: integration}
#[test]
fn policy_out_of_scope_is_not_clean() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (_, child) = forked(&parent, d.path(), "c.db", Some("scope"));
        put_in_graph(&child, "notes", "alice", "note", Value::str("in"));
        put(&child, "alice", "secret", Value::str("out"));

        let policy = MergePolicy {
            scope_graphs: vec!["urn:tiramemsu:v:notes".to_string()],
            ..MergePolicy::default()
        };
        let prev = parent
            .preview_merge_back(
                &child,
                &MergeBackOptions {
                    policy: Some(policy),
                    ..MergeBackOptions::default()
                },
            )
            .unwrap();
        assert!(!prev.clean, "{b:?}");
        assert!(
            prev.review_reasons
                .iter()
                .any(|r| r.kind == ReviewReasonKind::OutOfScope && r.count == 1),
            "{b:?}: {:?}",
            prev.review_reasons
        );
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#The policy defines clean#Retracting its own earlier work]] {level: integration}
#[test]
fn retracting_own_earlier_merged_work_is_clean() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (_, child) = forked(&parent, d.path(), "c.db", Some("own"));
        let eid = put(&child, "alice", "draft", Value::str("v1"));
        parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();

        child
            .transact(TxOptions::default(), |tx| {
                tx.retract(eid)?;
                Ok(())
            })
            .unwrap();

        let prev = parent
            .preview_merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert!(prev.clean, "{b:?}: {:?}", prev.review_reasons);
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#The policy defines clean#Parent moved too far]] {level: integration}
#[test]
fn policy_max_behind_flags_stale() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (_, child) = forked(&parent, d.path(), "c.db", Some("behind"));
        put(&child, "alice", "note", Value::str("x"));
        for i in 0..10 {
            put(&parent, &format!("p{i}"), "k", Value::Int(i));
        }

        let policy = MergePolicy {
            max_behind: Some(5),
            ..MergePolicy::default()
        };
        let prev = parent
            .preview_merge_back(
                &child,
                &MergeBackOptions {
                    policy: Some(policy),
                    ..MergeBackOptions::default()
                },
            )
            .unwrap();
        assert!(!prev.clean, "{b:?}");
        assert!(
            prev.review_reasons
                .iter()
                .any(|r| r.kind == ReviewReasonKind::Stale),
            "{b:?}: {:?}",
            prev.review_reasons
        );
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Corrections are bounded and deletions are reviewed#Corrections within the budget]] {level: integration}
#[test]
fn corrections_within_budget_apply_cleanly() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let e1 = put(&parent, "a1", "v", Value::Int(1));
        let e2 = put(&parent, "a2", "v", Value::Int(2));
        let e3 = put(&parent, "a3", "v", Value::Int(3));
        let (_, child) = forked(&parent, d.path(), "c.db", Some("corrs"));

        child
            .transact(TxOptions::default(), |tx| {
                tx.supersede(e1, Patch::object(Value::Int(10)))?;
                tx.supersede(e2, Patch::object(Value::Int(20)))?;
                tx.supersede(e3, Patch::object(Value::Int(30)))?;
                Ok(())
            })
            .unwrap();

        let policy = MergePolicy {
            max_corrections: 5,
            ..MergePolicy::default()
        };
        let rep = parent.merge_back_if_clean(&child, &policy).unwrap();
        assert!(rep.clean, "{b:?}: {:?}", rep.review_reasons);
        assert!(rep.applied, "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Corrections are bounded and deletions are reviewed#Deletion under a generous policy]] {level: integration}
#[test]
fn explicit_deletion_is_not_clean_even_with_high_max_corrections() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let e1 = put(&parent, "a1", "v", Value::Int(1));
        let (_, child) = forked(&parent, d.path(), "c.db", Some("delgen"));
        child
            .transact(TxOptions::default(), |tx| {
                tx.retract(e1)?;
                Ok(())
            })
            .unwrap();

        let policy = MergePolicy {
            max_corrections: 100,
            ..MergePolicy::default()
        };
        let prev = parent
            .preview_merge_back(
                &child,
                &MergeBackOptions {
                    policy: Some(policy),
                    ..MergeBackOptions::default()
                },
            )
            .unwrap();
        assert!(!prev.clean, "{b:?}");
        assert!(
            prev.review_reasons
                .iter()
                .any(|r| r.kind == ReviewReasonKind::RetractsParent),
            "{b:?}"
        );
    }
}

// =========================================================================
// Merge requests, decline & partial merge-back
// =========================================================================

// @tg: verifies:: [[openspec:memory-merge-back#A merge request waits for a reviewer#Agent leaves, reviewer finds the request]] {level: integration}
// @tg: verifies:: [[openspec:memory-merge-back#A merge request waits for a reviewer#Reviewer approves exactly the request]] {level: integration}
#[test]
fn merge_request_persists_and_reviewer_approves_by_digest() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let fact = put(&parent, "alice", "role", Value::str("eng"));
        let (info, child) = forked(&parent, d.path(), "c.db", Some("req"));
        child
            .transact(TxOptions::default(), |tx| {
                tx.retract(fact)?;
                Ok(())
            })
            .unwrap();

        let req = parent
            .request_merge_back(&child, Some("please review deletion"))
            .unwrap();
        assert_eq!(req.fork, info.uuid);
        assert!(!req.review_reasons.is_empty());
        assert_eq!(
            parent
                .forks()
                .unwrap()
                .iter()
                .find(|f| f.uuid == info.uuid)
                .unwrap()
                .state,
            ForkState::Pending
        );

        drop(parent);
        let parent = Db::open(&p, OpenOptions::default()).unwrap();
        let reqs = parent.merge_requests().unwrap();
        assert_eq!(reqs.len(), 1, "{b:?}");
        assert_eq!(reqs[0].digest, req.digest);
        assert!(!reqs[0].review_reasons.is_empty());

        let applied = parent
            .merge_back(
                &child,
                &MergeBackOptions {
                    expect: Some(reqs[0].digest.clone()),
                    ..MergeBackOptions::default()
                },
            )
            .unwrap();
        assert!(applied.applied, "{b:?}");
        assert!(parent.merge_requests().unwrap().is_empty(), "{b:?}");
        assert_eq!(
            parent
                .forks()
                .unwrap()
                .iter()
                .find(|f| f.uuid == info.uuid)
                .unwrap()
                .state,
            ForkState::Merged
        );
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#A refusal reaches the agent#Declined with a reason]] {level: integration}
#[test]
fn declined_request_reaches_agent_and_can_rerequest() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (info, child) = forked(&parent, d.path(), "c.db", Some("dec"));
        put(&child, "alice", "age", Value::Int(99));

        parent
            .request_merge_back(&child, Some("attempt 1"))
            .unwrap();
        parent
            .decline_merge_back(&info.uuid, "age conflicts with HR record")
            .unwrap();

        assert!(parent.merge_requests().unwrap().is_empty(), "{b:?}");
        let st = parent.fork_status(&child).unwrap();
        assert_eq!(
            st.declined.as_deref(),
            Some("age conflicts with HR record"),
            "{b:?}"
        );

        let req2 = parent
            .request_merge_back(&child, Some("attempt 2"))
            .unwrap();
        assert_eq!(req2.note.as_deref(), Some("attempt 2"));
        assert_eq!(parent.merge_requests().unwrap().len(), 1, "{b:?}");
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Partial merge-back#Facts now, the rest later]] {level: integration}
#[test]
fn partial_merge_back_filters_by_graph_and_leaves_cursor() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let (_, child) = forked(&parent, d.path(), "c.db", Some("part"));
        put_in_graph(&child, "facts", "alice", "role", Value::str("staff"));
        put_in_graph(&child, "drafts", "alice", "idea", Value::str("maybe"));

        let r1 = parent
            .merge_back(
                &child,
                &MergeBackOptions {
                    filter: Some(MergeFilter {
                        graphs: vec!["urn:tiramemsu:v:facts".to_string()],
                        predicates: Vec::new(),
                    }),
                    ..MergeBackOptions::default()
                },
            )
            .unwrap();
        assert_eq!(live_values_of(&parent, "alice", "role").len(), 1, "{b:?}");
        assert!(live_values_of(&parent, "alice", "idea").is_empty(), "{b:?}");
        assert!(!r1.inserted.is_empty());

        let r2 = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert_eq!(live_values_of(&parent, "alice", "role").len(), 1, "{b:?}");
        assert_eq!(live_values_of(&parent, "alice", "idea").len(), 1, "{b:?}");
        assert!(
            r2.inserted.iter().all(|m| m.p != "urn:tiramemsu:v:role"),
            "{b:?}: {:?}",
            r2.inserted
        );
    }
}

// =========================================================================
// Expiry, embeddings & convert
// =========================================================================

#[test]
fn expired_fork_requires_allow_expired() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let info = parent
            .fork(
                d.path().join("exp.db"),
                &ForkOptions {
                    label: Some("exp".to_string()),
                    expires_in: Some(Duration::from_millis(1)),
                    ..ForkOptions::default()
                },
            )
            .unwrap();
        let child = Db::open(&info.path, OpenOptions::default()).unwrap();
        put(&child, "a", "p", Value::str("late"));
        std::thread::sleep(Duration::from_millis(15));

        let err = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap_err();
        assert!(matches!(err, Error::ForkExpired { .. }), "{b:?}: {err:?}");

        let ok = parent
            .merge_back(
                &child,
                &MergeBackOptions {
                    allow_expired: true,
                    ..MergeBackOptions::default()
                },
            )
            .unwrap();
        assert!(ok.applied, "{b:?}");
    }
}

#[test]
fn embeddings_are_copied_and_missing_ones_reported_unembedded() {
    for b in backends() {
        let (d, p) = tmp("parent.db");
        let parent = make(&p, b);
        let model = v("embed1");
        parent
            .transact(TxOptions::default(), |tx| {
                tx.define_embedding_model(&model, &EmbeddingModel::new(3))?;
                Ok(())
            })
            .unwrap();

        let (_, child) = forked(&parent, d.path(), "c.db", Some("emb"));
        child
            .transact(TxOptions::default(), |tx| {
                let e1 = tx
                    .assert(v("a"), v("text"), Value::str("hello"), Valid::ALWAYS)?
                    .eid();
                tx.set_embedding(e1, &model, &[1.0, 0.0, 0.0])?;
                tx.assert(v("b"), v("text"), Value::str("world"), Valid::ALWAYS)?;
                Ok(())
            })
            .unwrap();

        let rep = parent
            .merge_back(&child, &MergeBackOptions::default())
            .unwrap();
        assert_eq!(rep.inserted.len(), 2, "{b:?}");
        assert_eq!(rep.unembedded.len(), 1, "{b:?}: {:?}", rep.unembedded);

        let e_hello = rep
            .inserted
            .iter()
            .find(|m| m.o == Value::str("hello"))
            .unwrap()
            .parent_eid;
        let model_id = parent.now().encode(&model).unwrap().unwrap();
        let unemb = parent.now().unembedded(model_id, None).unwrap();
        assert!(
            !unemb.contains(&e_hello),
            "{b:?}: {e_hello:?} should have embedding"
        );
    }
}

#[test]
fn convert_preserves_merge_back_tables() {
    if !cfg!(feature = "redb") {
        return;
    }
    let (d, sql_p) = tmp("parent.sqlite");
    let parent = make(&sql_p, Backend::Sqlite);
    let (info, child) = forked(&parent, d.path(), "c.sqlite", Some("conv"));
    let child_eid = put(&child, "alice", "likes", v("tea"));
    let child_iri = codec::skolem_iri(ObjectId::from(child_eid)).unwrap();
    let rep = parent
        .merge_back(&child, &MergeBackOptions::default())
        .unwrap();
    let parent_eid = rep.inserted[0].parent_eid;
    drop(parent);

    // SQLite -> redb
    let redb_p = d.path().join("parent.redb");
    convert(&sql_p, &redb_p, Backend::Redb).unwrap();
    let p_redb = Db::open(&redb_p, OpenOptions::default()).unwrap();
    assert_eq!(
        p_redb.now().resolve_merged(&info.uuid, &child_iri).unwrap(),
        Some(ObjectId::from(parent_eid))
    );
    assert_eq!(p_redb.now().merge_source(parent_eid).unwrap().len(), 1);
    drop(p_redb);

    // redb -> SQLite
    let sql2_p = d.path().join("parent2.sqlite");
    convert(&redb_p, &sql2_p, Backend::Sqlite).unwrap();
    let p_sql2 = Db::open(&sql2_p, OpenOptions::default()).unwrap();
    assert_eq!(
        p_sql2.now().resolve_merged(&info.uuid, &child_iri).unwrap(),
        Some(ObjectId::from(parent_eid))
    );
    assert_eq!(p_sql2.now().merge_source(parent_eid).unwrap().len(), 1);
}

// =========================================================================
// Property tests (Tasks 6.2 - 6.6)
// =========================================================================

#[derive(Clone, Debug)]
enum Op {
    Assert(u8, u8, u8),
    Retract(usize),
    Supersede(usize, u8),
}

fn op_strategy() -> impl Strategy<Value = Op> {
    prop_oneof![
        (0u8..4, 0u8..3, 0u8..6).prop_map(|(s, p, o)| Op::Assert(s, p, o)),
        (0usize..16).prop_map(Op::Retract),
        (0usize..16, 0u8..6).prop_map(|(idx, o)| Op::Supersede(idx, o)),
    ]
}

fn apply_ops(db: &Db, ops: &[Op]) {
    let mut eids: Vec<Eid> = db
        .now()
        .triples(None, None, None)
        .unwrap()
        .into_iter()
        .filter(|t| {
            matches!(db.now().decode(t.p).unwrap(), Value::Iri(ref s) if s.starts_with("urn:tiramemsu:v:"))
        })
        .map(|t| t.eid)
        .collect();
    for op in ops {
        match *op {
            Op::Assert(s, p, o) => {
                let eid = put(
                    db,
                    &format!("s{s}"),
                    &format!("p{p}"),
                    Value::Int(i64::from(o)),
                );
                eids.push(eid);
            }
            Op::Retract(i) => {
                if !eids.is_empty() {
                    let target = eids[i % eids.len()];
                    let _ = db.transact(TxOptions::default(), |tx| {
                        let _ = tx.retract(target)?;
                        Ok(())
                    });
                }
            }
            Op::Supersede(i, o) => {
                if !eids.is_empty() {
                    let target = eids[i % eids.len()];
                    let mut created = None;
                    let _ = db.transact(TxOptions::default(), |tx| {
                        if let Ok(new_eid) =
                            tx.supersede(target, Patch::object(Value::Int(i64::from(o))))
                        {
                            created = Some(new_eid);
                        }
                        Ok(())
                    });
                    if let Some(eid) = created {
                        eids.push(eid);
                    }
                }
            }
        }
    }
}

// @tg: verifies:: [[openspec:memory-merge-back#Content the parent already holds is not duplicated]] {level: integration}
#[test]
fn a_duplicate_in_the_child_is_one_statement_in_the_parent() {
    let (d, p) = tmp("dup.db");
    let parent = make(&p, Backend::Sqlite);
    apply_ops(&parent, &[Op::Assert(1, 2, 0), Op::Assert(1, 2, 3)]);
    let (_, child) = forked(&parent, d.path(), "c.db", Some("dup"));
    // supersede (s1 p2 3) into a value the child's (s1 p2 0) already has
    apply_ops(&child, &[Op::Supersede(1, 0)]);
    assert_eq!(
        live_user_content(&child).len(),
        2,
        "the child holds the content twice"
    );
    parent
        .merge_back(&child, &MergeBackOptions::default())
        .unwrap();
    assert_eq!(live_user_content(&parent).len(), 1);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 16, ..ProptestConfig::default() })]

    // Task 6.2: Without concurrent parent writes, parent live content after merge-back == child live content.
    #[test]
    fn prop_no_concurrent_parent_writes_matches_child_content(
        base_ops in prop::collection::vec(op_strategy(), 1..6),
        child_ops in prop::collection::vec(op_strategy(), 1..8),
    ) {
        let (d, p) = tmp("prop62.db");
        let parent = make(&p, Backend::Sqlite);
        apply_ops(&parent, &base_ops);
        let (_, child) = forked(&parent, d.path(), "c.db", Some("p62"));
        apply_ops(&child, &child_ops);

        parent.merge_back(&child, &MergeBackOptions::default()).unwrap();
        // D83: a child statement whose content the parent already holds maps to it, so
        // two live statements with one content in the child (a supersede into a value
        // another statement already has) are one in the parent
        let mut want = live_user_content(&child);
        want.dedup();
        let mut got = live_user_content(&parent);
        got.dedup();
        prop_assert_eq!(got, want);
    }

    // Task 6.3: Merging back twice with no child change changes nothing.
    #[test]
    fn prop_merge_back_twice_is_idempotent(
        child_ops in prop::collection::vec(op_strategy(), 1..8),
    ) {
        let (d, p) = tmp("prop63.db");
        let parent = make(&p, Backend::Sqlite);
        put(&parent, "s0", "p0", Value::Int(0));
        let (_, child) = forked(&parent, d.path(), "c.db", Some("p63"));
        apply_ops(&child, &child_ops);

        parent.merge_back(&child, &MergeBackOptions::default()).unwrap();
        let content_after_first = live_user_content(&parent);
        let r2 = parent.merge_back(&child, &MergeBackOptions::default()).unwrap();
        prop_assert!(r2.inserted.is_empty());
        prop_assert!(r2.retracted.is_empty());
        prop_assert_eq!(live_user_content(&parent), content_after_first);
    }

    // Task 6.4: Sibling forks under KeepBoth without sys:unique clashes commute (A then B == B then A).
    #[test]
    fn prop_sibling_forks_commute(
        a_ops in prop::collection::vec((0u8..3, 0u8..2, 0u8..5), 1..6),
        b_ops in prop::collection::vec((0u8..3, 0u8..2, 0u8..5), 1..6),
    ) {
        let (d, p1) = tmp("prop64a.db");
        let p_ab = make(&p1, Backend::Sqlite);
        let p_ba = make(&d.path().join("prop64b.db"), Backend::Sqlite);
        declare_one(&p_ab, "p0");
        declare_one(&p_ba, "p0");

        let (_, fa1) = forked(&p_ab, d.path(), "a1.db", Some("a"));
        let (_, fb1) = forked(&p_ab, d.path(), "b1.db", Some("b"));
        let (_, fa2) = forked(&p_ba, d.path(), "a2.db", Some("a"));
        let (_, fb2) = forked(&p_ba, d.path(), "b2.db", Some("b"));

        for (s, p, o) in &a_ops {
            put(&fa1, &format!("s{s}"), &format!("p{p}"), Value::Int(i64::from(*o)));
            put(&fa2, &format!("s{s}"), &format!("p{p}"), Value::Int(i64::from(*o)));
        }
        for (s, p, o) in &b_ops {
            put(&fb1, &format!("s{s}"), &format!("p{p}"), Value::Int(i64::from(*o)));
            put(&fb2, &format!("s{s}"), &format!("p{p}"), Value::Int(i64::from(*o)));
        }

        p_ab.merge_back(&fa1, &MergeBackOptions::default()).unwrap();
        p_ab.merge_back(&fb1, &MergeBackOptions::default()).unwrap();
        p_ba.merge_back(&fb2, &MergeBackOptions::default()).unwrap();
        p_ba.merge_back(&fa2, &MergeBackOptions::default()).unwrap();

        prop_assert_eq!(live_user_content(&p_ab), live_user_content(&p_ba));
    }

    // Task 6.5: Preview + random parent/child writes + apply with expect either fails PreviewStale
    // or commits the exact previewed effects.
    #[test]
    fn prop_preview_digest_guards_apply(
        child_ops in prop::collection::vec(op_strategy(), 1..5),
        mid_parent_ops in prop::collection::vec(op_strategy(), 0..4),
        mid_child_ops in prop::collection::vec(op_strategy(), 0..2),
    ) {
        let (d, p) = tmp("prop65.db");
        let parent = make(&p, Backend::Sqlite);
        put(&parent, "s0", "p0", Value::Int(0));
        let (_, child) = forked(&parent, d.path(), "c.db", Some("p65"));
        apply_ops(&child, &child_ops);

        let prev = parent.preview_merge_back(&child, &MergeBackOptions::default()).unwrap();
        apply_ops(&parent, &mid_parent_ops);
        apply_ops(&child, &mid_child_ops);

        let opts = MergeBackOptions {
            expect: Some(prev.digest.clone()),
            ..MergeBackOptions::default()
        };
        match parent.merge_back(&child, &opts) {
            Ok(rep) => {
                prop_assert_eq!(rep.digest, prev.digest);
                prop_assert_eq!(rep.inserted.len(), prev.inserted.len());
                prop_assert_eq!(rep.retracted.len(), prev.retracted.len());
            }
            Err(Error::PreviewStale { .. }) => {}
            Err(other) => prop_assert!(false, "unexpected error: {other:?}"),
        }
    }

    // Task 6.6: Merge-back + random later writes + undo -> every merge-inserted stmt is not live,
    // and every merge-retracted stmt is either live again or in not_restored.
    #[test]
    fn prop_undo_retracts_inserted_and_restores_retracted(
        base_ops in prop::collection::vec(op_strategy(), 1..5),
        child_ops in prop::collection::vec(op_strategy(), 1..6),
        later_ops in prop::collection::vec(op_strategy(), 0..4),
    ) {
        let (d, p) = tmp("prop66.db");
        let parent = make(&p, Backend::Sqlite);
        apply_ops(&parent, &base_ops);
        let (info, child) = forked(&parent, d.path(), "c.db", Some("p66"));
        apply_ops(&child, &child_ops);

        let rep = parent.merge_back(&child, &MergeBackOptions::default()).unwrap();
        let Some(merge_t) = rep.merge_t else {
            return Ok(());
        };
        apply_ops(&parent, &later_ops);

        let undo = parent.undo_merge_back(&info.uuid, merge_t).unwrap();
        for m in &rep.inserted {
            let row = stmt_of(&parent, m.parent_eid).unwrap();
            prop_assert!(row.t_ret.is_some(), "inserted {:?} still live after undo", m.parent_eid);
        }
        let restored_origs: std::collections::HashSet<Eid> =
            undo.restored.iter().map(|(o, _)| *o).collect();
        let not_restored_origs: std::collections::HashSet<Eid> =
            undo.not_restored.iter().map(|(o, _)| *o).collect();
        for r in &rep.retracted {
            prop_assert!(
                restored_origs.contains(&r.eid) || not_restored_origs.contains(&r.eid),
                "retracted {:?} neither restored nor in not_restored",
                r.eid
            );
        }
    }
}
