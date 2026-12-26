//! Verification tests for `optimize-storage-and-query-performance`.
#![cfg(all(feature = "sparql", feature = "cypher"))]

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
            tx.assert(
                Value::iri(v("a")),
                Value::iri(v("p")),
                Value::Int(1),
                Valid::ALWAYS,
            )?;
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
    let mut reader =
        tm_core::Host::open_reader(&host, &path, &tm_core::HostOptions::default()).unwrap();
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

// @tg: verifies:: [[openspec:sql-execution#Empty-volatile Cypher pattern simplification#Cypher property query with no volatile rows compiles without UNION ALL]] {since: "2026-12-05", level: integration}
#[test]
fn cypher_property_with_no_volatile_compiles_without_union_all() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path().join("cypher_novol.db"), OpenOptions::default()).unwrap();
    db.transact(TxOptions::default(), |tx| {
        tx.assert(
            Value::iri(v("u7")),
            Value::iri(v("name")),
            Value::str("User 7"),
            Valid::ALWAYS,
        )?;
        tx.assert(
            Value::iri(v("u7")),
            Value::iri(v("follows")),
            Value::iri(v("u8")),
            Valid::ALWAYS,
        )?;
        tx.assert(
            Value::iri(v("u8")),
            Value::iri(v("name")),
            Value::str("User 8"),
            Valid::ALWAYS,
        )?;
        Ok(())
    })
    .unwrap();

    let b = tiramemsu::ir::builder::IrBuilder::cypher();
    let mut t1 = b.triple("?u", "v:name", "\"User 7\"");
    if let tiramemsu::ir::Op::Triple(ref mut tp) = t1 {
        tp.include_volatile = true;
    }
    let t2 = b.triple("?u", "v:follows", "?f");
    let mut t3 = b.triple("?f", "v:name", "?fn");
    if let tiramemsu::ir::Op::Triple(ref mut tp) = t3 {
        tp.include_volatile = true;
    }
    let ir_q = b.query(tiramemsu::ir::Op::join(vec![t1, t2, t3]).project(&["fn"]));
    let ex = db
        .now()
        .explain_ir(&ir_q, &tiramemsu::ir::Params::new())
        .unwrap();
    let sql = ex.sql.as_deref().unwrap_or("");
    assert!(
        !sql.contains("UNION ALL"),
        "expected no UNION ALL over empty volatile table, got SQL:\n{sql}"
    );
    let q = "MATCH (u {name: 'User 7'})-[:follows]->(f) RETURN f.name AS f";
    let rows = db.now().cypher(q, &Default::default()).unwrap();
    assert_eq!(rows.rows.len(), 1);
}

// @tg: verifies:: [[openspec:sql-execution#Empty-volatile Cypher pattern simplification#Cypher property query still resolves volatile fallback when present]] {since: "2026-12-05", level: integration}
#[test]
fn cypher_property_resolves_volatile_fallback_when_present() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path().join("cypher_vol.db"), OpenOptions::default()).unwrap();
    db.transact(TxOptions::default(), |tx| {
        tx.assert(
            Value::iri(v("u1")),
            Value::iri(v("follows")),
            Value::iri(v("u2")),
            Valid::ALWAYS,
        )?;
        tx.set_volatile(
            Value::iri(v("u2")),
            Value::iri(v("name")),
            Value::str("VolUser"),
        )?;
        Ok(())
    })
    .unwrap();

    let q = "MATCH (u)-[:follows]->(f) RETURN f.name AS name";
    let res = db.now().cypher(q, &Default::default()).unwrap();
    assert_eq!(res.rows.len(), 1);
    assert_eq!(
        res.rows[0][0],
        tiramemsu::CypherValue::String("VolUser".into())
    );

    // Asserting a live statement shadows the volatile value.
    db.transact(TxOptions::default(), |tx| {
        tx.assert(
            Value::iri(v("u2")),
            Value::iri(v("name")),
            Value::str("StoredUser"),
            Valid::ALWAYS,
        )?;
        Ok(())
    })
    .unwrap();
    let res2 = db.now().cypher(q, &Default::default()).unwrap();
    assert_eq!(res2.rows.len(), 1);
    assert_eq!(
        res2.rows[0][0],
        tiramemsu::CypherValue::String("StoredUser".into())
    );
}

