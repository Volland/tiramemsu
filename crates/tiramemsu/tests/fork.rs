//! File identity and forks (OpenSpec change `add-memory-fork`).

use std::path::PathBuf;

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

fn make(path: &std::path::Path, backend: Backend) -> Db {
    Db::create(path, backend, OpenOptions::default()).unwrap()
}

// A new file has an identity of its own and no parent record, on both backends.
// @tg: verifies:: [[openspec:memory-fork#Every file has an identity]] {level: integration}
#[test]
fn new_files_have_distinct_identities() {
    for b in backends() {
        let (d, p) = tmp("a.db");
        let a = make(&p, b);
        let ia = a.identity().unwrap();
        assert_eq!(ia.uuid.len(), 36, "{b:?}");
        assert!(ia.parent.is_none());
        let other = make(&d.path().join("b.db"), b);
        assert_ne!(other.identity().unwrap().uuid, ia.uuid, "{b:?}");
    }
}

// The identity is stable across reopen and across ordinary writes.
// @tg: verifies:: [[openspec:memory-fork#Every file has an identity]] {level: integration}
#[test]
fn identity_survives_reopen_and_writes() {
    for b in backends() {
        let (_d, p) = tmp("a.db");
        let first = {
            let db = make(&p, b);
            db.transact(TxOptions::default(), |tx| {
                tx.assert(
                    Value::iri("urn:a"),
                    Value::iri("urn:p"),
                    Value::iri("urn:b"),
                    Valid::ALWAYS,
                )
                .map(|_| ())
            })
            .unwrap();
            db.identity().unwrap()
        };
        let again = Db::open(&p, OpenOptions::default()).unwrap();
        assert_eq!(again.identity().unwrap(), first, "{b:?}");
    }
}

fn v(s: &str) -> Value {
    Value::iri(format!("urn:tiramemsu:v:{s}"))
}

fn put(db: &Db, s: &str, p: &str, o: &str) -> TxId {
    db.transact(TxOptions::default(), |tx| {
        tx.assert(v(s), v(p), v(o), Valid::ALWAYS).map(|_| ())
    })
    .unwrap()
    .t
}

fn live(db: &Db) -> Vec<(String, String, String)> {
    let view = db.now();
    let mut out = Vec::new();
    for t in view.triples(None, None, None).unwrap() {
        let d = |o| match view.decode(o).unwrap() {
            Value::Iri(s) => s,
            other => format!("{other:?}"),
        };
        let p = d(t.p);
        if p.starts_with("urn:tiramemsu:v:") {
            out.push((d(t.s), p, d(t.o)));
        }
    }
    out.sort();
    out
}

fn forked(db: &Db, dir: &std::path::Path, name: &str, label: Option<&str>) -> ForkInfo {
    db.fork(
        dir.join(name),
        &ForkOptions {
            label: label.map(str::to_string),
            ..ForkOptions::default()
        },
    )
    .unwrap()
}

// A fork holds the parent's committed state, with its own identity and a parent record.
// @tg: verifies:: [[openspec:memory-fork#Fork creates a copy with a new identity#Fork holds the parent's state]] {level: integration}
#[test]
fn fork_holds_the_parents_state() {
    for b in backends() {
        let (d, p) = tmp("a.db");
        let db = make(&p, b);
        for i in 0..5 {
            put(&db, &format!("s{i}"), "p", "o");
        }
        let last = db.last_t().unwrap();
        let info = forked(&db, d.path(), "f.db", Some("plan-a"));
        assert_eq!(info.fork_t, last, "{b:?}");
        assert_eq!(info.base_t, last);
        let child = Db::open(&info.path, OpenOptions::default()).unwrap();
        assert_eq!(live(&child), live(&db), "{b:?}");
        let id = child.identity().unwrap();
        assert_eq!(id.uuid, info.uuid);
        assert_ne!(id.uuid, db.identity().unwrap().uuid);
        let parent = id.parent.unwrap();
        assert_eq!(parent.uuid, db.identity().unwrap().uuid);
        assert_eq!((parent.fork_t, parent.base_t), (last, last));
        // the child's id counters continue above the parent's high-water marks
        assert!(parent.hw_stmt >= 5);
    }
}

