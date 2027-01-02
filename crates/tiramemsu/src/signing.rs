//! Signed fact bundles (OpenSpec change `add-signed-bundles`).
//!
//! A [`SignedBundle`] is a [`Bundle`] with an Ed25519 signature over the RFC 8785
//! canonical JSON of `{"alg", "bundle", "keyId", "signedAt"}`. Verification and the
//! trust policy run in the facade before the writer is taken, so `tm-core` has no
//! cryptography and a forged bundle costs no lock and burns no id.

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde_json::{json, Value as J};
use tm_core::{vocab, Bundle, Error, ImportReport, Result, TxReport, Value};

use crate::bundle::BundleFormat;
use crate::db::Db;
use crate::review::BundlePreview;

/// The format string of the signed envelope.
pub const SIGNED_BUNDLE_FORMAT: &str = "tiramemsu-signed-bundle/1";

const ALG: &str = "Ed25519";
const KEY_ID_PREFIX: &str = "urn:tiramemsu:key:ed25519:";

/// A bundle and the signature of the agent that produced it.
#[derive(Clone, Debug, PartialEq)]
pub struct SignedBundle {
    /// The signed bundle.
    pub bundle: Bundle,
    /// The signer's public key.
    pub public_key: [u8; 32],
    /// When it was signed, epoch milliseconds (chosen by the signer).
    pub signed_at: i64,
    /// The signature.
    pub sig: [u8; 64],
}

/// Who may sign what an agent accepts.
#[derive(Clone, Debug, Default)]
pub struct TrustPolicy {
    /// The keys that are trusted. Empty accepts any valid signature (integrity
    /// only; the key id is still recorded).
    pub trusted: Vec<VerifyingKey>,
    /// Refuse a bundle that is not signed.
    pub require_signature: bool,
}

impl TrustPolicy {
    /// Refuses an unsigned bundle when a signature is required.
    ///
    /// # Errors
    ///
    /// [`Error::SignatureRequired`].
    pub fn check_unsigned(&self) -> Result<()> {
        if self.require_signature {
            return Err(Error::SignatureRequired);
        }
        Ok(())
    }
}

/// The key id of a public key: `urn:tiramemsu:key:ed25519:<hex>`.
pub fn key_id(public_key: &[u8; 32]) -> String {
    let mut s = String::from(KEY_ID_PREFIX);
    for b in public_key {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

pub(crate) fn invalid(reason: impl Into<String>) -> Error {
    Error::SignatureInvalid {
        reason: reason.into(),
    }
}

/// RFC 8785 canonical form. Bundle JSON holds strings, integers, booleans, arrays
/// and objects only, so number formatting is the integer form; a float is refused.
pub(crate) fn canonical(j: &J, out: &mut String) -> Result<()> {
    match j {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Number(n) => {
            if n.is_f64() {
                return Err(invalid("a non-integer number cannot be canonicalised"));
            }
            out.push_str(&n.to_string());
        }
        J::String(s) => {
            out.push_str(&serde_json::to_string(s).map_err(|e| invalid(e.to_string()))?)
        }
        J::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(x, out)?;
            }
            out.push(']');
        }
        J::Object(m) => {
            // JCS sorts members by the UTF-16 code units of their names
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).map_err(|e| invalid(e.to_string()))?);
                out.push(':');
                canonical(&m[k], out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

/// The bytes that are signed.
fn signed_bytes(bundle: &Bundle, key_id: &str, signed_at: i64) -> Result<Vec<u8>> {
    let j = json!({
        "alg": ALG,
        "bundle": bundle.to_json(),
        "keyId": key_id,
        "signedAt": signed_at,
    });
    let mut s = String::new();
    canonical(&j, &mut s)?;
    Ok(s.into_bytes())
}

impl SignedBundle {
    /// Signs `bundle` with `key`.
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`] when the bundle cannot be canonicalised.
    pub fn sign(bundle: &Bundle, key: &SigningKey, signed_at: i64) -> Result<SignedBundle> {
        let public_key = key.verifying_key().to_bytes();
        let bytes = signed_bytes(bundle, &key_id(&public_key), signed_at)?;
        Ok(SignedBundle {
            bundle: bundle.clone(),
            public_key,
            signed_at,
            sig: key.sign(&bytes).to_bytes(),
        })
    }

    /// The signer's key id.
    pub fn signer(&self) -> String {
        key_id(&self.public_key)
    }

    /// Verifies the signature and returns the signer's key id.
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`] when the bundle, the signing time or the key
    /// changed, or the key is not a valid Ed25519 key.
    pub fn verify(&self) -> Result<String> {
        let key = VerifyingKey::from_bytes(&self.public_key).map_err(|e| invalid(e.to_string()))?;
        let id = self.signer();
        let bytes = signed_bytes(&self.bundle, &id, self.signed_at)?;
        key.verify(&bytes, &Signature::from_bytes(&self.sig))
            .map_err(|_| invalid("the signature does not match the bundle"))?;
        Ok(id)
    }

    /// Verifies and applies `policy`: the signature, then the trust list.
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`] or [`Error::UntrustedSigner`].
    pub fn check(&self, policy: &TrustPolicy) -> Result<String> {
        let id = self.verify()?;
        if !policy.trusted.is_empty()
            && !policy
                .trusted
                .iter()
                .any(|k| k.to_bytes() == self.public_key)
        {
            return Err(Error::UntrustedSigner { key_id: id });
        }
        Ok(id)
    }

    /// The envelope `tiramemsu-signed-bundle/1`.
    pub fn to_json(&self) -> J {
        json!({
            "format": SIGNED_BUNDLE_FORMAT,
            "bundle": self.bundle.to_json(),
            "signature": {
                "alg": ALG,
                "publicKey": B64.encode(self.public_key),
                "keyId": self.signer(),
                "signedAt": self.signed_at,
                "sig": B64.encode(self.sig),
            },
        })
    }

    /// Reads an envelope back. The signature is not checked: call
    /// [`SignedBundle::verify`] or [`SignedBundle::check`].
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`] for a malformed envelope or a key id that is not
    /// the hash-free hex of the public key; the bundle's own errors otherwise.
    pub fn from_json(j: &J) -> Result<SignedBundle> {
        if j.get("format").and_then(J::as_str) != Some(SIGNED_BUNDLE_FORMAT) {
            return Err(invalid(format!(
                "the format must be {SIGNED_BUNDLE_FORMAT}"
            )));
        }
        let sig = j
            .get("signature")
            .ok_or_else(|| invalid("`signature` is missing"))?;
        if sig.get("alg").and_then(J::as_str) != Some(ALG) {
            return Err(invalid("only Ed25519 is supported"));
        }
        let bytes = |name: &str, len: usize| -> Result<Vec<u8>> {
            let s = sig
                .get(name)
                .and_then(J::as_str)
                .ok_or_else(|| invalid(format!("`{name}` is missing")))?;
            let b = B64
                .decode(s)
                .map_err(|_| invalid(format!("`{name}` is not base64url")))?;
            if b.len() != len {
                return Err(invalid(format!("`{name}` must be {len} bytes")));
            }
            Ok(b)
        };
        let public_key: [u8; 32] = bytes("publicKey", 32)?.try_into().expect("length checked");
        let sig_bytes: [u8; 64] = bytes("sig", 64)?.try_into().expect("length checked");
        let signed_at = sig
            .get("signedAt")
            .and_then(J::as_i64)
            .ok_or_else(|| invalid("`signedAt` must be an integer"))?;
        if sig.get("keyId").and_then(J::as_str) != Some(&key_id(&public_key)) {
            return Err(invalid("`keyId` does not belong to `publicKey`"));
        }
        let bundle = Bundle::from_json(
            j.get("bundle")
                .ok_or_else(|| invalid("`bundle` is missing"))?,
        )?;
        Ok(SignedBundle {
            bundle,
            public_key,
            signed_at,
            sig: sig_bytes,
        })
    }
}

