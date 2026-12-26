//! Leases through the facade (OpenSpec change `add-volatile-leases`): exclusive,
//! expiring claims judged at the caller's instant, on every backend.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tiramemsu::*;

fn v(s: &str) -> Value {
    Value::iri(format!("urn:tiramemsu:v:{s}"))
}

/// The transaction clock runs far from the lease instants, so any answer that
/// depended on it would show.
fn open(path: &Path, backend: Backend) -> Db {
    Db::open(
        path,
        OpenOptions {
            backend,
            clock: Arc::new(ManualClock::new(9_000_000_000)),
            ..OpenOptions::default()
        },
    )
    .unwrap()
}

fn backends() -> Vec<Backend> {
    let mut out = vec![Backend::Sqlite];
    if cfg!(feature = "redb") {
        out.push(Backend::Redb);
    }
    out
}

fn each(test: impl Fn(&Db)) {
    for backend in backends() {
        let d = tempfile::tempdir().unwrap();
        let p: PathBuf = d.path().join("leases.db");
        test(&open(&p, backend));
    }
}

fn claim(db: &Db, holder: &str, at: i64, until: i64) -> LeaseClaim {
    let mut out = None;
    db.transact(TxOptions::default(), |tx| {
        out = Some(tx.claim_lease(v("msg61"), v("lease"), v(holder), at, until)?);
        Ok(())
    })
    .unwrap();
    out.unwrap()
}

fn id(db: &Db, name: &str) -> ObjectId {
    db.now().encode(&v(name)).unwrap().unwrap()
}

fn holder_at(db: &Db, at: i64) -> Option<ObjectId> {
    db.now()
        .lease(id(db, "msg61"), id(db, "lease"), at)
        .unwrap()
        .map(|l| l.holder)
}

// @tg: verifies:: [[openspec:volatile-state#Leases are exclusive while live#Competing claims]]
#[test]
fn leases_competing_claims() {
    each(|db| {
        let a = claim(db, "agent-a", 1_000, 31_000);
        let LeaseClaim::Granted(l) = a else {
            panic!("{a:?}")
        };
        assert_eq!((l.claimed_at, l.expires_at), (1_000, 31_000));
        let b = claim(db, "agent-b", 1_000, 31_000);
        let LeaseClaim::Held(h) = b else {
            panic!("{b:?}")
        };
        assert_eq!(h.holder, id(db, "agent-a"));
        assert_eq!(h.expires_at, 31_000);
        // the refused claim wrote nothing
        assert_eq!(holder_at(db, 1_000), Some(id(db, "agent-a")));
    });
}

// @tg: verifies:: [[openspec:volatile-state#Leases are exclusive while live#Renewal by the holder]]
#[test]
fn leases_renewal_by_the_holder() {
    each(|db| {
        claim(db, "agent-a", 1_000, 31_000);
        let r = claim(db, "agent-a", 20_000, 50_000);
        assert!(
            matches!(r, LeaseClaim::Granted(l) if l.expires_at == 50_000 && l.claimed_at == 20_000)
        );
        assert_eq!(holder_at(db, 40_000), Some(id(db, "agent-a")));
        assert!(matches!(
            claim(db, "agent-b", 40_000, 60_000),
            LeaseClaim::Held(_)
        ));
    });
}

// @tg: verifies:: [[openspec:volatile-state#Leases expire at the caller's instant#Takeover after expiry]]
#[test]
fn leases_takeover_after_expiry() {
    each(|db| {
        claim(db, "agent-a", 1_000, 31_000);
        // live while at < expires_at
        assert_eq!(holder_at(db, 30_999), Some(id(db, "agent-a")));
        assert_eq!(holder_at(db, 31_000), None);
        let b = claim(db, "agent-b", 31_000, 61_000);
        assert!(matches!(b, LeaseClaim::Granted(l) if l.holder == id(db, "agent-b")));
        assert_eq!(holder_at(db, 31_000), Some(id(db, "agent-b")));
        // the transaction clock (9e9 ms) played no part: an instant before every
        // claim still sees the latest claim's holder
        assert_eq!(holder_at(db, 0), Some(id(db, "agent-b")));
    });
}

// @tg: verifies:: [[openspec:volatile-state#Leases expire at the caller's instant#Expiry before the claim is refused]]
#[test]
fn leases_expiry_before_the_claim_is_refused() {
    each(|db| {
        for until in [1_000, 999] {
            let r = db.transact(TxOptions::default(), |tx| {
                tx.claim_lease(v("msg61"), v("lease"), v("agent-a"), 1_000, until)?;
                Ok(())
            });
            assert!(
                matches!(r, Err(Error::InvalidLease { at: 1_000, until: u }) if u == until),
                "{r:?}"
            );
        }
        assert!(db.now().leases(0).unwrap().is_empty());
    });
}