// @tg: verifies:: [[openspec:sql-execution#Per-bind re-preparation avoidance on SQLite#Repeated point and 2-hop queries reuse compiled bytecode]] {since: "2026-12-05", level: integration}
#[test]
fn repeated_point_and_two_hop_queries_keep_bound_params_and_exact_results() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path().join("qpsg.db"), OpenOptions::default()).unwrap();
    db.transact(TxOptions::default(), |tx| {
        for i in 0..100i64 {
            let u = Value::iri(v(&format!("u{i}")));
            let m = Value::iri(v(&format!("m{i}")));
            let o = Value::iri(v(&format!("o{i}")));
            tx.assert(&u, Value::iri(v("follows")), &m, Valid::ALWAYS)?;
            tx.assert(&m, Value::iri(v("likes")), &o, Valid::ALWAYS)?;
        }
        Ok(())
    })
    .unwrap();
    db.optimize().unwrap();

    for i in 0..100i64 {
        let q = format!(
            "SELECT ?o WHERE {{ <{}> <{}> ?m . ?m <{}> ?o }}",
            v(&format!("u{i}")),
            v("follows"),
            v("likes")
        );
        if i == 0 {
            let ex = db.now().explain_sparql(&q).unwrap();
            let sql = ex.sql.as_deref().unwrap();
            assert!(!sql.contains("u0") && !sql.contains("follows"));
        }
        let res = db.now().sparql(&q).unwrap();
        assert_eq!(res.solutions().unwrap().rows.len(), 1);
    }
}

// @tg: verifies:: [[openspec:sql-execution#Concurrent shared term and encoding caches#Positive encoding cache never serves stale misses]] {since: "2026-12-05", level: integration}
#[test]
fn positive_encoding_cache_never_serves_stale_misses() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path().join("pos_cache.db"), OpenOptions::default()).unwrap();
    let q = format!("SELECT ?o WHERE {{ <{}> <{}> ?o }}", v("future"), v("rel"));

    // First query sees a miss (IRI does not exist yet).
    let r1 = db.now().sparql(&q).unwrap();
    assert!(r1.solutions().unwrap().rows.is_empty());

    // Now assert the IRI and re-run the exact same query.
    db.transact(TxOptions::default(), |tx| {
        tx.assert(
            Value::iri(v("future")),
            Value::iri(v("rel")),
            Value::Int(42),
            Valid::ALWAYS,
        )?;
        Ok(())
    })
    .unwrap();
    let r2 = db.now().sparql(&q).unwrap();
    assert_eq!(r2.solutions().unwrap().rows.len(), 1);
}