/// Applies a verified signed bundle inside a transaction.
pub trait SignedImport {
    /// Imports `signed` with ordinary bundle semantics, records the signer as
    /// `(tx sys:source <keyId>)`, and, with `confirm_existing`, confirms each
    /// statement the import found already in place, so the signer also counts as a
    /// confirming source for what the memory already held.
    ///
    /// The signature is checked here too, but a caller that wants no writer taken
    /// for a forged bundle verifies first (see [`Db::import_signed_bundle`]).
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`], [`Error::UntrustedSigner`] and the import's own.
    fn import_signed_bundle(
        &mut self,
        signed: &SignedBundle,
        policy: &TrustPolicy,
        confirm_existing: bool,
    ) -> Result<ImportReport>;
}

impl SignedImport for tm_core::TxHandle<'_> {
    // @tg: implements:: [[openspec:signed-bundles#Import under a trust policy]]
    fn import_signed_bundle(
        &mut self,
        signed: &SignedBundle,
        policy: &TrustPolicy,
        confirm_existing: bool,
    ) -> Result<ImportReport> {
        let signer = signed.check(policy)?;
        let report = self.import_bundle(&signed.bundle)?;
        self.meta(Value::iri(vocab::SYS_SOURCE), Value::iri(signer))?;
        if confirm_existing {
            for s in report.statements.iter().filter(|s| !s.new) {
                self.confirm(s.eid)?;
            }
        }
        Ok(report)
    }
}

impl Db {
    /// Verifies `signed` against `policy`, then imports it in one transaction. A
    /// bad or untrusted signature fails before the writer is taken and burns no id.
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`], [`Error::UntrustedSigner`] and the import's own.
    // @tg: implements:: [[openspec:signed-bundles#Import under a trust policy]]
    pub fn import_signed_bundle(
        &self,
        signed: &SignedBundle,
        policy: &TrustPolicy,
        confirm_existing: bool,
    ) -> Result<(TxReport, ImportReport)> {
        signed.check(policy)?;
        let mut imported = None;
        let report = self.transact(Default::default(), |tx| {
            imported = Some(tx.import_signed_bundle(signed, policy, confirm_existing)?);
            Ok(())
        })?;
        Ok((report, imported.expect("the body ran")))
    }

    /// What importing `signed` would do, with the signer's key id. The verification
    /// result is an error, not a preview: a forged bundle shows nothing.
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`], [`Error::UntrustedSigner`] and the preview's own.
    pub fn preview_signed_bundle(
        &self,
        signed: &SignedBundle,
        policy: &TrustPolicy,
    ) -> Result<(String, BundlePreview)> {
        let signer = signed.check(policy)?;
        Ok((signer, self.preview_bundle(&signed.bundle)?))
    }
}