// Parent and fork commit independently after the fork.
// @tg: verifies:: [[openspec:memory-fork#Fork creates a copy with a new identity#Fork and parent diverge independently]] {level: integration}
#[test]
fn fork_and_parent_diverge() {
    for b in backends() {
        let (d, p) = tmp("a.db");
        let db = make(&p, b);
        put(&db, "base", "p", "o");
        let info = forked(&db, d.path(), "f.db", None);
        let child = Db::open(&info.path, OpenOptions::default()).unwrap();
        put(&db, "parent-only", "p", "o");
        put(&child, "child-only", "p", "o");
        let names = |db: &Db| live(db).into_iter().map(|t| t.0).collect::<Vec<_>>();
        assert!(
            names(&db).contains(&"urn:tiramemsu:v:parent-only".to_string()),
            "{b:?}"
        );
        assert!(!names(&db).contains(&"urn:tiramemsu:v:child-only".to_string()));
        assert!(names(&child).contains(&"urn:tiramemsu:v:child-only".to_string()));
        assert!(!names(&child).contains(&"urn:tiramemsu:v:parent-only".to_string()));
    }
}

// A fork reads like the parent did, including writes still in the SQLite WAL.
// @tg: verifies:: [[openspec:memory-fork#Fork creates a copy with a new identity#Fork under a write load]] {level: integration}
#[test]
fn fork_holds_every_commit_up_to_fork_t_under_load() {
    let (d, p) = tmp("a.db");
    let db = std::sync::Arc::new(make(&p, Backend::Sqlite));
    for i in 0..20 {
        put(&db, &format!("s{i}"), "p", "o");
    }
    // a reader keeps an old snapshot open while others write
    let writer = {
        let db = db.clone();
        std::thread::spawn(move || {
            for i in 0..40 {
                put(&db, &format!("w{i}"), "p", "o");
            }
        })
    };
    let hold = db.now();
    let _ = hold.triples(None, None, None).unwrap();
    let r = db.fork(
        d.path().join("f.db"),
        &ForkOptions {
            timeout: std::time::Duration::from_secs(10),
            ..ForkOptions::default()
        },
    );
    writer.join().unwrap();
    match r {
        Ok(info) => {
            let child = Db::open(&info.path, OpenOptions::default()).unwrap();
            assert_eq!(child.last_t().unwrap(), info.fork_t);
            let in_child = live(&child).len();
            // 20 base statements, then one per transaction up to fork_t
            assert_eq!(
                in_child as u64, info.fork_t,
                "no later transaction leaked in"
            );
        }
        Err(Error::ForkFailed { .. }) => assert!(!d.path().join("f.db").exists()),
        Err(e) => panic!("{e}"),
    }
}

// A refused clone leaves nothing behind.
// @tg: verifies:: [[openspec:memory-fork#Fork clones where it can#Clone refused where unsupported]] {level: integration}
#[test]
fn a_refused_clone_leaves_no_file_and_no_record() {
    for b in backends() {
        let (d, p) = tmp("a.db");
        let db = make(&p, b);
        put(&db, "a", "p", "o");
        let dst = d.path().join("f.db");
        let r = db.fork(
            &dst,
            &ForkOptions {
                copy: CopyMode::Clone,
                ..ForkOptions::default()
            },
        );
        match r {
            Ok(info) => assert_eq!(info.copy_method, CopyMethod::Clone, "{b:?}"),
            Err(Error::ForkFailed { .. }) => {
                assert!(!dst.exists());
                assert!(db.forks().unwrap().is_empty(), "the parent records nothing");
            }
            Err(e) => panic!("{e}"),
        }
    }
}

// Nothing is left at the destination when the fork cannot finish.
// @tg: verifies:: [[openspec:memory-fork#Fork creates a copy with a new identity#Interrupted fork leaves no impostor]] {level: integration}
#[test]
fn a_failed_fork_leaves_no_file() {
    let (d, p) = tmp("a.db");
    let db = make(&p, Backend::Sqlite);
    let dst = d.path().join("f.db");
    std::fs::create_dir(&dst).unwrap(); // a directory in the way: the rename fails
    assert!(db.fork(&dst, &ForkOptions::default()).is_err());
    let leftovers: Vec<_> = std::fs::read_dir(d.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        !leftovers.iter().any(|n| n.ends_with(".forking")),
        "{leftovers:?}"
    );
    assert!(db.forks().unwrap().is_empty());
}

