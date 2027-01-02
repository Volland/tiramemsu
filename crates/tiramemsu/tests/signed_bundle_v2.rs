//! Composite signed bundles (OpenSpec change `add-signed-bundle-v2`).
#![cfg(feature = "signing-pq")]

use serde_json::{json, Value as J};
use tiramemsu::*;

fn v(s: &str) -> Value {
    Value::iri(format!("urn:tiramemsu:v:{s}"))
}

fn open(dir: &std::path::Path, name: &str) -> Db {
    Db::open(dir.join(name), OpenOptions::default()).unwrap()
}

fn ckey(n: u8) -> CompositeSigningKey {
    CompositeSigningKey::from_seeds(&[n; 32], &[n.wrapping_add(100); 32])
}

fn source_bundle(db: &Db) -> Bundle {
    let r = db
        .transact(TxOptions::default(), |tx| {
            tx.assert(v("alice"), v("worksAt"), v("acme"), Valid::ALWAYS)?;
            Ok(())
        })
        .unwrap();
    db.now().bundle(r.asserted[0]).unwrap()
}

/// Flips one bit of the base64url field at `path` of the envelope.
fn corrupt(j: &mut J, obj: &str, name: &str) {
    let s = j["signature"][obj][name].as_str().unwrap().to_string();
    let mut b = s.into_bytes();
    // the first character changes 6 bits of the first byte; any other character is a valid one
    b[0] = if b[0] == b'A' { b'B' } else { b'A' };
    j["signature"][obj][name] = J::String(String::from_utf8(b).unwrap());
}

// @tg: verifies:: [[openspec:signed-bundles#Composite envelope]]
#[test]
fn a_composite_envelope_round_trips_and_keeps_the_key_id() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = source_bundle(&open(dir.path(), "a.db"));
    let signed = SignedBundleV2::sign(&bundle, &ckey(1), 1_700_000_000_000).unwrap();
    let id = signed.verify().unwrap();
    assert!(id.starts_with("urn:tiramemsu:key:ed25519-mldsa65:"));
    let j = signed.to_json();
    assert_eq!(j["format"], "tiramemsu-signed-bundle/2");
    assert_eq!(j["signature"]["alg"], "Ed25519+ML-DSA-65");
    let text = serde_json::to_string_pretty(&j).unwrap();
    let back = SignedBundleV2::from_json(&serde_json::from_str::<J>(&text).unwrap()).unwrap();
    assert_eq!(back, signed);
    assert_eq!(back.verify().unwrap(), id);
}

// @tg: verifies:: [[openspec:signed-bundles#Composite envelope#Either half fails the envelope]]
#[test]
fn a_corrupted_half_fails_verification_whichever_half_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = source_bundle(&open(dir.path(), "a.db"));
    let signed = SignedBundleV2::sign(&bundle, &ckey(1), 1).unwrap();
    for name in ["ed25519", "mlDsa65"] {
        let mut j = signed.to_json();
        corrupt(&mut j, "sig", name);
        let got = SignedBundleV2::from_json(&j).unwrap().verify();
        assert!(
            matches!(got, Err(Error::SignatureInvalid { .. })),
            "a corrupted {name} signature"
        );
    }
    // a changed bundle or signing time breaks both
    let mut j = signed.to_json();
    j["signature"]["signedAt"] = json!(2);
    assert!(SignedBundleV2::from_json(&j).unwrap().verify().is_err());
    // another composite key with the same halves swapped in fails too
    let mut other = signed.clone();
    other.public_key = ckey(2).public_key();
    assert!(other.verify().is_err());
    // the halves of two keys do not mix: Ed25519 of key 1 with ML-DSA of key 2
    let two = SignedBundleV2::sign(&bundle, &ckey(2), 1).unwrap();
    let mut mixed = signed.clone();
    mixed.sig_ml_dsa_65 = two.sig_ml_dsa_65.clone();
    assert!(mixed.verify().is_err());
}

// @tg: verifies:: [[openspec:signed-bundles#Composite envelope#Envelope versions stay apart]]
#[test]
fn the_two_envelope_versions_are_not_mistaken_for_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = source_bundle(&open(dir.path(), "a.db"));
    let v2 = SignedBundleV2::sign(&bundle, &ckey(1), 1)
        .unwrap()
        .to_json();
    assert!(matches!(
        SignedBundle::from_json(&v2),
        Err(Error::SignatureInvalid { .. })
    ));
    let v1 = SignedBundle::sign(&bundle, &SigningKey::from_bytes(&[1; 32]), 1)
        .unwrap()
        .to_json();
    assert!(matches!(
        SignedBundleV2::from_json(&v1),
        Err(Error::SignatureInvalid { .. })
    ));
    // `/2` with another `alg` is refused before any verification
    let mut j = SignedBundleV2::sign(&bundle, &ckey(1), 1)
        .unwrap()
        .to_json();
    j["signature"]["alg"] = json!("Ed25519");
    assert!(SignedBundleV2::from_json(&j).is_err());
}

// @tg: verifies:: [[openspec:signed-bundles#Composite envelope#Import under a trust policy]]
#[test]
fn a_composite_import_checks_the_trust_policy_and_records_the_signer() {
    let dir = tempfile::tempdir().unwrap();
    let a = open(dir.path(), "a.db");
    let b = open(dir.path(), "b.db");
    let bundle = source_bundle(&a);
    let signed = SignedBundleV2::sign(&bundle, &ckey(1), 1).unwrap();
    let untrusting = CompositeTrustPolicy {
        trusted: vec![ckey(2).public_key()],
        require_signature: true,
    };
    assert!(matches!(
        b.import_signed_bundle_v2(&signed, &untrusting, false),
        Err(Error::UntrustedSigner { .. })
    ));
    let trusting = CompositeTrustPolicy {
        trusted: vec![ckey(1).public_key()],
        require_signature: true,
    };
    let (_, report) = b
        .import_signed_bundle_v2(&signed, &trusting, false)
        .unwrap();
    assert!(!report.statements.is_empty());
    let (id, _) = b.preview_signed_bundle_v2(&signed, &trusting).unwrap();
    assert_eq!(id, signed.signer());
}

// @tg: verifies:: [[openspec:signed-bundles#Composite key id#Foreign key id]]
#[test]
fn a_key_id_that_is_not_the_keys_is_a_malformed_envelope() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = source_bundle(&open(dir.path(), "a.db"));
    let mut j = SignedBundleV2::sign(&bundle, &ckey(1), 1)
        .unwrap()
        .to_json();
    j["signature"]["keyId"] = json!("urn:tiramemsu:key:ed25519-mldsa65:00");
    assert!(matches!(
        SignedBundleV2::from_json(&j),
        Err(Error::SignatureInvalid { .. })
    ));
}
