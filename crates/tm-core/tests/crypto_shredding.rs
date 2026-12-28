//! Spec `crypto-shredding`: sensitive predicates, sealed values and erasure, on the
//! SQLite core (OpenSpec change `add-crypto-shredding`).

mod common;
use common::*;

use tm_core::*;

fn mark_sensitive(db: &mut TestDb, name: &str) {
    db.tx(|tx| {
        tx.assert(
            iri(name),
            sys("sensitive"),
            Value::Bool(true),
            Valid::ALWAYS,
        )
        .map(|_| ())
    });
}

fn assert_email(db: &mut TestDb, who: &str, email: &str) -> TxReport {
    db.tx(|tx| {
        tx.assert(iri(who), iri("email"), lit(email), Valid::ALWAYS)
            .map(|_| ())
    })
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

// @tg: verifies:: [[openspec:crypto-shredding#Sensitive predicates#Marking an unused predicate]]
host_test! {
    fn marking_an_unused_predicate(db) {
        mark_sensitive(db, "email");
        let row = db.rows("SELECT count(*) FROM triple");
        assert_eq!(row[0][0], tm_core::exec::SqlValue::Integer(1));
    }
}

// @tg: verifies:: [[openspec:crypto-shredding#Sensitive predicates#Predicate with history is refused]]
host_test! {
    fn a_predicate_with_history_is_refused(db) {
        let r = db.tx(|tx| {
            let e = tx.assert(iri("alice"), iri("email"), lit("a@x.org"), Valid::ALWAYS)?.eid();
            tx.retract(e)?;
            Ok(())
        });
        let old = r.asserted[0];
        let before = db.count("triple");
        let res = db.try_tx(|tx| {
            tx.assert(iri("email"), sys("sensitive"), Value::Bool(true), Valid::ALWAYS)
                .map(|_| ())
        });
        assert_err!(res, Error::SchemaConflict { violating } if violating == vec![old]);
        assert_eq!(db.count("triple"), before, "a refused flag leaves no trace");
    }
}

// @tg: verifies:: [[openspec:crypto-shredding#Sensitive predicates#Flag is permanent]]
host_test! {
    fn the_flag_is_permanent(db) {
        mark_sensitive(db, "email");
        let flag = db.now_eids()[0];
        let res = db.try_tx(|tx| tx.retract(flag).map(|_| ()));
        assert_err!(res, Error::Unsupported { .. });
        assert!(db.is_live(flag));
        let res = db.try_tx(|tx| {
            tx.supersede(flag, Patch::object(Value::Bool(true))).map(|_| ())
        });
        assert!(res.is_err());
        assert!(db.is_live(flag));
    }
}

// @tg: verifies:: [[openspec:crypto-shredding#Sensitive predicates#Flag is permanent]]
host_test! {
    fn sensitive_and_unique_do_not_combine(db) {
        mark_sensitive(db, "email");
        let res = db.try_tx(|tx| {
            tx.assert(iri("email"), sys("unique"), Value::Bool(true), Valid::ALWAYS).map(|_| ())
        });
        assert_err!(res, Error::Unsupported { .. });
        db.tx(|tx| {
            tx.assert(iri("ssn"), sys("unique"), Value::Bool(true), Valid::ALWAYS).map(|_| ())
        });
        let res = db.try_tx(|tx| {
            tx.assert(iri("ssn"), sys("sensitive"), Value::Bool(true), Valid::ALWAYS).map(|_| ())
        });
        assert_err!(res, Error::Unsupported { .. });
    }
}

// @tg: verifies:: [[openspec:crypto-shredding#Sealed values#Idempotent sealed assert]]
host_test! {
    fn sealed_assert_is_idempotent_and_never_plaintext(db) {
        mark_sensitive(db, "email");
        let first = assert_email(db, "alice", "a@x.org");
        let e = first.asserted[0];
        let o = db.row(e).o;
        assert_eq!(o.tag().unwrap(), Tag::Sealed);
        assert_eq!(db.decode(o), lit("a@x.org"));
        let again = assert_email(db, "alice", "a@x.org");
        assert!(again.asserted.is_empty());
        assert_eq!(again.existing, vec![e]);
        // no term row holds the plaintext
        let lexes = db.rows("SELECT lex FROM term");
        assert!(lexes.iter().all(|r| !r[0].as_str().unwrap().contains("a@x.org")));
        assert_eq!(db.scalar("SELECT count(*) FROM term WHERE tag = 15"), 1);
        assert_eq!(db.scalar("SELECT count(*) FROM seal_key"), 1);
        // another subject gets another key and another ciphertext
        let bob = assert_email(db, "bob", "a@x.org");
        assert_ne!(db.row(bob.asserted[0]).o, o);
        assert_eq!(db.scalar("SELECT count(*) FROM seal_key"), 2);
    }
}

// @tg: verifies:: [[openspec:crypto-shredding#Sealed values#Node object refused]]
host_test! {
    fn a_node_object_is_refused(db) {
        mark_sensitive(db, "email");
        let res = db.try_tx(|tx| {
            tx.assert(iri("alice"), iri("email"), iri("bob"), Valid::ALWAYS).map(|_| ())
        });
        assert_err!(res, Error::InvalidTerm { .. });
        let res = db.try_tx(|tx| {
            let id = tx.encode(iri("bob"))?;
            tx.assert(iri("alice"), iri("email"), id, Valid::ALWAYS).map(|_| ())
        });
        assert_err!(res, Error::InvalidTerm { .. });
    }
}

// @tg: verifies:: [[openspec:crypto-shredding#Sealed values#Node object refused]]
host_test! {
    fn a_sealed_id_cannot_be_passed_directly(db) {
        mark_sensitive(db, "email");
        let e = assert_email(db, "alice", "a@x.org").asserted[0];
        let sealed = db.row(e).o;
        // not under a predicate that is not sensitive
        let res = db.try_tx(|tx| {
            tx.assert(iri("alice"), iri("nick"), sealed, Valid::ALWAYS).map(|_| ())
        });
        assert_err!(res, Error::InvalidTerm { .. });
    }
}

// @tg: verifies:: [[openspec:crypto-shredding#Sealed values#Annotation shares the fact's key]]
host_test! {
    fn an_annotation_uses_the_facts_subject_key(db) {
        mark_sensitive(db, "note");
        let (e1, note) = {
            let mut ids = None;
            db.tx(|tx| {
                let e1 = tx.assert(iri("alice"), iri("worksAt"), iri("acme"), Valid::ALWAYS)?.eid();
                let n = tx.assert(e1, iri("note"), lit("confidential"), Valid::ALWAYS)?.eid();
                ids = Some((e1, n));
                Ok(())
            });
            ids.unwrap()
        };
        let o = db.row(note).o;
        assert_eq!(db.decode(o), lit("confidential"));
        let alice = db.id(&iri("alice"));
        let _ = e1;
        assert_eq!(
            db.scalar(&format!("SELECT count(*) FROM seal_key WHERE subject = {}", alice.raw())),
            1
        );
        assert_eq!(db.scalar("SELECT count(*) FROM seal_key"), 1);
    }
}

// @tg: verifies:: [[openspec:crypto-shredding#Erase transaction#Erased value]]
host_test! {
    fn an_erased_value_reads_as_erased_and_history_remains(db) {
        mark_sensitive(db, "email");
        let e = assert_email(db, "alice", "a@x.org").asserted[0];
        let (o, t_add) = {
            let r = db.row(e);
            (r.o, r.t_add)
        };
        let report = db.tx(|tx| {
            assert!(tx.erase_subject(iri("alice"))?);
            tx.meta(sys("reason"), lit("GDPR request"))?;
            Ok(())
        });
        assert_eq!(report.erased.len(), 1);
        assert_eq!(db.decode(o), Value::Erased);
        assert!(db.is_live(e), "the statement and its eid stay");
        assert_eq!(db.row(e).t_add, t_add);
        assert!(db.as_of(t_add.0).iter().any(|r| r.eid == e));
        // erasing again, or a subject with no key, is a no-op
        let report = db.tx(|tx| {
            assert!(!tx.erase_subject(iri("alice"))?);
            assert!(!tx.erase_subject(iri("nobody"))?);
            Ok(())
        });
        assert!(report.erased.is_empty());
    }
}

// @tg: verifies:: [[openspec:crypto-shredding#Erase transaction#New data after erasure]]
host_test! {
    fn new_data_after_erasure_uses_a_new_key(db) {
        mark_sensitive(db, "email");
        let old = assert_email(db, "alice", "a@x.org").asserted[0];
        db.tx(|tx| tx.erase_subject(iri("alice")).map(|_| ()));
        let new = assert_email(db, "alice", "new@x.org").asserted[0];
        let (new_o, old_o) = (db.row(new).o, db.row(old).o);
        assert_eq!(db.decode(new_o), lit("new@x.org"));
        assert_eq!(db.decode(old_o), Value::Erased);
        assert_eq!(
            db.rows("SELECT generation, destroyed_t IS NULL FROM seal_key ORDER BY generation")
                .iter()
                .map(|r| (r[0].as_i64().unwrap(), r[1].as_i64().unwrap()))
                .collect::<Vec<_>>(),
            vec![(1, 0), (2, 1)]
        );
    }
}

// @tg: verifies:: [[openspec:crypto-shredding#Erase transaction#No key or plaintext left in the file]]
#[test]
fn no_key_or_plaintext_is_left_in_the_file() {
    let mut db = TestDb::new(HostKind::Rusqlite);
    mark_sensitive(&mut db, "email");
    let plaintext = "erase-me-please@example.org";
    assert_email(&mut db, "alice", plaintext);
    let key: Vec<u8> = db
        .raw()
        .query_row("SELECT key FROM seal_key", [], |r| r.get(0))
        .unwrap();
    assert_eq!(key.len(), 64);
    // make the key reach the main file, so erasure has to overwrite it there
    db.raw()
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    let bytes = std::fs::read(&db.path).unwrap();
    assert!(
        contains(&bytes, &key),
        "the key is in the file before erasure"
    );
    assert!(
        !contains(&bytes, plaintext.as_bytes()),
        "plaintext is never stored"
    );

    db.tx(|tx| tx.erase_subject(iri("alice")).map(|_| ()));
    db.raw()
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    db.close();
    let mut wal = db.path.clone().into_os_string();
    wal.push("-wal");
    let wal = std::fs::read(wal).unwrap_or_default();
    let bytes = std::fs::read(&db.path).unwrap();
    for (name, hay) in [("database", &bytes), ("wal", &wal)] {
        assert!(
            !contains(hay, &key),
            "the destroyed key survives in the {name}"
        );
        assert!(
            !contains(hay, plaintext.as_bytes()),
            "plaintext in the {name}"
        );
    }
}

// @tg: verifies:: [[openspec:crypto-shredding#Sealed values#Node object refused]]
host_test! {
    fn a_transaction_subject_cannot_be_sealed(db) {
        mark_sensitive(db, "email");
        let res = db.try_tx(|tx| tx.meta(iri("email"), lit("a@x.org")).map(|_| ()));
        assert_err!(res, Error::Unsupported { .. });
        assert_eq!(db.scalar("SELECT count(*) FROM seal_key"), 0);
    }
}

// @tg: verifies:: [[openspec:crypto-shredding#No plaintext in derived storage]]
host_test! {
    fn a_sensitive_predicate_cannot_be_a_volatile_key(db) {
        mark_sensitive(db, "email");
        let res = db.try_tx(|tx| tx.set_volatile(iri("alice"), iri("email"), Value::Int(1)));
        assert_err!(res, Error::InvalidTerm { .. });
        db.tx(|tx| tx.set_volatile(iri("alice"), iri("seen"), Value::Int(1)));
    }
}

// @tg: verifies:: [[openspec:crypto-shredding#Key storage options#Key rows cannot be deleted]]
host_test! {
    fn a_rolled_back_transaction_leaves_no_key(db) {
        mark_sensitive(db, "email");
        let res = db.try_tx(|tx| {
            tx.assert(iri("alice"), iri("email"), lit("a@x.org"), Valid::ALWAYS)?;
            Err(Error::Cancelled)
        });
        assert!(res.is_err());
        assert_eq!(db.scalar("SELECT count(*) FROM seal_key"), 0);
        assert_eq!(db.scalar("SELECT count(*) FROM term WHERE tag = 15"), 0);
        // the same value seals fine afterwards, with a fresh key
        let e = assert_email(db, "alice", "a@x.org").asserted[0];
        let o = db.row(e).o;
        assert_eq!(db.decode(o), lit("a@x.org"));
        assert_eq!(db.scalar("SELECT count(*) FROM seal_key"), 1);
    }
}