// A fork at a tag shows the parent as of the tag; the rewind is not its work.
// @tg: verifies:: [[openspec:memory-fork#A fork can start from a checkpoint#Branch from a tag]] {level: integration}
// @tg: verifies:: [[openspec:memory-fork#A fork can start from a checkpoint#The rewind is not the fork's work]] {level: integration}
#[test]
fn fork_at_a_tag_starts_from_it() {
    for b in backends() {
        let (d, p) = tmp("a.db");
        let db = make(&p, b);
        put(&db, "alice", "likes", "tea");
        db.transact(TxOptions::default(), |tx| {
            tx.tag("before-plan", &TxRef::Now).map(|_| ())
        })
        .unwrap();
        put(&db, "bob", "likes", "coffee");
        let info = db
            .fork(
                d.path().join("f.db"),
                &ForkOptions {
                    at: Some(TxRef::parse("before-plan")),
                    ..ForkOptions::default()
                },
            )
            .unwrap();
        assert!(
            info.base_t > info.fork_t,
            "{b:?}: the revert is the first transaction"
        );
        let child = Db::open(&info.path, OpenOptions::default()).unwrap();
        let names: Vec<_> = live(&child).into_iter().map(|t| t.0).collect();
        assert!(
            names.contains(&"urn:tiramemsu:v:alice".to_string()),
            "{b:?}"
        );
        assert!(!names.contains(&"urn:tiramemsu:v:bob".to_string()), "{b:?}");
        put(&child, "carol", "likes", "milk");
        assert_eq!(db.fork_status(&child).unwrap().ahead, 1, "{b:?}");
    }
}

// The parent records a fork as history, visible now and not before.
// @tg: verifies:: [[openspec:memory-fork#The parent records forks as history#Fork visible in history]] {level: integration}
#[test]
fn the_parent_records_the_fork_as_history() {
    for b in backends() {
        let (d, p) = tmp("a.db");
        let db = make(&p, b);
        put(&db, "a", "p", "o");
        let before = db.last_t().unwrap();
        let info = forked(&db, d.path(), "f.db", Some("plan-a"));
        assert_eq!(info.recorded_in, before + 1, "{b:?}");
        let forks = db.forks().unwrap();
        assert_eq!(forks.len(), 1);
        assert_eq!(forks[0].uuid, info.uuid);
        assert_eq!(forks[0].label.as_deref(), Some("plan-a"));
        assert_eq!(forks[0].state, ForkState::Active);
        let asof = db.as_of(TimeRef::Tx(before));
        assert!(asof
            .encode(&Value::iri(tm_core::vocab::SYS_FORKED_TO))
            .unwrap()
            .is_none_or(|p| asof.triples(None, Some(p), None).unwrap().is_empty()));
    }
}

// Users cannot write lineage predicates.
// @tg: verifies:: [[openspec:memory-fork#The parent records forks as history#Users cannot forge lineage]] {level: integration}
#[test]
fn users_cannot_forge_lineage() {
    for b in backends() {
        let (_d, p) = tmp("a.db");
        let db = make(&p, b);
        let t = db.last_t().unwrap() + 1;
        for pred in tm_core::vocab::SYS_LINEAGE {
            let r = db.transact(TxOptions::default(), |tx| {
                tx.assert(
                    Value::Tx(TxId(t)),
                    Value::iri(pred),
                    Value::iri("urn:tiramemsu:fork:x"),
                    Valid::ALWAYS,
                )
                .map(|_| ())
            });
            assert!(
                matches!(r, Err(Error::ReservedNamespace(_))),
                "{b:?} {pred}: {r:?}"
            );
        }
        assert_eq!(db.last_t().unwrap(), t - 1, "nothing was written");
    }
}

// Reverting the parent to a tag older than a fork does not forget the fork.
// @tg: verifies:: [[openspec:memory-fork#The parent records forks as history#Revert does not forget forks]] {level: integration}
#[test]
fn revert_does_not_forget_forks() {
    for b in backends() {
        let (d, p) = tmp("a.db");
        let db = make(&p, b);
        put(&db, "a", "p", "o");
        db.transact(TxOptions::default(), |tx| {
            tx.tag("old", &TxRef::Now).map(|_| ())
        })
        .unwrap();
        put(&db, "b", "p", "o");
        let info = forked(&db, d.path(), "f.db", Some("plan-a"));
        db.revert_to(&TxRef::parse("old"), &RevertOptions::default())
            .unwrap();
        let forks = db.forks().unwrap();
        assert_eq!(forks.len(), 1, "{b:?}");
        assert_eq!(forks[0].uuid, info.uuid);
        assert_eq!(forks[0].label.as_deref(), Some("plan-a"));
        assert_eq!(forks[0].state, ForkState::Active);
    }
}