// @tg: verifies:: [[openspec:sql-execution#Concurrent shared term and encoding caches#Concurrent readers decode without single-mutex stall]] {since: "2026-12-05", level: integration}
#[test]
fn concurrent_readers_decode_consistently_across_8_threads() {
    let dir = tempfile::tempdir().unwrap();
    let db =
        std::sync::Arc::new(Db::open(dir.path().join("conc.db"), OpenOptions::default()).unwrap());
    db.transact(TxOptions::default(), |tx| {
        for i in 0..64i64 {
            let u = Value::iri(v(&format!("u{i}")));
            let m = Value::iri(v(&format!("m{i}")));
            let o = Value::iri(v(&format!("o{i}")));
            tx.assert(&u, Value::iri(v("follows")), &m, Valid::ALWAYS)?;
            tx.assert(&m, Value::iri(v("likes")), &o, Valid::ALWAYS)?;
        }
        Ok(())
    })
    .unwrap();

    std::thread::scope(|sc| {
        let mut handles = Vec::new();
        for tid in 0..8usize {
            let db = db.clone();
            handles.push(sc.spawn(move || {
                for step in 0..32i64 {
                    let i = (tid as i64 * 7 + step) % 64;
                    let q = format!(
                        "SELECT ?o WHERE {{ <{}> <{}> ?m . ?m <{}> ?o }}",
                        v(&format!("u{i}")),
                        v("follows"),
                        v("likes")
                    );
                    let s = db.now().sparql(&q).unwrap();
                    let sol = s.solutions().unwrap();
                    assert_eq!(sol.rows.len(), 1);
                    assert_eq!(sol.rows[0][0], Some(Value::iri(v(&format!("o{i}")))));
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
    });
}

// @tg: verifies:: [[openspec:redb-storage#Lazy table opening and single snapshot per query#Read-only point lookup does not open unused tables]] {since: "2026-12-05", level: integration}
#[cfg(feature = "redb")]
#[test]
fn redb_read_point_lookup_opens_only_touched_tables() {
    use tm_redb::{RedbOptions, RedbStore};
    use tm_store::{Pattern, ReadStore, Scope};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lazy.redb");
    let db = Db::open(
        &path,
        OpenOptions {
            backend: tiramemsu::Backend::Redb,
            ..OpenOptions::default()
        },
    )
    .unwrap();
    db.transact(TxOptions::default(), |tx| {
        tx.assert(
            Value::iri(v("alice")),
            Value::iri(v("role")),
            Value::str("architect"),
            Valid::ALWAYS,
        )?;
        Ok(())
    })
    .unwrap();
    let alice = db.now().encode(&Value::iri(v("alice"))).unwrap().unwrap();
    let role = db.now().encode(&Value::iri(v("role"))).unwrap().unwrap();
    drop(db);

    let store = RedbStore::open(&path, RedbOptions::default()).unwrap();
    let rd = store.open_read().unwrap();
    assert_eq!(rd.opened_table_count(), 0);

    let pat = Pattern::new(Some(alice.raw()), Some(role.raw()), None);
    let rows: Vec<_> = rd
        .scan(pat, Scope::Live)
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(
        rd.opened_table_count() <= 3,
        "point lookup opened too many tables: {}",
        rd.opened_table_count()
    );

    // Compare against full scan in a fresh snapshot.
    let rd2 = store.open_read().unwrap();
    let all: Vec<_> = rd2
        .scan(Pattern::ANY, Scope::Live)
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let matched: Vec<_> = all
        .into_iter()
        .filter(|r| r.s == alice.raw() && r.p == role.raw())
        .collect();
    assert_eq!(rows, matched);
}

// @tg: verifies:: [[openspec:redb-storage#Lazy table opening and single snapshot per query#Query settings and execution share one snapshot]] {since: "2026-12-05", level: integration}
#[cfg(feature = "redb")]
#[test]
fn redb_sparql_settings_and_execution_share_single_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("snap.redb");
    let db = std::sync::Arc::new(
        Db::open(
            &path,
            OpenOptions {
                backend: tiramemsu::Backend::Redb,
                ..OpenOptions::default()
            },
        )
        .unwrap(),
    );
    let sys = |n: &str| Value::iri(format!("{}{n}", tm_core::vocab::SYS));
    let mut prev_eids = Vec::new();
    let rep0 = db
        .transact(TxOptions::default(), |tx| {
            let entry = tx.new_node()?;
            let e1 = tx
                .assert(
                    Value::iri(tm_core::vocab::SYS_DB),
                    sys("prefix"),
                    entry,
                    Valid::ALWAYS,
                )?
                .eid();
            let e2 = tx
                .assert(entry, sys("prefixName"), Value::str("ex"), Valid::ALWAYS)?
                .eid();
            let e3 = tx
                .assert(
                    entry,
                    sys("prefixIri"),
                    Value::iri("http://example.org/v1/"),
                    Valid::ALWAYS,
                )?
                .eid();
            let e4 = tx
                .assert(
                    Value::iri("http://example.org/v1/alice"),
                    Value::iri("http://example.org/v1/tag"),
                    Value::str("v1"),
                    Valid::ALWAYS,
                )?
                .eid();
            prev_eids.extend([e1, e2, e3, e4]);
            Ok(())
        })
        .unwrap();
    assert_eq!(rep0.asserted.len(), 4);

    // Writer atomically switches the prefix `ex:` to v2..v25 and swaps the matching fact.
    // Every concurrent SPARQL query using `ex:` MUST see either both old or both new
    // (never old prefix with new-only data or new prefix with old-only data).
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    std::thread::scope(|sc| {
        let w_db = db.clone();
        let w_stop = stop.clone();
        let writer = sc.spawn(move || {
            let mut cur_eids = prev_eids;
            for step in 2..=25u32 {
                let ns = format!("http://example.org/v{step}/");
                let mut next_eids = Vec::new();
                w_db.transact(TxOptions::default(), |tx| {
                    for &eid in &cur_eids {
                        tx.retract(eid)?;
                    }
                    let entry = tx.new_node()?;
                    let e1 = tx
                        .assert(
                            Value::iri(tm_core::vocab::SYS_DB),
                            sys("prefix"),
                            entry,
                            Valid::ALWAYS,
                        )?
                        .eid();
                    let e2 = tx
                        .assert(entry, sys("prefixName"), Value::str("ex"), Valid::ALWAYS)?
                        .eid();
                    let e3 = tx
                        .assert(
                            entry,
                            sys("prefixIri"),
                            Value::iri(ns.clone()),
                            Valid::ALWAYS,
                        )?
                        .eid();
                    let e4 = tx
                        .assert(
                            Value::iri(format!("{ns}alice")),
                            Value::iri(format!("{ns}tag")),
                            Value::str(format!("v{step}")),
                            Valid::ALWAYS,
                        )?
                        .eid();
                    next_eids.extend([e1, e2, e3, e4]);
                    Ok(())
                })
                .unwrap();
                cur_eids = next_eids;
            }
            w_stop.store(true, std::sync::atomic::Ordering::Release);
        });

        let r_db = db.clone();
        let r_stop = stop.clone();
        let reader = sc.spawn(move || {
            let mut reads = 0usize;
            while !r_stop.load(std::sync::atomic::Ordering::Acquire) || reads < 50 {
                let res = r_db
                    .now()
                    .sparql("SELECT ?t WHERE { ex:alice ex:tag ?t }")
                    .unwrap();
                let sol = res.solutions().unwrap();
                assert_eq!(
                    sol.rows.len(),
                    1,
                    "prefix setting and graph data came from different redb snapshots!"
                );
                reads += 1;
                if reads >= 500 {
                    break;
                }
            }
        });

        writer.join().unwrap();
        reader.join().unwrap();
    });
}

// @tg: verifies:: [[openspec:redb-storage#Held write tables and allocation-free keys#Callback scan and fast count match full scan]] {since: "2026-12-05", level: integration}
#[cfg(feature = "redb")]
#[test]
fn redb_scan_each_and_count_match_scan_across_all_bound_masks() {
    use std::ops::ControlFlow;
    use tm_redb::{RedbOptions, RedbStore};
    use tm_store::{Pattern, ReadStore, Scope};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("masks.redb");
    let db = Db::open(
        &path,
        OpenOptions {
            backend: tiramemsu::Backend::Redb,
            ..OpenOptions::default()
        },
    )
    .unwrap();
    let mut eids = Vec::new();
    db.transact(TxOptions::default(), |tx| {
        for s in ["a", "b"] {
            for p in ["p", "q"] {
                for o in ["x", "y"] {
                    let e = tx
                        .assert(
                            Value::iri(v(s)),
                            Value::iri(v(p)),
                            Value::iri(v(o)),
                            Valid::ALWAYS,
                        )?
                        .eid();
                    eids.push(e);
                }
            }
        }
        Ok(())
    })
    .unwrap();
    // Retract half the rows so Live and All scopes differ.
    db.transact(TxOptions::default(), |tx| {
        for &e in eids.iter().step_by(2) {
            tx.retract(e)?;
        }
        Ok(())
    })
    .unwrap();
    let sa = db.now().encode(&Value::iri(v("a"))).unwrap().unwrap().raw();
    let pp = db.now().encode(&Value::iri(v("p"))).unwrap().unwrap().raw();
    let ox = db.now().encode(&Value::iri(v("x"))).unwrap().unwrap().raw();
    drop(db);

    let store = RedbStore::open(&path, RedbOptions::default()).unwrap();
    let rd = store.open_read().unwrap();
    for scope in [Scope::Live, Scope::All] {
        for mask in 0..8u8 {
            let pat = Pattern::new(
                (mask & 1 != 0).then_some(sa),
                (mask & 2 != 0).then_some(pp),
                (mask & 4 != 0).then_some(ox),
            );
            let via_scan: Vec<_> = rd
                .scan(pat, scope)
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            let mut via_each = Vec::new();
            rd.scan_each(pat, scope, &mut |r| {
                via_each.push(*r);
                Ok(ControlFlow::Continue(()))
            })
            .unwrap();
            assert_eq!(
                via_each, via_scan,
                "scan_each mismatch for {scope:?} {pat:?}"
            );
            assert_eq!(
                rd.count(pat, scope, u64::MAX).unwrap(),
                via_scan.len() as u64,
                "count mismatch for {scope:?} {pat:?}"
            );
            assert_eq!(
                rd.count(pat, scope, 2).unwrap(),
                (via_scan.len() as u64).min(2),
                "capped count mismatch for {scope:?} {pat:?}"
            );
        }
    }
}

// @tg: verifies:: [[openspec:redb-storage#Exact predicate statistics#Statistics are visible inside the writing transaction]] {since: "2026-12-05", level: integration}
#[cfg(feature = "redb")]
#[test]
fn redb_buffered_predicate_stats_visible_inside_writing_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stats_tx.redb");
    let db = Db::open(
        &path,
        OpenOptions {
            backend: tiramemsu::Backend::Redb,
            ..OpenOptions::default()
        },
    )
    .unwrap();

    let mut in_tx_stats = None;
    let mut p_raw = 0i64;
    db.transact(TxOptions::default(), |tx| {
        let p = tx.encode(Value::iri(v("p")))?;
        p_raw = p.raw();
        tx.assert(Value::iri(v("a")), p, Value::Int(1), Valid::ALWAYS)?;
        let e2 = tx
            .assert(Value::iri(v("b")), p, Value::Int(1), Valid::ALWAYS)?
            .eid();
        let _ = tx.read_store(&mut |s: &dyn tm_store::ReadStore| {
            in_tx_stats = s.predicate_stats(p_raw)?;
            Ok(())
        });
        tx.retract(e2)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(in_tx_stats, Some((2, 2, 1)));

    // Verify committed state has 1 live, 1 distinct subject, 1 distinct object.
    drop(db);
    let store = tm_redb::RedbStore::open(&path, tm_redb::RedbOptions::default()).unwrap();
    let rd = store.open_read().unwrap();
    assert_eq!(rd.predicate_stats(p_raw).unwrap(), (1, 1, 1));
}

// @tg: verifies:: [[openspec:redb-storage#Held write tables and allocation-free keys#Scoped write matches transaction oracle]] {since: "2026-12-05", level: integration}
#[cfg(feature = "redb")]
#[test]
fn redb_scoped_write_matches_sqlite_on_mixed_history() {
    let dir = tempfile::tempdir().unwrap();
    let sql_db = Db::open(dir.path().join("sql.db"), OpenOptions::default()).unwrap();
    let redb_db = Db::open(
        dir.path().join("redb.redb"),
        OpenOptions {
            backend: tiramemsu::Backend::Redb,
            ..OpenOptions::default()
        },
    )
    .unwrap();

    let run = |db: &Db| -> Vec<tiramemsu::TxReport> {
        let mut reps = Vec::new();
        reps.push(
            db.transact(TxOptions::default(), |tx| {
                tx.assert(
                    Value::iri(v("role")),
                    Value::iri(tm_core::vocab::SYS_CARDINALITY),
                    Value::iri(tm_core::vocab::SYS_ONE),
                    Valid::ALWAYS,
                )?;
                let e1 = tx
                    .assert(
                        Value::iri(v("a")),
                        Value::iri(v("role")),
                        Value::str("eng"),
                        Valid::ALWAYS,
                    )?
                    .eid();
                tx.assert(
                    e1,
                    Value::iri(v("note")),
                    Value::str("initial"),
                    Valid::ALWAYS,
                )?;
                tx.set_volatile(Value::iri(v("a")), Value::iri(v("mood")), Value::str("ok"))?;
                Ok(())
            })
            .unwrap(),
        );
        let e1 = reps[0].asserted[1];
        reps.push(
            db.transact(TxOptions::default(), |tx| {
                tx.supersede(e1, tiramemsu::Patch::object(Value::str("lead")))?;
                Ok(())
            })
            .unwrap(),
        );
        reps.push(
            db.transact(TxOptions::default(), |tx| {
                tx.assert(
                    Value::iri(v("a")),
                    Value::iri(v("role")),
                    Value::str("staff"),
                    Valid::ALWAYS,
                )?;
                Ok(())
            })
            .unwrap(),
        );
        reps
    };

    let r_sql = run(&sql_db);
    let r_redb = run(&redb_db);
    assert_eq!(r_sql.len(), r_redb.len());
    for (a, b) in r_sql.iter().zip(&r_redb) {
        assert_eq!(a.asserted.len(), b.asserted.len());
        assert_eq!(a.retracted.len(), b.retracted.len());
        assert_eq!(a.superseded.len(), b.superseded.len());
    }
    assert_eq!(
        sql_db.now().triples(None, None, None).unwrap().len(),
        redb_db.now().triples(None, None, None).unwrap().len()
    );
}

// @tg: verifies:: [[openspec:native-query-execution#Zero-overhead execution without explain formatting#Count query performs zero dictionary lookups during execution]] {since: "2026-12-05", level: integration}
#[cfg(all(feature = "redb", feature = "sparql"))]
#[test]
fn native_count_query_performs_zero_dictionary_lookups() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tm_core::store::{
        EmbeddingRow, Pattern, ReadStore, RowIter, Scope, StmtRow, TermRow, TextDoc, VolatileRow,
    };
    use tm_core::term::TermKey;
    use tm_core::{LineageRow, Role};
    use tm_redb::{RedbOptions, RedbStore};

    struct CountingStore<'a> {
        inner: &'a dyn ReadStore,
        term_calls: AtomicUsize,
    }
    impl ReadStore for CountingStore<'_> {
        fn meta(&self, key: &str) -> tm_core::Result<Option<i64>> {
            self.inner.meta(key)
        }
        fn term(&self, id: i64) -> tm_core::Result<Option<TermRow>> {
            self.term_calls.fetch_add(1, Ordering::Relaxed);
            self.inner.term(id)
        }
        fn term_id(&self, key: &TermKey) -> tm_core::Result<Option<i64>> {
            self.inner.term_id(key)
        }
        fn tx_instant(&self, t: i64) -> tm_core::Result<Option<i64>> {
            self.inner.tx_instant(t)
        }
        fn tx_at_or_before(&self, instant: i64) -> tm_core::Result<i64> {
            self.inner.tx_at_or_before(instant)
        }
        fn statement(&self, eid: i64) -> tm_core::Result<Option<StmtRow>> {
            self.inner.statement(eid)
        }
        fn scan(&self, pat: Pattern, scope: Scope) -> tm_core::Result<RowIter<'_>> {
            self.inner.scan(pat, scope)
        }
        fn scan_each(
            &self,
            pat: Pattern,
            scope: Scope,
            f: &mut dyn FnMut(&StmtRow) -> tm_core::Result<std::ops::ControlFlow<()>>,
        ) -> tm_core::Result<()> {
            self.inner.scan_each(pat, scope, f)
        }
        fn count(&self, pat: Pattern, scope: Scope, cap: u64) -> tm_core::Result<u64> {
            self.inner.count(pat, scope, cap)
        }
        fn term_count(&self) -> tm_core::Result<Option<u64>> {
            self.inner.term_count()
        }
        fn predicate_stats(&self, p: i64) -> tm_core::Result<Option<(u64, u64, u64)>> {
            self.inner.predicate_stats(p)
        }
        fn access_path(&self, pat: Pattern, scope: Scope) -> Option<String> {
            self.inner.access_path(pat, scope)
        }
        fn added_since(&self, t: i64) -> tm_core::Result<RowIter<'_>> {
            self.inner.added_since(t)
        }
        fn retracted_since(&self, t: i64) -> tm_core::Result<RowIter<'_>> {
            self.inner.retracted_since(t)
        }
        fn pred_multi(&self, p: i64) -> tm_core::Result<bool> {
            self.inner.pred_multi(p)
        }
        fn pred_multi_all(&self) -> tm_core::Result<Vec<i64>> {
            self.inner.pred_multi_all()
        }
        fn volatile(&self, s: i64, key: i64) -> tm_core::Result<Option<VolatileRow>> {
            self.inner.volatile(s, key)
        }
        fn volatile_all(&self) -> tm_core::Result<Vec<(i64, i64, VolatileRow)>> {
            self.inner.volatile_all()
        }
        fn lease(&self, s: i64, key: i64) -> tm_core::Result<Option<tm_core::store::LeaseRow>> {
            self.inner.lease(s, key)
        }
        fn lease_all(&self) -> tm_core::Result<Vec<(i64, i64, tm_core::store::LeaseRow)>> {
            self.inner.lease_all()
        }
        fn has_volatile_any(&self) -> tm_core::Result<bool> {
            self.inner.has_volatile_any()
        }
        fn embedding(&self, model: i64, eid: i64) -> tm_core::Result<Option<EmbeddingRow>> {
            self.inner.embedding(model, eid)
        }
        fn embeddings_all(&self) -> tm_core::Result<Vec<EmbeddingRow>> {
            self.inner.embeddings_all()
        }
        fn lineage(&self, role: Role) -> tm_core::Result<Option<LineageRow>> {
            self.inner.lineage(role)
        }
        fn embeddings(
            &self,
            model: i64,
        ) -> tm_core::Result<Box<dyn Iterator<Item = tm_core::Result<EmbeddingRow>> + '_>> {
            self.inner.embeddings(model)
        }
        fn text_doc(&self, value: i64) -> tm_core::Result<Option<TextDoc>> {
            self.inner.text_doc(value)
        }
        fn text_postings(&self, token: &str) -> tm_core::Result<Vec<(i64, Vec<u32>)>> {
            self.inner.text_postings(token)
        }
        fn text_tokens_with_prefix(&self, prefix: &str) -> tm_core::Result<Vec<String>> {
            self.inner.text_tokens_with_prefix(prefix)
        }
        fn text_stats(&self) -> tm_core::Result<(u64, u64)> {
            self.inner.text_stats()
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("count_zero.redb");
    let db = Db::open(
        &path,
        OpenOptions {
            backend: tiramemsu::Backend::Redb,
            ..OpenOptions::default()
        },
    )
    .unwrap();
    db.transact(TxOptions::default(), |tx| {
        for i in 0..20 {
            tx.assert(
                Value::iri(v(&format!("n{i}"))),
                Value::iri(v("knows")),
                Value::iri(v(&format!("n{}", i + 1))),
                Valid::ALWAYS,
            )?;
        }
        Ok(())
    })
    .unwrap();
    drop(db);

    let store = RedbStore::open(&path, RedbOptions::default()).unwrap();
    let rd = store.open_read().unwrap();
    let counting = CountingStore {
        inner: &rd,
        term_calls: AtomicUsize::new(0),
    };
    let b = tiramemsu::ir::builder::IrBuilder::sparql();
    let bgp = tiramemsu::ir::Op::join(vec![
        b.triple("?a", "v:knows", "?b"),
        b.triple("?b", "v:knows", "?c"),
    ]);
    let ir_q = b.query(bgp.aggregate(&[], vec![tiramemsu::ir::Agg::count_star("n")]));
    let engine = tm_exec::QueryEngine::new(Default::default(), Default::default(), 1024);
    let prep = engine
        .prepare(&ir_q, &tiramemsu::ir::Params::new())
        .unwrap();
    let res = tm_native::execute(&engine, &counting, tm_exec::CacheMode::Scoped, &prep).unwrap();
    assert_eq!(res.rows.len(), 1);
    assert_eq!(
        counting.term_calls.load(Ordering::Relaxed),
        0,
        "count query must perform zero dictionary term() lookups during execute"
    );
    assert_eq!(res.stats.dictionary_reads, 0);
}

