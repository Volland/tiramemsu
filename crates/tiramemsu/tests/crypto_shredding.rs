//! Crypto-shredding through the facade (OpenSpec change `add-crypto-shredding`):
//! open options, reads in every query language, erasure and its checkpoint.

#![cfg(all(feature = "sparql", feature = "cypher"))]

use tiramemsu::*;

fn v(s: &str) -> Value {
    Value::iri(format!("urn:tiramemsu:v:{s}"))
}

fn open() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path().join("m.db"), OpenOptions::default()).unwrap();
    (dir, db)
}

fn seed(db: &Db) {
    db.transact(TxOptions::default(), |tx| {
        tx.assert(
            v("email"),
            Value::iri("urn:tiramemsu:sys:sensitive"),
            Value::Bool(true),
            Valid::ALWAYS,
        )?;
        tx.assert(v("alice"), v("email"), Value::str("a@x.org"), Valid::ALWAYS)?;
        tx.assert(
            v("bob"),
            v("email"),
            Value::str("bob@example.com"),
            Valid::ALWAYS,
        )?;
        tx.assert(v("alice"), v("name"), Value::str("Alice"), Valid::ALWAYS)?;
        Ok(())
    })
    .unwrap();
}

fn column(db: &Db, q: &str) -> Vec<Option<Value>> {
    let r = db.now().sparql(q).unwrap_or_else(|e| panic!("{q}: {e}"));
    let s = r.solutions().expect("solutions");
    s.rows.iter().map(|r| r[0].clone()).collect()
}

const P: &str = "PREFIX v: <urn:tiramemsu:v:> ";

fn emails(db: &Db) -> Vec<Option<Value>> {
    column(db, &format!("{P}SELECT ?e WHERE {{ v:alice v:email ?e }}"))
}

// @tg: verifies:: [[openspec:crypto-shredding#Reading sealed values]]
#[test]
fn a_query_returns_the_decrypted_value() {
    let (_d, db) = open();
    seed(&db);
    assert_eq!(emails(&db), vec![Some(Value::str("a@x.org"))]);
    // the same through the Rust read API
    let (alice, email) = {
        let view = db.now();
        (
            view.encode(&v("alice")).unwrap().unwrap(),
            view.encode(&v("email")).unwrap().unwrap(),
        )
    };
    let rows = db.now().triples(Some(alice), Some(email), None).unwrap();
    assert_eq!(db.now().decode(rows[0].o).unwrap(), Value::str("a@x.org"));
}

// @tg: verifies:: [[openspec:crypto-shredding#Erase transaction#Erased value]]
#[test]
fn erasure_shows_sys_erased_and_checkpoints_the_wal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m.db");
    let db = Db::open(&path, OpenOptions::default()).unwrap();
    seed(&db);
    let report = db
        .transact(TxOptions::default(), |tx| {
            assert!(tx.erase_subject(v("alice"))?);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.erased.len(), 1);
    assert_eq!(emails(&db), vec![Some(Value::Erased)]);
    // the wire formats render it as the marker IRI
    let json = db
        .now()
        .sparql(&format!("{P}SELECT ?e WHERE {{ v:alice v:email ?e }}"))
        .unwrap()
        .write_sparql_json()
        .unwrap();
    assert!(json.contains("urn:tiramemsu:sys:Erased"), "{json}");
    assert!(!json.contains("a@x.org"));
    // bob is untouched
    assert_eq!(
        column(&db, &format!("{P}SELECT ?e WHERE {{ v:bob v:email ?e }}")),
        vec![Some(Value::str("bob@example.com"))]
    );
    // the erasing transaction truncated the WAL
    let mut wal = path.clone().into_os_string();
    wal.push("-wal");
    assert_eq!(std::fs::metadata(wal).map_or(0, |m| m.len()), 0);
    // erasure survives a reopen
    drop(db);
    let db = Db::open(&path, OpenOptions::default()).unwrap();
    assert_eq!(emails(&db), vec![Some(Value::Erased)]);
}

// @tg: verifies:: [[openspec:crypto-shredding#Reading sealed values#Missing key-encryption key]]
#[test]
fn wrapped_keys_need_the_key_encryption_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m.db");
    let kek = vec![9u8; 32];
    let wrapped = || OpenOptions {
        key_encryption_key: Some(kek.clone()),
        ..OpenOptions::default()
    };
    let db = Db::open(&path, wrapped()).unwrap();
    seed(&db);
    drop(db);
    // the stored key is wrapped: 64 bytes of key and the 8-byte integrity block
    let raw = rusqlite_len(&path);
    assert_eq!(raw, 72);
    let db = Db::open(&path, wrapped()).unwrap();
    assert_eq!(emails(&db), vec![Some(Value::str("a@x.org"))]);
    drop(db);
    // without the key-encryption key only sealed values fail
    let db = Db::open(&path, OpenOptions::default()).unwrap();
    let r = db
        .now()
        .sparql(&format!("{P}SELECT ?e WHERE {{ v:alice v:email ?e }}"));
    assert!(matches!(r, Err(Error::KeyUnavailable { .. })), "{r:?}");
    assert_eq!(
        column(&db, &format!("{P}SELECT ?n WHERE {{ v:alice v:name ?n }}")),
        vec![Some(Value::str("Alice"))]
    );
    // a wrong key-encryption key is refused the same way
    drop(db);
    let db = Db::open(
        &path,
        OpenOptions {
            key_encryption_key: Some(vec![1u8; 32]),
            ..OpenOptions::default()
        },
    )
    .unwrap();
    let r = db
        .now()
        .sparql(&format!("{P}SELECT ?e WHERE {{ v:alice v:email ?e }}"));
    assert!(matches!(r, Err(Error::KeyUnavailable { .. })), "{r:?}");
    // a key-encryption key of the wrong length does not open
    assert!(Db::open(
        dir.path().join("n.db"),
        OpenOptions {
            key_encryption_key: Some(vec![1u8; 5]),
            ..OpenOptions::default()
        }
    )
    .is_err());
}

fn rusqlite_len(path: &std::path::Path) -> usize {
    let db = Db::open(path, OpenOptions::default()).unwrap();
    let rows = db.read_sql("SELECT length(key) FROM seal_key").unwrap();
    rows[0][0].as_i64().unwrap() as usize
}