// Labels are safe names and unique among live forks.
// @tg: verifies:: [[openspec:memory-fork#Fork labels are safe names#Path in a label]] {level: integration}
#[test]
fn a_label_with_a_path_is_refused() {
    let (d, p) = tmp("a.db");
    let db = make(&p, Backend::Sqlite);
    for bad in ["../../etc/x", "", ".hidden", "a b", "a/b", &"x".repeat(65)] {
        let r = db.fork(
            d.path().join("f.db"),
            &ForkOptions {
                label: Some(bad.to_string()),
                ..ForkOptions::default()
            },
        );
        assert!(matches!(r, Err(Error::InvalidArgument(_))), "{bad:?}");
    }
    assert!(!d.path().join("f.db").exists());
    assert!(db.forks().unwrap().is_empty());
}

// A discarded fork frees its label.
// @tg: verifies:: [[openspec:memory-fork#Fork labels are safe names#Label reused after discard]] {level: integration}
#[test]
fn a_label_is_reusable_after_discard_but_not_before() {
    for b in backends() {
        let (d, p) = tmp("a.db");
        let db = make(&p, b);
        let first = forked(&db, d.path(), "one.db", Some("plan-a"));
        let again = db.fork(
            d.path().join("two.db"),
            &ForkOptions {
                label: Some("plan-a".into()),
                ..ForkOptions::default()
            },
        );
        assert!(matches!(again, Err(Error::LabelInUse { .. })), "{b:?}");
        assert!(!d.path().join("two.db").exists());
        db.discard_fork(&first.uuid, &DiscardOptions::default())
            .unwrap();
        let second = forked(&db, d.path(), "two.db", Some("plan-a"));
        assert_ne!(second.uuid, first.uuid);
        let forks = db.forks().unwrap();
        assert_eq!(forks.len(), 2, "{b:?}");
        assert_eq!(
            forks.iter().map(|f| f.state).collect::<Vec<_>>(),
            vec![ForkState::Discarded, ForkState::Active]
        );
    }
}

// Ahead and behind count transactions, not lineage records.
// @tg: verifies:: [[openspec:memory-fork#Forks are listed with their state#Ahead and behind]] {level: integration}
#[test]
fn ahead_and_behind() {
    for b in backends() {
        let (d, p) = tmp("a.db");
        let db = make(&p, b);
        put(&db, "a", "p", "o");
        let info = forked(&db, d.path(), "f.db", Some("x"));
        let child = Db::open(&info.path, OpenOptions::default()).unwrap();
        for i in 0..3 {
            put(&child, &format!("c{i}"), "p", "o");
        }
        for i in 0..2 {
            put(&db, &format!("p{i}"), "p", "o");
        }
        let s = db.fork_status(&child).unwrap();
        assert_eq!((s.ahead, s.behind), (3, 2), "{b:?}");
    }
}