// @tg: verifies:: [[openspec:native-query-execution#Zero-overhead execution without explain formatting#Explain still reports full plan steps]] {since: "2026-12-05", level: integration}
#[cfg(all(feature = "redb", feature = "sparql"))]
#[test]
fn native_explain_still_reports_full_plan_steps() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("explain_plan.redb");
    let db = Db::open(
        &path,
        OpenOptions {
            backend: tiramemsu::Backend::Redb,
            ..OpenOptions::default()
        },
    )
    .unwrap();
    db.transact(TxOptions::default(), |tx| {
        for i in 0..10 {
            tx.assert(
                Value::iri(v(&format!("n{i}"))),
                Value::iri(v("knows")),
                Value::iri(v(&format!("n{}", i + 1))),
                Valid::ALWAYS,
            )?;
        }
        Ok(())
    })
    .unwrap();

    let ex = db
        .now()
        .explain_sparql("SELECT (COUNT(*) AS ?n) WHERE { ?a v:knows ?b . ?b v:knows ?c }")
        .unwrap();
    assert!(
        ex.query_plan.len() >= 2,
        "expected full join plan steps in explain, got {:?}",
        ex.query_plan
    );
    assert!(
        ex.query_plan
            .iter()
            .any(|l| l.contains("scan") && l.contains("knows")),
        "expected permutation scan and predicate IRI in explain, got {:?}",
        ex.query_plan
    );
}