// @tg: verifies:: [[openspec:volatile-state#Leases are released by their holder and pruned after expiry#Release]]
#[test]
fn leases_release() {
    each(|db| {
        claim(db, "agent-a", 1_000, 31_000);
        let mut released = (true, false);
        db.transact(TxOptions::default(), |tx| {
            released.0 = tx.release_lease(v("msg61"), v("lease"), v("agent-b"))?;
            released.1 = tx.release_lease(v("msg61"), v("lease"), v("agent-a"))?;
            Ok(())
        })
        .unwrap();
        assert_eq!(released, (false, true));
        assert_eq!(holder_at(db, 1_000), None);
        assert!(matches!(
            claim(db, "agent-b", 2_000, 32_000),
            LeaseClaim::Granted(_)
        ));
    });
}

// @tg: verifies:: [[openspec:volatile-state#Leases are released by their holder and pruned after expiry#Prune expired leases]]
#[test]
fn leases_prune_expired_leases() {
    each(|db| {
        db.transact(TxOptions::default(), |tx| {
            tx.claim_lease(v("m1"), v("lease"), v("agent-a"), 0, 10_000)?;
            tx.claim_lease(v("m2"), v("lease"), v("agent-a"), 0, 20_000)?;
            tx.claim_lease(v("m3"), v("lease"), v("agent-b"), 0, 30_000)?;
            Ok(())
        })
        .unwrap();
        assert_eq!(db.now().leases(15_000).unwrap().len(), 2);
        let mut pruned = 0;
        db.transact(TxOptions::default(), |tx| {
            pruned = tx.prune_leases(20_000)?;
            Ok(())
        })
        .unwrap();
        assert_eq!(pruned, 2);
        let left = db.now().leases(0).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].0, id(db, "m3"));
    });
}

// @tg: verifies:: [[openspec:volatile-state#Leases are not statements#No statement and no history]]
#[test]
fn leases_no_statement_and_no_history() {
    each(|db| {
        let before = db.now().events_since(0).unwrap().len();
        claim(db, "agent-a", 1_000, 31_000);
        let (s, k) = (id(db, "msg61"), id(db, "lease"));
        let now = db.now();
        assert!(now.triples(Some(s), Some(k), None).unwrap().is_empty());
        // not a volatile value either: a property read finds nothing
        assert!(now.values(s, k).unwrap().is_empty());
        assert_eq!(now.events_since(0).unwrap().len(), before);
        // absent under time travel, like a volatile value
        let last = TimeRef::Tx(db.summary().unwrap().transactions);
        assert_eq!(db.as_of(last).lease(s, k, 1_000).unwrap(), None);
        assert!(db.history().leases(1_000).unwrap().is_empty());
    });
}

// @tg: verifies:: [[openspec:volatile-state#Leases are not statements#Failed transaction discards the claim]]
#[test]
fn leases_failed_transaction_discards_the_claim() {
    each(|db| {
        let r = db.transact(TxOptions::default(), |tx| {
            tx.claim_lease(v("msg61"), v("lease"), v("agent-a"), 1_000, 31_000)?;
            Err(Error::Cancelled)
        });
        assert!(r.is_err());
        assert!(db.now().leases(1_000).unwrap().is_empty());
    });
}

// @tg: verifies:: [[openspec:storage-format#Format 10 adds the lease table#Format 9 file migrates]]
#[test]
fn leases_format_9_file_migrates() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("old.db");
    drop(open(&p, Backend::Sqlite));
    {
        let raw = rusqlite::Connection::open(&p).unwrap();
        raw.execute_batch(
            "DROP TABLE lease; UPDATE meta SET value = 9 WHERE key = 'format_version';",
        )
        .unwrap();
    }
    let db = open(&p, Backend::Sqlite);
    assert!(matches!(
        claim(&db, "agent-a", 1_000, 31_000),
        LeaseClaim::Granted(_)
    ));
    drop(db);
    let raw = rusqlite::Connection::open(&p).unwrap();
    let v: i64 = raw
        .query_row(
            "SELECT value FROM meta WHERE key = 'format_version'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(v, 10);
}

// Converting between backends carries leases unchanged.
#[cfg(feature = "redb")]
#[test]
fn leases_survive_convert() {
    let d = tempfile::tempdir().unwrap();
    let (src, dst) = (d.path().join("a.db"), d.path().join("b.redb"));
    {
        let db = open(&src, Backend::Sqlite);
        claim(&db, "agent-a", 1_000, 31_000);
    }
    tiramemsu::convert(&src, &dst, Backend::Redb).unwrap();
    let db = open(&dst, Backend::Redb);
    let l = db
        .now()
        .lease(id(&db, "msg61"), id(&db, "lease"), 1_000)
        .unwrap()
        .unwrap();
    assert_eq!(
        (l.holder, l.claimed_at, l.expires_at),
        (id(&db, "agent-a"), 1_000, 31_000)
    );
}