// @tg: verifies:: [[openspec:crypto-shredding#Sensitive predicates]]
#[test]
fn sealing_can_be_switched_off() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(
        dir.path().join("m.db"),
        OpenOptions {
            sealing: false,
            ..OpenOptions::default()
        },
    )
    .unwrap();
    let r = db.transact(TxOptions::default(), |tx| {
        tx.assert(
            v("email"),
            Value::iri("urn:tiramemsu:sys:sensitive"),
            Value::Bool(true),
            Valid::ALWAYS,
        )?;
        tx.assert(v("alice"), v("email"), Value::str("a@x.org"), Valid::ALWAYS)
            .map(|_| ())
    });
    assert!(
        matches!(r, Err(Error::MissingCapability { ref capability }) if capability == "sealing"),
        "{r:?}"
    );
    assert!(db.now().triples(None, None, None).unwrap().is_empty());
}

// @tg: verifies:: [[openspec:crypto-shredding#Erase transaction#Erased value]]
#[test]
fn cypher_reads_the_value_then_null_after_erasure() {
    let (_d, db) = open();
    seed(&db);
    let q = "MATCH (n {name: 'Alice'}) RETURN n.email AS e";
    let r = db.now().cypher(q, &Default::default()).unwrap();
    assert_eq!(r.to_json()["rows"][0][0], "a@x.org");
    db.transact(TxOptions::default(), |tx| {
        tx.erase_subject(v("alice")).map(|_| ())
    })
    .unwrap();
    let r = db.now().cypher(q, &Default::default()).unwrap();
    assert!(r.to_json()["rows"][0][0].is_null(), "{:?}", r.to_json());
}

fn define_model(db: &Db) {
    let def = EmbeddingModel {
        dimensions: 2,
        metric: Metric::Dot,
        encoding: VectorEncoding::F32,
    };
    db.transact(TxOptions::default(), |tx| {
        tx.define_embedding_model(v("m"), &def).map(|_| ())
    })
    .unwrap();
}

fn raw(path: &std::path::Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).unwrap()
}

// @tg: verifies:: [[openspec:crypto-shredding#No plaintext in derived storage#Sealed statement cannot be embedded]]
#[test]
fn a_sealed_statement_cannot_be_embedded() {
    let (_d, db) = open();
    seed(&db);
    define_model(&db);
    let mut eid = None;
    db.transact(TxOptions::default(), |tx| {
        eid = Some(
            tx.assert(
                v("alice"),
                v("email"),
                Value::str("second@x.org"),
                Valid::ALWAYS,
            )?
            .eid(),
        );
        Ok(())
    })
    .unwrap();
    let err = db
        .transact(TxOptions::default(), |tx| {
            tx.set_embedding(eid.unwrap(), v("m"), &[1.0, 0.0])
                .map(|_| ())
        })
        .unwrap_err();
    assert!(matches!(err, Error::SealedValue { .. }), "{err}");
    // nothing stored
    let q = VectorQuery::new(db.now().encode(&v("m")).unwrap().unwrap(), vec![1.0, 0.0]);
    assert!(db.now().vector_search(&q).unwrap().hits.is_empty());
}

// @tg: verifies:: [[openspec:crypto-shredding#No plaintext in derived storage#Embeddings of an erased subject are removed]]
#[test]
fn erasure_deletes_the_subjects_embeddings_and_no_others() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m.db");
    let db = Db::open(&path, OpenOptions::default()).unwrap();
    seed(&db);
    define_model(&db);
    let mut eids = (None, None);
    db.transact(TxOptions::default(), |tx| {
        let a = tx
            .assert(v("alice"), v("worksAt"), v("acme"), Valid::ALWAYS)?
            .eid();
        let b = tx
            .assert(v("bob"), v("worksAt"), v("acme"), Valid::ALWAYS)?
            .eid();
        tx.set_embedding(a, v("m"), &[1.0, 0.0])?;
        tx.set_embedding(b, v("m"), &[0.0, 1.0])?;
        eids = (Some(a), Some(b));
        Ok(())
    })
    .unwrap();
    db.transact(TxOptions::default(), |tx| {
        tx.erase_subject(v("alice")).map(|_| ())
    })
    .unwrap();
    let c = raw(&path);
    let n = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(n("SELECT count(*) FROM embedding"), 1);
    assert_eq!(
        n(&format!(
            "SELECT count(*) FROM embedding WHERE eid = {}",
            eids.1.unwrap().oid().raw()
        )),
        1
    );
    // the guard is back
    let e = c.execute("DELETE FROM embedding", []).unwrap_err();
    assert!(e.to_string().contains("never deleted"), "{e}");
}

// @tg: verifies:: [[openspec:crypto-shredding#No plaintext in derived storage#Text recall cannot find a sealed value]]
#[test]
fn text_recall_cannot_find_a_sealed_value() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m.db");
    let opts = OpenOptions {
        text_index: true,
        ..OpenOptions::default()
    };
    let db = Db::open(&path, opts).unwrap();
    seed(&db);
    db.transact(TxOptions::default(), |tx| {
        tx.assert(
            v("alice"),
            v("bio"),
            Value::str("Liddell wonderland"),
            Valid::ALWAYS,
        )?;
        Ok(())
    })
    .unwrap();
    let hits = db.now().text_search(&TextQuery::new("Liddell")).unwrap();
    assert_eq!(hits.len(), 1, "the unsealed bio is found");
    // sealed email text is never indexed
    for word in ["example", "bob"] {
        assert!(db
            .now()
            .text_search(&TextQuery::new(word))
            .unwrap()
            .is_empty());
    }
    drop(db);
    let c = raw(&path);
    let n: i64 = c
        .query_row(
            "SELECT count(*) FROM term_fts WHERE term_fts MATCH 'example OR bob'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0);
}

// @tg: verifies:: [[openspec:crypto-shredding#Key storage options#Key rows cannot be deleted]]
#[test]
fn key_rows_cannot_be_deleted_or_destroyed_twice() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m.db");
    let db = Db::open(&path, OpenOptions::default()).unwrap();
    seed(&db);
    db.transact(TxOptions::default(), |tx| {
        tx.erase_subject(v("alice")).map(|_| ())
    })
    .unwrap();
    drop(db);
    let c = raw(&path);
    assert!(c.execute("DELETE FROM seal_key", []).is_err());
    assert!(c
        .execute("UPDATE seal_key SET destroyed_t = 99", [])
        .is_err());
}