// @tg: verifies:: [[openspec:native-query-execution#Allocation-free probes and single-sort native paths#Shortest and trail paths match SQLite identically]] {since: "2026-12-05", level: integration}
#[cfg(all(feature = "redb", feature = "sparql", feature = "cypher"))]
#[test]
fn native_shortest_trail_and_correlated_paths_match_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let sql_db = Db::open(dir.path().join("paths_sql.db"), OpenOptions::default()).unwrap();
    let redb_db = Db::open(
        dir.path().join("paths_redb.redb"),
        OpenOptions {
            backend: tiramemsu::Backend::Redb,
            ..OpenOptions::default()
        },
    )
    .unwrap();

    let edges = [
        ("a", "b"),
        ("b", "c"),
        ("c", "d"),
        ("a", "e"),
        ("e", "d"),
        ("b", "e"),
        ("d", "b"),
        ("a", "c"),
        ("c", "e"),
        ("e", "f"),
    ];
    for db in [&sql_db, &redb_db] {
        db.transact(TxOptions::default(), |tx| {
            for (u, w) in edges {
                tx.assert(
                    Value::iri(v(u)),
                    Value::iri(v("e")),
                    Value::iri(v(w)),
                    Valid::ALWAYS,
                )?;
            }
            for u in ["a", "b", "c"] {
                tx.assert(
                    Value::iri(v(u)),
                    Value::iri(v("start")),
                    Value::Bool(true),
                    Valid::ALWAYS,
                )?;
            }
            Ok(())
        })
        .unwrap();
    }

    // Reachability (direct API + correlated SPARQL path)
    let q_corr = "SELECT ?s ?t WHERE { ?s v:start true . ?s v:e+ ?t } ORDER BY ?s ?t";
    let s1 = sql_db
        .now()
        .sparql(q_corr)
        .unwrap()
        .solutions()
        .unwrap()
        .rows
        .clone();
    let r1 = redb_db
        .now()
        .sparql(q_corr)
        .unwrap()
        .solutions()
        .unwrap()
        .rows
        .clone();
    assert_eq!(r1, s1);

    // Shortest and trail via Cypher
    for q in [
        "MATCH p = shortestPath((a { })-[:e*1..5]->(b)) WHERE a = v:a RETURN b, length(p) AS len ORDER BY len, b",
        "MATCH (s)-[:start]->(x) MATCH p = (s)-[:e*1..3]->(t) RETURN s, t, length(p) AS len ORDER BY s, t, len",
    ] {
        if let Ok(sq) = sql_db.now().cypher(q, &Default::default()) {
            let rq = redb_db.now().cypher(q, &Default::default()).unwrap();
            assert_eq!(rq.rows, sq.rows, "mismatch on Cypher path query: {q}");
        }
    }

    // Direct View::path for Reachability, ShortestAll, Trail
    let a = sql_db.now().encode(&Value::iri(v("a"))).unwrap().unwrap();
    let a_r = redb_db.now().encode(&Value::iri(v("a"))).unwrap().unwrap();
    for (mode, hops) in [
        (tiramemsu::PathMode::Reachability, u32::MAX),
        (tiramemsu::PathMode::AnyShortest, 5),
        (tiramemsu::PathMode::AllShortest, 5),
        (tiramemsu::PathMode::Trail, 3),
    ] {
        let ps = sql_db.now().path(a, "v:e+", mode, hops).unwrap();
        let pr = redb_db.now().path(a_r, "v:e+", mode, hops).unwrap();
        assert_eq!(ps.len(), pr.len(), "row count mismatch for {mode:?}");
        for (x, y) in ps.iter().zip(&pr) {
            assert_eq!(
                sql_db.now().decode(x.end).unwrap(),
                redb_db.now().decode(y.end).unwrap(),
                "end mismatch for {mode:?}"
            );
            assert_eq!(
                x.path.as_ref().map(|p| p.hops.len()),
                y.path.as_ref().map(|p| p.hops.len()),
                "hop len mismatch for {mode:?}"
            );
        }
    }
}

