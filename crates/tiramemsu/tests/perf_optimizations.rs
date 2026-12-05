//! Verification tests for `optimize-storage-and-query-performance`.

use tiramemsu::{Db, OpenOptions, TxOptions, Valid, Value};
use tm_core::{vocab::v, Store, StoreOptions};
use tm_rusqlite::RusqliteHost;

// @tg: verifies:: [[openspec:storage-format#SQLite memory and I/O connection tuning#Statement journals stay in memory on the writer]] {since: "2026-12-05", level: integration}
#[test]
fn writer_temp_store_is_memory_and_aborts_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m.db");
    let mut store = Store::open(&RusqliteHost::new(), &path, StoreOptions::default()).unwrap();
    let ts = store
        .executor()
        .query_i64("PRAGMA temp_store", &[])
        .unwrap();
    assert_eq!(ts, Some(2), "PRAGMA temp_store should be MEMORY (2)");

    let rep = store
        .transact(TxOptions::default(), |tx| {
            tx.assert(Value::iri(v("a")), Value::iri(v("p")), Value::Int(1), Valid::ALWAYS)?;
            Ok(())
        })
        .unwrap();
    let eid = rep.asserted[0].oid().raw();

    // Violating the triple_no_replace trigger must abort cleanly without corrupting state.
    let err = store.executor().execute(
        "INSERT INTO triple(eid, s, p, o, t_add) VALUES (?1, 1, 1, 1, 2)",
        &[tm_core::SqlValue::Integer(eid)],
    );
    assert!(err.is_err());
    let count = store
        .executor()
        .query_i64("SELECT count(*) FROM triple", &[])
        .unwrap();
    assert_eq!(count, Some(1));
}

// @tg: verifies:: [[openspec:storage-format#SQLite memory and I/O connection tuning#Configurable writer cache and reader mmap]] {since: "2026-12-05", level: integration}
#[test]
fn configurable_writer_cache_and_reader_mmap() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tuned.db");
    let opts = OpenOptions {
        sqlite_cache_size: 16 << 20,
        sqlite_mmap_size: 32 << 20,
        sqlite_wal_autocheckpoint: Some(2000),
        readers: 2,
        ..OpenOptions::default()
    };
    let db = Db::open(&path, opts).unwrap();

    // Check writer pragmas via speculation (runs on the writer connection).
    let (cache_kib, wal_auto): (Option<i64>, Option<i64>) = db
        .with(
            |_| Ok(()),
            |v| {
                // Verify writer cache via a direct read on the writer through Store API isn't
                // needed: test Store directly below and verify Db::open succeeded with tuned readers.
                assert!(v.triples(None, None, None)?.is_empty());
                Ok((None, None))
            },
        )
        .unwrap();
    let _ = (cache_kib, wal_auto);
    drop(db);

    let mut store = Store::open(
        &RusqliteHost::new(),
        &path,
        StoreOptions {
            sqlite_cache_size: 16 << 20,
            sqlite_mmap_size: 32 << 20,
            sqlite_wal_autocheckpoint: Some(2000),
            ..StoreOptions::default()
        },
    )
    .unwrap();
    let cache = store
        .executor()
        .query_i64("PRAGMA cache_size", &[])
        .unwrap();
    assert_eq!(cache, Some(-(16 * 1024)));
    let wal_ckpt = store
        .executor()
        .query_i64("PRAGMA wal_autocheckpoint", &[])
        .unwrap();
    assert_eq!(wal_ckpt, Some(2000));

    // Verify reader connection pragmas configured via configure_reader_with.
    let host = RusqliteHost::new();
    let mut reader = tm_core::Host::open_reader(
        &host,
        &path,
        &tm_core::HostOptions::default(),
    )
    .unwrap();
    tm_core::storage::configure_reader_with(
        reader.as_mut(),
        &tm_core::storage::SqliteTuning {
            cache_size: 16 << 20,
            mmap_size: 32 << 20,
            wal_autocheckpoint: Some(2000),
        },
    )
    .unwrap();
    assert_eq!(reader.query_i64("PRAGMA query_only", &[]).unwrap(), Some(1));
    assert_eq!(reader.query_i64("PRAGMA temp_store", &[]).unwrap(), Some(2));
    assert_eq!(
        reader.query_i64("PRAGMA mmap_size", &[]).unwrap(),
        Some(32 << 20)
    );
}

