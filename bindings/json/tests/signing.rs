//! Signed bundles over the bridge (OpenSpec change `add-signed-bundles`).

use serde_json::{json, Value as J};
use tiramemsu_json::Database;

fn open(dir: &tempfile::TempDir, name: &str) -> Database {
    Database::open(dir.path().join(name).to_str().unwrap(), &J::Null).unwrap()
}

fn v(s: &str) -> J {
    json!({ "iri": format!("urn:tiramemsu:v:{s}") })
}

fn b64url(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..=c.len() {
            out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

// @tg: verifies:: [[openspec:signed-bundles#Signing and verification]] {level: integration}
// @tg: verifies:: [[openspec:signed-bundles#Import under a trust policy]] {level: integration}
#[test]
fn bundles_are_signed_verified_and_imported_under_a_policy() {
    let dir = tempfile::tempdir().unwrap();
    let src = open(&dir, "a.db");
    let dst = open(&dir, "b.db");
    let r = src
        .call(
            "transact",
            &json!({ "ops": [
                { "op": "assert", "s": v("dave"), "p": v("email"), "o": "d@x.org", "as": "m" }
            ]}),
        )
        .unwrap();
    let bundle = src
        .call("bundle", &json!({ "eid": r["refs"]["m"] }))
        .unwrap();
    let seed = |n: u8| b64url(&[n; 32]);
    let public = |n: u8| {
        // the public key of the seed, through the bridge's own envelope
        let s = src
            .call(
                "signBundle",
                &json!({ "bundle": bundle, "secretKey": seed(n), "signedAt": 1 }),
            )
            .unwrap();
        s["signature"]["publicKey"].as_str().unwrap().to_string()
    };
    let signed = src
        .call(
            "signBundle",
            &json!({ "bundle": bundle, "secretKey": seed(1), "signedAt": 5 }),
        )
        .unwrap();
    assert_eq!(signed["format"], "tiramemsu-signed-bundle/1");
    let ok = dst
        .call("verifyBundle", &json!({ "signed": signed }))
        .unwrap();
    assert_eq!(ok["valid"], true, "{ok}");
    let mut forged = signed.clone();
    forged["signature"]["signedAt"] = json!(6);
    let bad = dst
        .call("verifyBundle", &json!({ "signed": forged }))
        .unwrap();
    assert_eq!(
        (bad["valid"].clone(), bad["error"]["code"].clone()),
        (json!(false), json!("SignatureInvalid"))
    );
    let events = dst.call("events", &json!({ "since": 0 })).unwrap();

    // refused before any transaction opens
    for (op, code) in [
        (
            json!({ "op": "importBundle", "signed": forged }),
            "SignatureInvalid",
        ),
        (
            json!({ "op": "importBundle", "signed": signed, "trustedKeys": [public(2)] }),
            "UntrustedSigner",
        ),
        (
            json!({ "op": "importBundle", "bundle": bundle, "requireSignature": true }),
            "SignatureRequired",
        ),
    ] {
        let err = dst.call("transact", &json!({ "ops": [op] })).unwrap_err();
        assert_eq!(err.code(), code);
    }
    let err = dst
        .call(
            "previewBundle",
            &json!({ "signed": signed, "trustedKeys": [public(2)] }),
        )
        .unwrap_err();
    assert_eq!(err.code(), "UntrustedSigner");
    assert_eq!(dst.call("events", &json!({ "since": 0 })).unwrap(), events);

    let p = dst
        .call(
            "previewBundle",
            &json!({ "signed": signed, "trustedKeys": [public(1)] }),
        )
        .unwrap();
    assert_eq!(p["wouldCommit"], true);
    assert!(p["signer"]
        .as_str()
        .unwrap()
        .starts_with("urn:tiramemsu:key:ed25519:"));
    let done = dst
        .call("transact", &json!({ "ops": [
            { "op": "importBundle", "signed": signed, "trustedKeys": [public(1)], "requireSignature": true }
        ]}))
        .unwrap();
    assert_eq!(
        done["results"][0]["statements"].as_array().unwrap().len(),
        1
    );
    let src_rows = dst
        .call(
            "sparql",
            &json!({ "view": {"kind": "now"},
            "text": "SELECT ?k WHERE { ?t <urn:tiramemsu:sys:source> ?k }" }),
        )
        .unwrap();
    assert_eq!(src_rows["rows"][0]["k"]["iri"], p["signer"]);
}