// @tg: verifies:: [[openspec:native-query-execution#Worst-case-optimal cyclic joins#Skewed diamond and 4-cycle match SQLite]] {since: "2026-12-05", level: integration}
#[cfg(all(feature = "redb", feature = "sparql", feature = "cypher"))]
#[test]
fn native_csr_lftj_skewed_diamond_four_cycle_and_tailed_match_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let sql_db = Db::open(dir.path().join("cyc_sql.db"), OpenOptions::default()).unwrap();
    let redb_db = Db::open(
        dir.path().join("cyc_redb.redb"),
        OpenOptions {
            backend: tiramemsu::Backend::Redb,
            ..OpenOptions::default()
        },
    )
    .unwrap();

    // Skewed hub-and-spoke + parallel edges (multiplicity > 1) + cliques.
    for db in [&sql_db, &redb_db] {
        db.transact(TxOptions::default(), |tx| {
            // Hub node h connected to 40 leaves in both directions
            for i in 0..40 {
                let n = Value::iri(v(&format!("s{i}")));
                tx.assert(
                    Value::iri(v("h")),
                    Value::iri(v("e")),
                    n.clone(),
                    Valid::ALWAYS,
                )?;
                tx.assert(n, Value::iri(v("e")), Value::iri(v("h")), Valid::ALWAYS)?;
            }
            // Small dense core with diamonds, 4-cycles, triangles, and tails
            let core = [
                ("c0", "c1"),
                ("c1", "c2"),
                ("c2", "c3"),
                ("c3", "c0"),
                ("c0", "c2"),
                ("c1", "c3"),
                ("c3", "t1"),
                ("c3", "t2"),
                ("h", "c0"),
                ("c2", "h"),
            ];
            for (a, b) in core {
                tx.assert(
                    Value::iri(v(a)),
                    Value::iri(v("e")),
                    Value::iri(v(b)),
                    Valid::ALWAYS,
                )?;
            }
            // Parallel edge (multiplicity 2) for bag-semantics test
            tx.create(
                Value::iri(v("c0")),
                Value::iri(v("e")),
                Value::iri(v("c1")),
                Valid::ALWAYS,
            )?;
            Ok(())
        })
        .unwrap();
    }

    let queries = [
        // Triangle
        "SELECT ?a ?b ?c WHERE { ?a v:e ?b . ?b v:e ?c . ?c v:e ?a } ORDER BY ?a ?b ?c",
        // Diamond
        "SELECT ?a ?b ?c ?d WHERE { ?a v:e ?b . ?a v:e ?c . ?b v:e ?d . ?c v:e ?d } ORDER BY ?a ?b ?c ?d",
        // 4-cycle
        "SELECT ?a ?b ?c ?d WHERE { ?a v:e ?b . ?b v:e ?c . ?c v:e ?d . ?d v:e ?a } ORDER BY ?a ?b ?c ?d",
        // Tailed triangle
        "SELECT ?a ?b ?c ?t WHERE { ?a v:e ?b . ?b v:e ?c . ?c v:e ?a . ?c v:e ?t } ORDER BY ?a ?b ?c ?t",
    ];
    for q in queries {
        let sq = sql_db
            .now()
            .sparql(q)
            .unwrap()
            .solutions()
            .unwrap()
            .rows
            .clone();
        let rq = redb_db
            .now()
            .sparql(q)
            .unwrap()
            .solutions()
            .unwrap()
            .rows
            .clone();
        assert_eq!(rq, sq, "SPARQL cyclic mismatch on {q}");
    }

    // Cypher relationship isomorphism on cyclic 4-cycle & triangle
    for q in [
        "MATCH (a)-[:e]->(b)-[:e]->(c)-[:e]->(a) RETURN count(*) AS n",
        "MATCH (a)-[:e]->(b)-[:e]->(c)-[:e]->(d)-[:e]->(a) RETURN count(*) AS n",
    ] {
        let sq = sql_db.now().cypher(q, &Default::default()).unwrap();
        let rq = redb_db.now().cypher(q, &Default::default()).unwrap();
        assert_eq!(
            rq.rows, sq.rows,
            "Cypher cyclic isomorphism mismatch on {q}"
        );
    }
}
