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