// A fork past its expiry is listed as expired.
// @tg: verifies:: [[openspec:memory-fork#Forks are listed with their state#Expired fork]] {level: integration}
#[test]
fn an_expired_fork_is_listed_as_expired() {
    for b in backends() {
        let (d, p) = tmp("a.db");
        let db = make(&p, b);
        db.fork(
            d.path().join("f.db"),
            &ForkOptions {
                expires_in: Some(std::time::Duration::from_millis(1)),
                ..ForkOptions::default()
            },
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(db.forks().unwrap()[0].state, ForkState::Expired, "{b:?}");
    }
}

// Deleting a fork with unmerged work needs force and writes nothing.
// @tg: verifies:: [[openspec:memory-fork#Discard protects unmerged work#Unmerged work is kept]] {level: integration}
#[test]
fn unmerged_work_is_kept() {
    for b in backends() {
        let (d, p) = tmp("a.db");
        let db = make(&p, b);
        let info = forked(&db, d.path(), "f.db", None);
        {
            let child = Db::open(&info.path, OpenOptions::default()).unwrap();
            put(&child, "x", "p", "o");
            put(&child, "y", "p", "o");
        }
        let opts = DiscardOptions {
            delete_file: true,
            path: Some(info.path.clone()),
            force: false,
        };
        let r = db.discard_fork(&info.uuid, &opts);
        assert!(
            matches!(r, Err(Error::ForkHasUnmergedWork { ahead: 2, .. })),
            "{b:?}: {r:?}"
        );
        assert!(info.path.exists());
        assert_eq!(db.forks().unwrap()[0].state, ForkState::Active);
        db.discard_fork(
            &info.uuid,
            &DiscardOptions {
                force: true,
                ..opts
            },
        )
        .unwrap();
        assert!(!info.path.exists());
        assert_eq!(db.forks().unwrap()[0].state, ForkState::Discarded);
    }
}

// A plain file copy is not a fork.
// @tg: verifies:: [[openspec:memory-fork#Same identity is refused#Plain file copy]] {level: integration}
#[test]
fn a_plain_copy_is_refused_as_the_same_identity() {
    let (d, p) = tmp("a.db");
    let uuid = {
        let db = make(&p, Backend::Sqlite);
        put(&db, "a", "p", "o");
        db.identity().unwrap().uuid
    };
    let copy = d.path().join("copy.db");
    std::fs::copy(&p, &copy).unwrap();
    let db = Db::open(&p, OpenOptions::default()).unwrap();
    let other = Db::open(&copy, OpenOptions::default()).unwrap();
    match db.fork_status(&other) {
        Err(Error::SameIdentity { uuid: u }) => assert_eq!(u, uuid),
        r => panic!("{r:?}"),
    }
}

// A fork whose parent never recorded it is refused as unknown.
// @tg: verifies:: [[openspec:memory-fork#Fork creates a copy with a new identity#Interrupted fork leaves no impostor]] {level: integration}
// (crash between the child identity and the parent record)
#[test]
fn a_fork_the_parent_never_recorded_is_unknown() {
    for b in backends() {
        let (d, p) = tmp("a.db");
        {
            make(&p, b);
        }
        // the parent as it was before the fork: same identity, no record
        let before = d.path().join("before.db");
        std::fs::copy(&p, &before).unwrap();
        let info = {
            let db = Db::open(&p, OpenOptions::default()).unwrap();
            forked(&db, d.path(), "f.db", None)
        };
        let stale = Db::open(&before, OpenOptions::default()).unwrap();
        {
            let child = Db::open(&info.path, OpenOptions::default()).unwrap();
            assert!(
                matches!(stale.fork_status(&child), Err(Error::UnknownFork { .. })),
                "{b:?}"
            );
        } // closed: redb holds an exclusive lock on an open file
        let scan = stale.scan_forks(d.path()).unwrap();
        assert!(
            scan.iter()
                .any(|f| f.uuid == info.uuid && f.entry.is_none()),
            "{b:?}: orphan reported"
        );
        let live = Db::open(&p, OpenOptions::default()).unwrap();
        assert!(live
            .scan_forks(d.path())
            .unwrap()
            .iter()
            .all(|f| f.entry.is_some()));
    }
}

// A larger file, a writer and an old read snapshot: the fork is whole or absent.
// @tg: verifies:: [[openspec:memory-fork#Fork creates a copy with a new identity#Fork under a write load]] {level: integration}
// (10^4 statements)
#[test]
fn a_large_file_forks_whole_under_load() {
    let (d, p) = tmp("a.db");
    let db = std::sync::Arc::new(make(&p, Backend::Sqlite));
    db.transact(TxOptions::default(), |tx| {
        for i in 0..10_000 {
            tx.assert(v(&format!("s{i}")), v("p"), v("o"), Valid::ALWAYS)?;
        }
        Ok(())
    })
    .unwrap();
    let writer = {
        let db = db.clone();
        std::thread::spawn(move || {
            for i in 0..30 {
                put(&db, &format!("w{i}"), "p", "o");
            }
        })
    };
    let snapshot = db.now();
    let _ = snapshot.triples(None, None, None).unwrap();
    let r = db.fork(
        d.path().join("f.db"),
        &ForkOptions {
            timeout: std::time::Duration::from_secs(20),
            ..ForkOptions::default()
        },
    );
    writer.join().unwrap();
    match r {
        Ok(info) => {
            let child = Db::open(&info.path, OpenOptions::default()).unwrap();
            assert_eq!(child.last_t().unwrap(), info.fork_t);
            assert_eq!(live(&child).len() as u64, 10_000 + info.fork_t - 1);
        }
        Err(Error::ForkFailed { .. }) => assert!(!d.path().join("f.db").exists()),
        Err(e) => panic!("{e}"),
    }
}