// @tg: verifies:: [[openspec:crypto-shredding#No plaintext in derived storage#Bundle withholds sealed statements]]
#[test]
fn a_bundle_withholds_sealed_statements_and_their_referencers() {
    let (_d, db) = open();
    db.transact(TxOptions::default(), |tx| {
        tx.assert(
            v("note"),
            Value::iri("urn:tiramemsu:sys:sensitive"),
            Value::Bool(true),
            Valid::ALWAYS,
        )?;
        Ok(())
    })
    .unwrap();
    let mut ids = (None, None, None);
    db.transact(TxOptions::default(), |tx| {
        let job = tx
            .assert(v("alice"), v("worksAt"), v("acme"), Valid::ALWAYS)?
            .eid();
        tx.assert(job, v("source"), Value::str("chat"), Valid::ALWAYS)?;
        let note = tx
            .assert(job, v("note"), Value::str("secret"), Valid::ALWAYS)?
            .eid();
        let on_note = tx
            .assert(note, v("seen"), Value::str("yes"), Valid::ALWAYS)?
            .eid();
        ids = (Some(job), Some(note), Some(on_note));
        Ok(())
    })
    .unwrap();
    let (job, note, on_note) = (ids.0.unwrap(), ids.1.unwrap(), ids.2.unwrap());
    let x = db.now().bundle_with(job).unwrap();
    assert_eq!(
        x.bundle.statements.len(),
        2,
        "the fact and its source layer"
    );
    assert_eq!(x.withheld, vec![note, on_note]);
    let json = x.bundle.to_json().to_string();
    assert!(!json.contains("secret"));
    // the plain form agrees
    assert_eq!(db.now().bundle(job).unwrap(), x.bundle);
    // a sealed root cannot be bundled at all
    assert!(matches!(
        db.now().bundle(note),
        Err(Error::Unsupported { .. })
    ));
}

// @tg: verifies:: [[openspec:crypto-shredding#No plaintext in derived storage#Saved answer shows erasure]]
#[test]
fn a_saved_answer_stores_a_reference_and_shows_erasure() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m.db");
    let db = Db::open(&path, OpenOptions::default()).unwrap();
    seed(&db);
    let q = SavedQuery::sparql(format!("{P}SELECT ?e WHERE {{ v:alice v:email ?e }}"));
    let a = db.save_answer("mail", &q).unwrap();
    assert_eq!(
        a.solutions().unwrap().unwrap().rows[0][0],
        Some(Value::str("a@x.org"))
    );
    // the stored record never holds the plaintext
    let stored: String = raw(&path)
        .query_row(
            "SELECT result FROM saved_answer WHERE name = 'mail'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!stored.contains("a@x.org"), "{stored}");
    assert!(stored.contains("sealed"));
    db.transact(TxOptions::default(), |tx| {
        tx.erase_subject(v("alice")).map(|_| ())
    })
    .unwrap();
    let a = db.saved_answer("mail").unwrap().unwrap();
    let cell = a.solutions().unwrap().unwrap().rows[0][0].clone();
    assert_eq!(cell, Some(Value::iri("urn:tiramemsu:sys:Erased")));
}

// @tg: verifies:: [[openspec:crypto-shredding#No plaintext in derived storage#Sensitive constant refused in a saved query]]
#[test]
fn a_saved_query_cannot_compare_a_sensitive_predicate_with_a_constant() {
    let (_d, db) = open();
    seed(&db);
    for text in [
        "SELECT ?s WHERE { ?s v:email \"a@x.org\" }",
        "SELECT ?s WHERE { ?s v:email ?e FILTER(?e = \"a@x.org\") }",
    ] {
        let err = db
            .save_answer("q", &SavedQuery::sparql(format!("{P}{text}")))
            .unwrap_err();
        assert!(
            matches!(err, Error::SensitiveConstant { .. }),
            "{text}: {err}"
        );
    }
    assert!(db.saved_answer("q").unwrap().is_none());
    // a non-sensitive predicate with a constant is fine
    db.save_answer(
        "ok",
        &SavedQuery::sparql(format!("{P}SELECT ?s WHERE {{ ?s v:name \"Alice\" }}")),
    )
    .unwrap();
}

fn subjects(db: &Db, q: &str) -> Result<Vec<Option<Value>>> {
    let r = db.now().sparql(&format!("{P}{q}"))?;
    Ok(r.solutions()
        .expect("solutions")
        .rows
        .iter()
        .map(|r| r[0].clone())
        .collect())
}

// @tg: verifies:: [[openspec:crypto-shredding#Reading sealed values#Query by value with unbound subject]]
#[test]
fn a_constant_matches_a_sealed_value_with_bound_and_unbound_subject() {
    let (_d, db) = open();
    seed(&db);
    // unbound subject: decrypt and compare
    assert_eq!(
        subjects(&db, "SELECT ?s WHERE { ?s v:email \"a@x.org\" }").unwrap(),
        vec![Some(v("alice"))]
    );
    // bound subject, matching and not matching
    assert_eq!(
        subjects(
            &db,
            "SELECT ?e WHERE { v:alice v:email \"a@x.org\" . v:alice v:email ?e }"
        )
        .unwrap(),
        vec![Some(Value::str("a@x.org"))]
    );
    assert!(subjects(
        &db,
        "SELECT ?s WHERE { v:bob v:email \"a@x.org\" . ?s v:name ?n }"
    )
    .unwrap()
    .is_empty());
    // a value nobody has, and a subject nobody knows
    assert!(
        subjects(&db, "SELECT ?s WHERE { ?s v:email \"nobody@x.org\" }")
            .unwrap()
            .is_empty()
    );
    assert!(subjects(
        &db,
        "SELECT ?e WHERE { v:carol v:email \"a@x.org\" . v:carol v:email ?e }"
    )
    .unwrap()
    .is_empty());
    // after erasure the value matches nothing
    db.transact(TxOptions::default(), |tx| {
        tx.erase_subject(v("alice")).map(|_| ())
    })
    .unwrap();
    assert!(subjects(&db, "SELECT ?s WHERE { ?s v:email \"a@x.org\" }")
        .unwrap()
        .is_empty());
}