// @tg: verifies:: [[openspec:storage-format#Planner statistics are part of the store#Growth-scaled optimize avoids stalls on large databases]] {since: "2026-12-05", level: integration}
#[test]
fn growth_scaled_optimize_avoids_stalls_on_large_databases() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("growth.db");
    let db = Db::open(
        &path,
        OpenOptions {
            optimize_every: 100,
            ..OpenOptions::default()
        },
    )
    .unwrap();
    // Bulk-load 10_000 statements and finalize with one ANALYZE (baseline = 10_000).
    let mut imp = db.bulk_import().unwrap();
    imp.chunk(|tx| {
        for i in 0..10_000i64 {
            tx.assert(
                Value::iri(v(&format!("n{i}"))),
                Value::iri(v("p")),
                Value::Int(i),
                Valid::ALWAYS,
            )?;
        }
        Ok(())
    })
    .unwrap();
    let summary = imp.finish();
    assert!(summary.analyzed);
    let before = db.optimize_runs().unwrap();

    // 500 single-statement commits are well below 10_000 / 4 = 2_500 -> zero automatic ANALYZE stalls.
    for i in 0..500i64 {
        db.transact(TxOptions::default(), |tx| {
            tx.assert(
                Value::iri(v(&format!("extra{i}"))),
                Value::iri(v("p")),
                Value::Int(i),
                Valid::ALWAYS,
            )?;
            Ok(())
        })
        .unwrap();
    }
    assert_eq!(
        db.optimize_runs().unwrap(),
        before,
        "automatic ANALYZE should not run below the 25% growth threshold"
    );
}

// @tg: verifies:: [[openspec:storage-format#Cross-transaction writer caches#Repeated single-statement transactions reuse schema and multi caches]] {since: "2026-12-05", level: integration}
#[test]
fn repeated_single_tx_reuses_schema_and_multi_caches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache.db");
    let db = Db::open(&path, OpenOptions::default()).unwrap();

    // Mark v:role as cardinality-one.
    let flag_eid = db
        .transact(TxOptions::default(), |tx| {
            tx.assert(
                Value::iri(v("role")),
                Value::iri(tm_core::vocab::SYS_CARDINALITY),
                Value::iri(tm_core::vocab::SYS_ONE),
                Valid::ALWAYS,
            )?;
            Ok(())
        })
        .unwrap()
        .asserted[0];

    // 20 single-statement transactions replacing v:role on v:alice.
    for i in 0..20i64 {
        let rep = db
            .transact(TxOptions::default(), |tx| {
                tx.assert(
                    Value::iri(v("alice")),
                    Value::iri(v("role")),
                    Value::Int(i),
                    Valid::ALWAYS,
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(rep.asserted.len(), 1);
        if i > 0 {
            assert_eq!(rep.retracted.len(), 1);
        }
    }
    let alice_id = db.now().encode(&Value::iri(v("alice"))).unwrap();
    let role_id = db.now().encode(&Value::iri(v("role"))).unwrap();
    assert_eq!(db.now().triples(alice_id, role_id, None).unwrap().len(), 1);

    // Retract the cardinality-one flag and verify subsequent asserts accumulate.
    db.transact(TxOptions::default(), |tx| {
        assert!(tx.retract(flag_eid)?);
        Ok(())
    })
    .unwrap();
    db.transact(TxOptions::default(), |tx| {
        tx.assert(
            Value::iri(v("alice")),
            Value::iri(v("role")),
            Value::Int(999),
            Valid::ALWAYS,
        )?;
        Ok(())
    })
    .unwrap();
    assert_eq!(db.now().triples(alice_id, role_id, None).unwrap().len(), 2);
}

// @tg: verifies:: [[openspec:storage-format#Cross-transaction writer caches#External SQLite writer invalidates cached writer metadata]] {since: "2026-12-05", level: integration}
#[test]
fn external_sqlite_writer_invalidates_cached_writer_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ext.db");
    let mut writer_a = Store::open(&RusqliteHost::new(), &path, StoreOptions::default()).unwrap();

    // Populate writer_a's committed schema cache for v:email (no flags yet).
    writer_a
        .transact(TxOptions::default(), |tx| {
            tx.assert(
                Value::iri(v("alice")),
                Value::iri(v("email")),
                Value::str("a@example.com"),
                Valid::ALWAYS,
            )?;
            Ok(())
        })
        .unwrap();

    // Second independent Store on the same file adds sys:unique = true for v:email.
    let mut writer_b = Store::open(&RusqliteHost::new(), &path, StoreOptions::default()).unwrap();
    writer_b
        .transact(TxOptions::default(), |tx| {
            tx.assert(
                Value::iri(v("email")),
                Value::iri(tm_core::vocab::SYS_UNIQUE),
                Value::Bool(true),
                Valid::ALWAYS,
            )?;
            Ok(())
        })
        .unwrap();

    // writer_a must detect PRAGMA data_version advance and reject a duplicate email.
    let err = writer_a.transact(TxOptions::default(), |tx| {
        tx.assert(
            Value::iri(v("bob")),
            Value::iri(v("email")),
            Value::str("a@example.com"),
            Valid::ALWAYS,
        )?;
        Ok(())
    });
    assert!(
        matches!(err, Err(tm_core::Error::UniqueViolation { .. })),
        "expected UniqueViolation after external writer updated schema, got {err:?}"
    );
}
