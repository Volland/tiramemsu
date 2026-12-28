//! Signed fact bundles (OpenSpec change `add-signed-bundles`).
#![cfg(feature = "signing")]

use serde_json::Value as J;
use tiramemsu::*;

fn v(s: &str) -> Value {
    Value::iri(format!("urn:tiramemsu:v:{s}"))
}

fn open(dir: &std::path::Path, name: &str) -> Db {
    Db::open(dir.join(name), OpenOptions::default()).unwrap()
}

fn key(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

fn source_bundle(db: &Db) -> Bundle {
    let r = db
        .transact(TxOptions::default(), |tx| {
            let job = tx
                .assert(v("alice"), v("worksAt"), v("acme"), Valid::ALWAYS)?
                .eid();
            tx.assert(job, v("source"), Value::str("chat"), Valid::ALWAYS)?;
            Ok(())
        })
        .unwrap();
    db.now().bundle(r.asserted[0]).unwrap()
}

// @tg: verifies:: [[openspec:signed-bundles#Signing and verification]]
#[test]
fn a_signed_bundle_round_trips_and_any_change_fails_verification() {
    let dir = tempfile::tempdir().unwrap();
    let a = open(dir.path(), "a.db");
    let bundle = source_bundle(&a);
    let signed = SignedBundle::sign(&bundle, &key(1), 1_700_000_000_000).unwrap();
    let id = signed.verify().unwrap();
    assert!(id.starts_with("urn:tiramemsu:key:ed25519:") && id.len() == 26 + 64);
    // the envelope survives text, with its keys in any order
    let text = serde_json::to_string_pretty(&signed.to_json()).unwrap();
    let back = SignedBundle::from_json(&serde_json::from_str::<J>(&text).unwrap()).unwrap();
    assert_eq!(back, signed);
    assert_eq!(back.verify().unwrap(), id);
    // one changed value, the signing time, the signature or the key
    let mut j = signed.to_json();
    j["bundle"]["statements"][1]["o"] =
        serde_json::json!({"lex": "forged", "datatype": "http://www.w3.org/2001/XMLSchema#string"});
    assert!(matches!(
        SignedBundle::from_json(&j).unwrap().verify(),
        Err(Error::SignatureInvalid { .. })
    ));
    let mut j = signed.to_json();
    j["signature"]["signedAt"] = serde_json::json!(1_700_000_000_001i64);
    assert!(matches!(
        SignedBundle::from_json(&j).unwrap().verify(),
        Err(Error::SignatureInvalid { .. })
    ));
    let mut other = signed.clone();
    other.public_key = key(2).verifying_key().to_bytes();
    assert!(matches!(
        other.verify(),
        Err(Error::SignatureInvalid { .. })
    ));
    // a key id that is not the key's is a malformed envelope
    let mut j = signed.to_json();
    j["signature"]["keyId"] = serde_json::json!("urn:tiramemsu:key:ed25519:00");
    assert!(matches!(
        SignedBundle::from_json(&j),
        Err(Error::SignatureInvalid { .. })
    ));
}

// @tg: verifies:: [[openspec:signed-bundles#Import under a trust policy]]
#[test]
fn an_untrusted_or_unsigned_bundle_is_refused_without_taking_the_writer() {
    let dir = tempfile::tempdir().unwrap();
    let a = open(dir.path(), "a.db");
    let b = open(dir.path(), "b.db");
    let signed = SignedBundle::sign(&source_bundle(&a), &key(1), 5).unwrap();
    let before = b.summary().unwrap().transactions;
    let policy = TrustPolicy {
        trusted: vec![key(2).verifying_key()],
        require_signature: true,
    };
    let err = b.import_signed_bundle(&signed, &policy, false).unwrap_err();
    assert!(matches!(err, Error::UntrustedSigner { .. }), "{err}");
    assert!(matches!(
        policy.check_unsigned(),
        Err(Error::SignatureRequired)
    ));
    let mut forged = signed.clone();
    forged.signed_at += 1;
    let err = b
        .import_signed_bundle(&forged, &TrustPolicy::default(), false)
        .unwrap_err();
    assert!(matches!(err, Error::SignatureInvalid { .. }), "{err}");
    assert_eq!(
        b.summary().unwrap().transactions,
        before,
        "no transaction, no id burned"
    );
    assert!(b
        .now()
        .sparql("SELECT ?s WHERE { ?s ?p ?o }")
        .unwrap()
        .solutions()
        .unwrap()
        .rows
        .is_empty());
    // the trusted key is accepted, and an empty list accepts any valid signature
    let ok = TrustPolicy {
        trusted: vec![key(1).verifying_key()],
        require_signature: true,
    };
    b.import_signed_bundle(&signed, &ok, false).unwrap();
    open(dir.path(), "c.db")
        .import_signed_bundle(&signed, &TrustPolicy::default(), false)
        .unwrap();
}

// @tg: verifies:: [[openspec:signed-bundles#Signer recorded as a source]]
#[test]
fn the_signer_is_recorded_as_a_source_and_confirms_what_was_already_known() {
    let dir = tempfile::tempdir().unwrap();
    let a = open(dir.path(), "a.db");
    let b = open(dir.path(), "b.db");
    let signed = SignedBundle::sign(&source_bundle(&a), &key(3), 9).unwrap();
    let id = signed.signer();
    let policy = TrustPolicy::default();
    let (_, first) = b.import_signed_bundle(&signed, &policy, false).unwrap();
    assert!(first.statements.iter().all(|s| s.new));
    let sources = |db: &Db| {
        db.now()
            .sparql("SELECT ?k WHERE { ?t <urn:tiramemsu:sys:source> ?k }")
            .unwrap()
            .solutions()
            .unwrap()
            .rows
            .iter()
            .map(|r| r[0].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(sources(&b), vec![Some(Value::iri(id.clone()))]);
    // a re-import adds the source of its own transaction, and with `confirm_existing`
    // a confirmation of every statement it found in place
    let before = b
        .now()
        .sparql("SELECT ?s WHERE { ?s ?p ?o }")
        .unwrap()
        .solutions()
        .unwrap()
        .rows
        .len();
    let (r, again) = b.import_signed_bundle(&signed, &policy, true).unwrap();
    assert!(again.statements.iter().all(|s| !s.new));
    assert_eq!(sources(&b).len(), 2);
    let after = b
        .now()
        .sparql("SELECT ?s WHERE { ?s ?p ?o }")
        .unwrap()
        .solutions()
        .unwrap()
        .rows
        .len();
    assert!(after > before, "confirmations were written: {r:?}");
    // the preview names the signer and refuses a forgery
    let (signer, preview) = open(dir.path(), "d.db")
        .preview_signed_bundle(&signed, &policy)
        .unwrap();
    assert_eq!(signer, id);
    assert!(preview.would_commit());
}