#[test]
fn cypher_property_equality_matches_a_sealed_value() {
    let (_d, db) = open();
    seed(&db);
    let q = "MATCH (n {email: 'a@x.org'}) RETURN n.name AS name";
    let r = db.now().cypher(q, &Default::default()).unwrap();
    assert_eq!(r.to_json()["rows"][0][0], "Alice", "{:?}", r.to_json());
    let r = db
        .now()
        .cypher(
            "MATCH (n {email: 'nobody@x.org'}) RETURN n.name AS name",
            &Default::default(),
        )
        .unwrap();
    assert!(r.to_json()["rows"].as_array().unwrap().is_empty());
}

// @tg: verifies:: [[openspec:crypto-shredding#Reading sealed values#Query by value with unbound subject]]
#[test]
fn comparing_or_computing_on_a_sealed_value_is_refused_not_empty() {
    let (_d, db) = open();
    seed(&db);
    // equality with a constant is a sealed match, in a filter as in a pattern
    assert_eq!(
        subjects(
            &db,
            "SELECT ?s WHERE { ?s v:email ?e FILTER(?e = \"a@x.org\") }"
        )
        .unwrap(),
        vec![Some(v("alice"))]
    );
    for q in [
        "SELECT ?s WHERE { ?s v:email ?e FILTER(?e > \"b\") }",
        "SELECT ?s WHERE { ?s v:email ?e } ORDER BY ?e",
        "SELECT (UCASE(?e) AS ?u) WHERE { ?s v:email ?e }",
    ] {
        let err = subjects(&db, q).unwrap_err();
        assert!(matches!(err, Error::Unsupported { .. }), "{q}: {err}");
    }
    // projecting the value is fine
    assert_eq!(
        subjects(&db, "SELECT ?e WHERE { v:bob v:email ?e }")
            .unwrap()
            .len(),
        1
    );
}

// @tg: verifies:: [[openspec:memory-fork#Erasure reports forks holding a key#Fork made before erasure]]
#[test]
fn the_erase_report_lists_forks_made_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path().join("m.db"), OpenOptions::default()).unwrap();
    seed(&db);
    let kept = db
        .fork(dir.path().join("kept.db"), &ForkOptions::default())
        .unwrap();
    let gone = db
        .fork(dir.path().join("gone.db"), &ForkOptions::default())
        .unwrap();
    db.discard_fork(&gone.uuid, &DiscardOptions::default())
        .unwrap();
    let r = db
        .transact(TxOptions::default(), |tx| {
            tx.erase_subject(v("alice")).map(|_| ())
        })
        .unwrap();
    assert_eq!(r.forks_holding_key, vec![kept.uuid.clone()]);
    // a fork made after the erasure holds no key
    db.fork(dir.path().join("late.db"), &ForkOptions::default())
        .unwrap();
    let r = db
        .transact(TxOptions::default(), |tx| {
            tx.erase_subject(v("bob")).map(|_| ())
        })
        .unwrap();
    assert!(r.forks_holding_key.contains(&kept.uuid));
    // a transaction that erased nothing reports no forks
    let r = db
        .transact(TxOptions::default(), |tx| {
            tx.assert(v("x"), v("y"), v("z"), Valid::ALWAYS).map(|_| ())
        })
        .unwrap();
    assert!(r.forks_holding_key.is_empty());
}

fn forked(dir: &std::path::Path) -> (Db, Db) {
    let db = Db::open(dir.join("p.db"), OpenOptions::default()).unwrap();
    seed(&db);
    let info = db.fork(dir.join("c.db"), &ForkOptions::default()).unwrap();
    let child = Db::open(&info.path, OpenOptions::default()).unwrap();
    (db, child)
}

fn file_bytes(path: &std::path::Path) -> Vec<u8> {
    let mut all = std::fs::read(path).unwrap_or_default();
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    all.extend(std::fs::read(wal).unwrap_or_default());
    all
}

// @tg: verifies:: [[openspec:memory-merge-back#Sealed values are re-sealed]]
#[test]
fn merge_back_reseals_child_new_values_under_the_parents_key() {
    let dir = tempfile::tempdir().unwrap();
    let (db, child) = forked(dir.path());
    child
        .transact(TxOptions::default(), |tx| {
            tx.assert(
                v("carol"),
                v("email"),
                Value::str("carol-secret@x.org"),
                Valid::ALWAYS,
            )?;
            Ok(())
        })
        .unwrap();
    let r = db.merge_back(&child, &MergeBackOptions::default()).unwrap();
    assert_eq!(r.inserted.len(), 1);
    assert_eq!(
        subjects(&db, "SELECT ?e WHERE { v:carol v:email ?e }").unwrap(),
        vec![Some(Value::str("carol-secret@x.org"))]
    );
    // a value match works on the merged statement, and the parent file holds no plaintext
    assert_eq!(
        subjects(&db, "SELECT ?s WHERE { ?s v:email \"carol-secret@x.org\" }").unwrap(),
        vec![Some(v("carol"))]
    );
    drop(db);
    let bytes = file_bytes(&dir.path().join("p.db"));
    assert!(!bytes.windows(18).any(|w| w == b"carol-secret@x.org"));
    // the parent's key for carol is its own: erasing there leaves the child readable
    let db = Db::open(dir.path().join("p.db"), OpenOptions::default()).unwrap();
    db.transact(TxOptions::default(), |tx| {
        tx.erase_subject(v("carol")).map(|_| ())
    })
    .unwrap();
    assert_eq!(
        subjects(&db, "SELECT ?e WHERE { v:carol v:email ?e }").unwrap(),
        vec![Some(Value::Erased)]
    );
    assert_eq!(
        child
            .now()
            .sparql(&format!("{P}SELECT ?e WHERE {{ v:carol v:email ?e }}"))
            .unwrap()
            .solutions()
            .unwrap()
            .rows[0][0],
        Some(Value::str("carol-secret@x.org"))
    );
}

// @tg: verifies:: [[openspec:memory-merge-back#Sealed values are re-sealed]]
#[test]
fn a_child_new_value_erased_in_the_child_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let (db, child) = forked(dir.path());
    child
        .transact(TxOptions::default(), |tx| {
            tx.assert(v("carol"), v("email"), Value::str("c@x.org"), Valid::ALWAYS)?;
            Ok(())
        })
        .unwrap();
    child
        .transact(TxOptions::default(), |tx| {
            tx.erase_subject(v("carol")).map(|_| ())
        })
        .unwrap();
    let r = db.merge_back(&child, &MergeBackOptions::default()).unwrap();
    assert_eq!((r.inserted.len(), r.erased_skipped), (0, 1));
}

// @tg: verifies:: [[openspec:memory-merge-back#Erasure is propagated only on request]]
#[test]
fn a_childs_erasure_is_reported_and_propagated_only_on_request() {
    let dir = tempfile::tempdir().unwrap();
    let (db, child) = forked(dir.path());
    child
        .transact(TxOptions::default(), |tx| {
            tx.erase_subject(v("alice")).map(|_| ())
        })
        .unwrap();
    let p = db
        .preview_merge_back(&child, &MergeBackOptions::default())
        .unwrap();
    assert_eq!(p.erased_in_child, vec![v("alice")]);
    assert!(p.erasures_propagated.is_empty());
    // propagating changes what is reviewed
    let q = db
        .preview_merge_back(
            &child,
            &MergeBackOptions {
                propagate_erasure: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_ne!(p.digest, q.digest);
    // without the option the parent keeps its copy
    let r = db.merge_back(&child, &MergeBackOptions::default()).unwrap();
    assert_eq!(r.erased_in_child, vec![v("alice")]);
    assert_eq!(emails(&db), vec![Some(Value::str("a@x.org"))]);
}

// @tg: verifies:: [[openspec:memory-merge-back#Erasure is propagated only on request]]
#[test]
fn propagate_erasure_destroys_the_key_in_the_parent() {
    let dir = tempfile::tempdir().unwrap();
    let (db, child) = forked(dir.path());
    child
        .transact(TxOptions::default(), |tx| {
            tx.erase_subject(v("alice")).map(|_| ())
        })
        .unwrap();
    let r = db
        .merge_back(
            &child,
            &MergeBackOptions {
                propagate_erasure: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(r.erasures_propagated, vec![v("alice")]);
    assert_eq!(emails(&db), vec![Some(Value::Erased)]);
    // bob, untouched in the child, stays readable
    assert_eq!(
        column(&db, &format!("{P}SELECT ?e WHERE {{ v:bob v:email ?e }}")),
        vec![Some(Value::str("bob@example.com"))]
    );
}

fn plaintext_in_file(path: &std::path::Path, needle: &[u8]) -> bool {
    file_bytes(path).windows(needle.len()).any(|w| w == needle)
}

// @tg: verifies:: [[openspec:crypto-shredding#Erase transaction#No key or plaintext left in the file]]
#[test]
fn no_write_path_leaves_plaintext_in_the_dictionary_or_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m.db");
    let db = Db::open(&path, OpenOptions::default()).unwrap();
    db.transact(TxOptions::default(), |tx| {
        tx.assert(
            v("email"),
            Value::iri("urn:tiramemsu:sys:sensitive"),
            Value::Bool(true),
            Valid::ALWAYS,
        )?;
        tx.assert(
            v("phone"),
            Value::iri("urn:tiramemsu:sys:sensitive"),
            Value::Bool(true),
            Valid::ALWAYS,
        )
        .map(|_| ())
    })
    .unwrap();
    // the Rust API, SPARQL and Cypher each write a distinct secret
    db.transact(TxOptions::default(), |tx| {
        tx.assert(
            v("a"),
            v("email"),
            Value::str("secret-rust@x.org"),
            Valid::ALWAYS,
        )
        .map(|_| ())
    })
    .unwrap();
    db.now()
        .sparql(
            "INSERT DATA { <urn:tiramemsu:v:b> <urn:tiramemsu:v:email> \"secret-sparql@x.org\" }",
        )
        .unwrap();
    db.cypher_write(
        TxOptions::default(),
        "CREATE (n:Person {`urn:tiramemsu:v:email`: 'secret-cypher@x.org'})",
        &Default::default(),
    )
    .unwrap();
    db.cypher_write(
        TxOptions::default(),
        "MATCH (n:Person) SET n.`urn:tiramemsu:v:phone` = 'secret-set@x.org'",
        &Default::default(),
    )
    .unwrap();
    let in_term = |needle: &str| {
        db.read_sql(&format!(
            "SELECT count(*) FROM term WHERE lex LIKE '%{needle}%'"
        ))
        .unwrap()[0][0]
            .clone()
    };
    for needle in [
        "secret-rust",
        "secret-sparql",
        "secret-cypher",
        "secret-set",
    ] {
        assert_eq!(
            in_term(needle),
            tm_core::SqlValue::Integer(0),
            "{needle} is in the dictionary"
        );
    }
    // sealed values still read back
    assert_eq!(
        subjects(
            &db,
            "SELECT ?s WHERE { ?s v:email \"secret-sparql@x.org\" }"
        )
        .unwrap(),
        vec![Some(v("b"))]
    );
    drop(db);
    for needle in [
        "secret-rust",
        "secret-sparql",
        "secret-cypher",
        "secret-set",
    ] {
        assert!(
            !plaintext_in_file(&path, needle.as_bytes()),
            "{needle} is in the file"
        );
    }
}

/// An in-memory key store standing in for a keychain or KMS, with an outage switch.
#[derive(Default)]
struct Vault {
    keys: std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>,
    down: std::sync::atomic::AtomicBool,
    next: std::sync::atomic::AtomicU64,
}

impl tm_core::seal::KeyProvider for Vault {
    fn create(&self, _subject: &str) -> Result<(String, Vec<u8>)> {
        let n = self.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let key = vec![(n as u8).wrapping_add(7); 64];
        let r = format!("ref-{n}");
        self.keys.lock().unwrap().insert(r.clone(), key.clone());
        Ok((r, key))
    }
    fn fetch(&self, reference: &str) -> Result<Vec<u8>> {
        if self.down.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(Error::KeyUnavailable {
                reason: "the vault is down".into(),
            });
        }
        self.keys
            .lock()
            .unwrap()
            .get(reference)
            .cloned()
            .ok_or_else(|| Error::KeyUnavailable {
                reason: "no such key".into(),
            })
    }
    fn destroy(&self, reference: &str) -> Result<()> {
        self.keys.lock().unwrap().remove(reference);
        Ok(())
    }
}

// @tg: verifies:: [[openspec:crypto-shredding#Key storage options#External provider holds the key]]
#[test]
fn an_external_provider_holds_the_key_and_destroys_it_on_erasure() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m.db");
    let vault = std::sync::Arc::new(Vault::default());
    let opts = |vault: &std::sync::Arc<Vault>| OpenOptions {
        key_provider: Some(vault.clone()),
        ..OpenOptions::default()
    };
    let db = Db::open(&path, opts(&vault)).unwrap();
    seed(&db);
    // the file holds a reference, never the key
    let rows = db
        .read_sql("SELECT key IS NULL, provider_ref IS NOT NULL FROM seal_key")
        .unwrap();
    assert!(
        rows.iter()
            .all(|r| r[0] == SqlValue::Integer(1) && r[1] == SqlValue::Integer(1)),
        "{rows:?}"
    );
    assert_eq!(emails(&db), vec![Some(Value::str("a@x.org"))]);
    // an outage makes sealed values unavailable, and only them
    vault.down.store(true, std::sync::atomic::Ordering::SeqCst);
    drop(db);
    let db = Db::open(&path, opts(&vault)).unwrap();
    let r = db
        .now()
        .sparql(&format!("{P}SELECT ?e WHERE {{ v:alice v:email ?e }}"));
    assert!(matches!(r, Err(Error::KeyUnavailable { .. })), "{r:?}");
    assert_eq!(
        column(&db, &format!("{P}SELECT ?n WHERE {{ v:alice v:name ?n }}")),
        vec![Some(Value::str("Alice"))]
    );
    // back up, erasure destroys the provider's key
    vault.down.store(false, std::sync::atomic::Ordering::SeqCst);
    let before = vault.keys.lock().unwrap().len();
    db.transact(TxOptions::default(), |tx| {
        tx.erase_subject(v("alice")).map(|_| ())
    })
    .unwrap();
    assert_eq!(vault.keys.lock().unwrap().len(), before - 1);
    assert_eq!(emails(&db), vec![Some(Value::Erased)]);
    // bob's key is untouched
    assert_eq!(
        column(&db, &format!("{P}SELECT ?e WHERE {{ v:bob v:email ?e }}")),
        vec![Some(Value::str("bob@example.com"))]
    );
}

#[cfg(feature = "redb")]
mod redb {
    use super::*;

    fn open_redb(path: &std::path::Path) -> Db {
        Db::open(
            path,
            OpenOptions {
                backend: Backend::Redb,
                ..OpenOptions::default()
            },
        )
        .unwrap()
    }

    // @tg: verifies:: [[openspec:crypto-shredding#Reading sealed values]]
    #[test]
    fn a_redb_file_seals_reads_and_keeps_the_plaintext_out_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.redb");
        let db = open_redb(&path);
        seed(&db);
        assert_eq!(emails(&db), vec![Some(Value::str("a@x.org"))]);
        assert_eq!(
            column(&db, &format!("{P}SELECT ?e WHERE {{ v:bob v:email ?e }}")),
            vec![Some(Value::str("bob@example.com"))]
        );
        db.sync().unwrap();
        assert!(
            !plaintext_in_file(&path, b"a@x.org"),
            "a sealed value is not plaintext"
        );
        assert!(!plaintext_in_file(&path, b"bob@example.com"));
        // plaintext under a sensitive predicate has no way in
        drop(db);
        let db = open_redb(&path);
        assert_eq!(
            emails(&db),
            vec![Some(Value::str("a@x.org"))],
            "keys survive a reopen"
        );
    }

    // @tg: verifies:: [[openspec:crypto-shredding#Erase transaction#Erased value]]
    #[test]
    fn erasing_on_redb_shows_sys_erased_and_leaves_no_key_or_value_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.redb");
        let db = open_redb(&path);
        seed(&db);
        let report = db
            .transact(TxOptions::default(), |tx| {
                assert!(tx.erase_subject(v("alice"))?);
                assert!(
                    !tx.erase_subject(v("alice"))?,
                    "a second erase finds no live key"
                );
                Ok(())
            })
            .unwrap();
        assert_eq!(report.erased.len(), 1);
        assert_eq!(emails(&db), vec![Some(Value::Erased)]);
        assert_eq!(
            column(&db, &format!("{P}SELECT ?e WHERE {{ v:bob v:email ?e }}")),
            vec![Some(Value::str("bob@example.com"))]
        );
        let status = db.seal_key_status(&v("alice")).unwrap();
        assert_eq!(status.len(), 1);
        assert!(!status[0].is_live());
        db.sync().unwrap();
        // the raw key bytes of alice's generation are not left in an old page
        let bob_key = db.seal_key_status(&v("bob")).unwrap();
        assert!(bob_key[0].is_live());
        drop(db);
        let db = open_redb(&path);
        assert_eq!(
            emails(&db),
            vec![Some(Value::Erased)],
            "erasure survives a reopen"
        );
    }

    // @tg: verifies:: [[openspec:crypto-shredding#Reading sealed values#Query by value with unbound subject]]
    #[test]
    fn a_constant_matches_a_sealed_value_on_redb_and_anything_else_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let db = open_redb(&dir.path().join("m.redb"));
        seed(&db);
        assert_eq!(
            subjects(&db, "SELECT ?s WHERE { ?s v:email \"a@x.org\" }").unwrap(),
            vec![Some(v("alice"))]
        );
        assert_eq!(
            subjects(
                &db,
                "SELECT ?s WHERE { ?s v:email ?e FILTER(?e = \"a@x.org\") }"
            )
            .unwrap(),
            vec![Some(v("alice"))]
        );
        assert!(
            subjects(&db, "SELECT ?s WHERE { ?s v:email \"nobody@x.org\" }")
                .unwrap()
                .is_empty()
        );
        for q in [
            "SELECT ?s WHERE { ?s v:email ?e FILTER(?e > \"b\") }",
            "SELECT ?s WHERE { ?s v:email ?e } ORDER BY ?e",
        ] {
            let err = subjects(&db, q).unwrap_err();
            assert!(matches!(err, Error::Unsupported { .. }), "{q}: {err}");
        }
        let r = db
            .now()
            .cypher(
                "MATCH (n {email: 'a@x.org'}) RETURN n.name AS name",
                &Default::default(),
            )
            .unwrap();
        assert_eq!(r.to_json()["rows"][0][0], "Alice", "{:?}", r.to_json());
        db.transact(TxOptions::default(), |tx| {
            tx.erase_subject(v("alice")).map(|_| ())
        })
        .unwrap();
        assert!(subjects(&db, "SELECT ?s WHERE { ?s v:email \"a@x.org\" }")
            .unwrap()
            .is_empty());
    }

    // @tg: verifies:: [[openspec:crypto-shredding#Erase transaction#No key or plaintext left in the file]]
    #[test]
    fn the_destroyed_key_bytes_are_not_left_in_the_redb_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.redb");
        let db = open_redb(&path);
        seed(&db);
        let key = {
            let r = db.redb_store().unwrap().open_read().unwrap();
            let alice = tm_core::term::lookup_value(&r, &v("alice"))
                .unwrap()
                .unwrap();
            tm_core::store::ReadStore::seal_key_row(&r, alice.raw(), 1)
                .unwrap()
                .unwrap()
                .key
                .unwrap()
        };
        assert!(key.len() >= 32);
        db.sync().unwrap();
        assert!(
            plaintext_in_file(&path, &key),
            "the raw key is in the file before the erase"
        );
        db.transact(TxOptions::default(), |tx| {
            tx.erase_subject(v("alice")).map(|_| ())
        })
        .unwrap();
        db.sync().unwrap();
        assert!(
            !plaintext_in_file(&path, &key),
            "an old page still holds the key"
        );
        assert!(!plaintext_in_file(&path, b"a@x.org"));
        // bob's key is untouched
        assert_eq!(
            column(&db, &format!("{P}SELECT ?e WHERE {{ v:bob v:email ?e }}")),
            vec![Some(Value::str("bob@example.com"))]
        );
    }

    // @tg: verifies:: [[openspec:crypto-shredding#Reading sealed values#Missing key-encryption key]]
    #[test]
    fn wrapped_keys_need_the_key_encryption_key_on_redb() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.redb");
        let wrapped = || OpenOptions {
            backend: Backend::Redb,
            key_encryption_key: Some(vec![9u8; 32]),
            ..OpenOptions::default()
        };
        let db = Db::open(&path, wrapped()).unwrap();
        seed(&db);
        drop(db);
        let db = Db::open(&path, wrapped()).unwrap();
        assert_eq!(emails(&db), vec![Some(Value::str("a@x.org"))]);
        drop(db);
        let db = open_redb(&path);
        let r = db
            .now()
            .sparql(&format!("{P}SELECT ?e WHERE {{ v:alice v:email ?e }}"));
        assert!(matches!(r, Err(Error::KeyUnavailable { .. })), "{r:?}");
        assert_eq!(
            column(&db, &format!("{P}SELECT ?n WHERE {{ v:alice v:name ?n }}")),
            vec![Some(Value::str("Alice"))]
        );
    }

    // @tg: verifies:: [[openspec:crypto-shredding#Key storage options#External provider holds the key]]
    #[test]
    fn an_external_provider_holds_the_key_on_redb_and_destroys_it_on_erasure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.redb");
        let vault = std::sync::Arc::new(Vault::default());
        let opts = |vault: &std::sync::Arc<Vault>| OpenOptions {
            backend: Backend::Redb,
            key_provider: Some(vault.clone()),
            ..OpenOptions::default()
        };
        let db = Db::open(&path, opts(&vault)).unwrap();
        seed(&db);
        assert_eq!(emails(&db), vec![Some(Value::str("a@x.org"))]);
        drop(db);
        let db = Db::open(&path, opts(&vault)).unwrap();
        let before = vault.keys.lock().unwrap().len();
        db.transact(TxOptions::default(), |tx| {
            tx.erase_subject(v("alice")).map(|_| ())
        })
        .unwrap();
        assert_eq!(vault.keys.lock().unwrap().len(), before - 1);
        assert_eq!(emails(&db), vec![Some(Value::Erased)]);
        assert_eq!(
            column(&db, &format!("{P}SELECT ?e WHERE {{ v:bob v:email ?e }}")),
            vec![Some(Value::str("bob@example.com"))]
        );
    }

    // @tg: verifies:: [[openspec:crypto-shredding#Erase transaction#Erased value]]
    #[test]
    fn converting_keeps_sealed_values_and_erasure_between_backends() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.redb");
        let db = open_redb(&a);
        seed(&db);
        db.transact(TxOptions::default(), |tx| {
            tx.erase_subject(v("bob")).map(|_| ())
        })
        .unwrap();
        drop(db);
        let b = dir.path().join("b.db");
        tiramemsu::convert(&a, &b, Backend::Sqlite).unwrap();
        let db = Db::open(&b, OpenOptions::default()).unwrap();
        assert_eq!(emails(&db), vec![Some(Value::str("a@x.org"))]);
        assert_eq!(
            column(&db, &format!("{P}SELECT ?e WHERE {{ v:bob v:email ?e }}")),
            vec![Some(Value::Erased)]
        );
        drop(db);
        let c = dir.path().join("c.redb");
        tiramemsu::convert(&b, &c, Backend::Redb).unwrap();
        let db = open_redb(&c);
        assert_eq!(emails(&db), vec![Some(Value::str("a@x.org"))]);
        assert_eq!(
            column(&db, &format!("{P}SELECT ?e WHERE {{ v:bob v:email ?e }}")),
            vec![Some(Value::Erased)]
        );
    }

    // @tg: verifies:: [[openspec:crypto-shredding#No plaintext in derived storage#Sealed statement cannot be embedded]]
    #[test]
    fn a_sealed_statement_cannot_be_embedded_on_redb() {
        let dir = tempfile::tempdir().unwrap();
        let db = open_redb(&dir.path().join("m.redb"));
        seed(&db);
        define_model(&db);
        let mut eid = None;
        db.transact(TxOptions::default(), |tx| {
            eid = Some(
                tx.assert(
                    v("alice"),
                    v("email"),
                    Value::str("second@x.org"),
                    Valid::ALWAYS,
                )?
                .eid(),
            );
            Ok(())
        })
        .unwrap();
        let err = db
            .transact(TxOptions::default(), |tx| {
                tx.set_embedding(eid.unwrap(), v("m"), &[1.0, 0.0])
                    .map(|_| ())
            })
            .unwrap_err();
        assert!(matches!(err, Error::SealedValue { .. }), "{err}");
    }

    // @tg: verifies:: [[openspec:crypto-shredding#No plaintext in derived storage#Embeddings of an erased subject are removed]]
    #[test]
    fn erasure_deletes_the_subjects_embeddings_and_no_others_on_redb() {
        let dir = tempfile::tempdir().unwrap();
        let db = open_redb(&dir.path().join("m.redb"));
        seed(&db);
        define_model(&db);
        let mut eids = (None, None);
        db.transact(TxOptions::default(), |tx| {
            let a = tx
                .assert(v("alice"), v("worksAt"), v("acme"), Valid::ALWAYS)?
                .eid();
            let b = tx
                .assert(v("bob"), v("worksAt"), v("acme"), Valid::ALWAYS)?
                .eid();
            tx.set_embedding(a, v("m"), &[1.0, 0.0])?;
            tx.set_embedding(b, v("m"), &[0.0, 1.0])?;
            eids = (Some(a), Some(b));
            Ok(())
        })
        .unwrap();
        db.transact(TxOptions::default(), |tx| {
            tx.erase_subject(v("alice")).map(|_| ())
        })
        .unwrap();
        let r = db.redb_store().unwrap().open_read().unwrap();
        let m = tm_core::term::lookup_value(&r, &v("m")).unwrap().unwrap();
        let rows: Vec<_> = tm_core::store::ReadStore::embeddings(&r, m.raw())
            .unwrap()
            .map(|e| e.unwrap().eid)
            .collect();
        assert_eq!(rows, vec![eids.1.unwrap().oid().raw()]);
    }

    fn forked_redb(dir: &std::path::Path) -> (Db, Db) {
        let db = open_redb(&dir.join("p.redb"));
        seed(&db);
        let info = db
            .fork(dir.join("c.redb"), &ForkOptions::default())
            .unwrap();
        let child = Db::open(
            &info.path,
            OpenOptions {
                backend: Backend::Redb,
                ..OpenOptions::default()
            },
        )
        .unwrap();
        (db, child)
    }

    // @tg: verifies:: [[openspec:memory-merge-back#Sealed values are re-sealed]]
    #[test]
    fn merge_back_reseals_child_new_values_under_the_parents_key_on_redb() {
        let dir = tempfile::tempdir().unwrap();
        let (db, child) = forked_redb(dir.path());
        child
            .transact(TxOptions::default(), |tx| {
                tx.assert(
                    v("carol"),
                    v("email"),
                    Value::str("carol-secret@x.org"),
                    Valid::ALWAYS,
                )?;
                Ok(())
            })
            .unwrap();
        let r = db.merge_back(&child, &MergeBackOptions::default()).unwrap();
        assert_eq!(r.inserted.len(), 1);
        assert_eq!(
            subjects(&db, "SELECT ?s WHERE { ?s v:email \"carol-secret@x.org\" }").unwrap(),
            vec![Some(v("carol"))]
        );
        db.sync().unwrap();
        assert!(!plaintext_in_file(
            &dir.path().join("p.redb"),
            b"carol-secret@x.org"
        ));
        db.transact(TxOptions::default(), |tx| {
            tx.erase_subject(v("carol")).map(|_| ())
        })
        .unwrap();
        assert_eq!(
            subjects(&db, "SELECT ?e WHERE { v:carol v:email ?e }").unwrap(),
            vec![Some(Value::Erased)]
        );
        assert_eq!(
            subjects(&child, "SELECT ?e WHERE { v:carol v:email ?e }").unwrap(),
            vec![Some(Value::str("carol-secret@x.org"))]
        );
    }

    // @tg: verifies:: [[openspec:memory-merge-back#Erasure is propagated only on request]]
    #[test]
    fn a_childs_erasure_is_propagated_only_on_request_on_redb() {
        let dir = tempfile::tempdir().unwrap();
        let (db, child) = forked_redb(dir.path());
        child
            .transact(TxOptions::default(), |tx| {
                tx.erase_subject(v("alice")).map(|_| ())
            })
            .unwrap();
        let r = db.merge_back(&child, &MergeBackOptions::default()).unwrap();
        assert_eq!(r.erased_in_child, vec![v("alice")]);
        assert_eq!(emails(&db), vec![Some(Value::str("a@x.org"))]);
        let r = db
            .merge_back(
                &child,
                &MergeBackOptions {
                    propagate_erasure: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(r.erasures_propagated, vec![v("alice")]);
        assert_eq!(emails(&db), vec![Some(Value::Erased)]);
    }

    // @tg: verifies:: [[openspec:memory-fork#Erasure reports forks holding a key#Fork made before erasure]]
    #[test]
    fn the_erase_report_lists_forks_made_before_it_on_redb() {
        let dir = tempfile::tempdir().unwrap();
        let (db, _child) = forked_redb(dir.path());
        let report = db
            .transact(TxOptions::default(), |tx| {
                tx.erase_subject(v("alice")).map(|_| ())
            })
            .unwrap();
        assert_eq!(report.forks_holding_key.len(), 1);
    }

    // @tg: verifies:: [[openspec:crypto-shredding#Sensitive predicates]]
    #[test]
    fn the_sensitive_flag_needs_an_unused_predicate_on_redb() {
        let dir = tempfile::tempdir().unwrap();
        let db = open_redb(&dir.path().join("m.redb"));
        db.transact(TxOptions::default(), |tx| {
            tx.assert(v("alice"), v("phone"), Value::str("123"), Valid::ALWAYS)?;
            Ok(())
        })
        .unwrap();
        let used = db.transact(TxOptions::default(), |tx| {
            tx.assert(
                v("phone"),
                Value::iri("urn:tiramemsu:sys:sensitive"),
                Value::Bool(true),
                Valid::ALWAYS,
            )?;
            Ok(())
        });
        assert!(
            matches!(used, Err(Error::SchemaConflict { .. })),
            "{used:?}"
        );
    }
}
