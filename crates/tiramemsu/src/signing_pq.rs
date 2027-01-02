//! Composite signed bundles, `tiramemsu-signed-bundle/2` (OpenSpec change `add-signed-bundle-v2`).
//!
//! The envelope signs the same RFC 8785 object as `/1` with `alg` set to `Ed25519+ML-DSA-65`. The
//! signature is RFC 10073 `id-MLDSA65-Ed25519-SHA512`: with `M` the canonical bytes and `ctx` the
//! envelope format, `M' = Prefix ‖ Label ‖ len(ctx) ‖ ctx ‖ SHA-512(M)`; ML-DSA-65 signs `M'` with
//! context `Label` (hedged), Ed25519 signs `M'`. The envelope verifies only when both halves do.
//! `/1` is unchanged and still parsed by [`crate::SignedBundle`].

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use ml_dsa::{EncodedSignature, EncodedVerifyingKey, Keypair as _, MlDsa65};
use serde_json::{json, Value as J};
use sha2::{Digest, Sha256, Sha512};
use tm_core::{vocab, Bundle, Error, ImportReport, Result, TxReport, Value};

use crate::bundle::BundleFormat;
use crate::db::Db;
use crate::review::BundlePreview;
use crate::signing::{canonical, invalid};

/// The format string of the composite envelope.
pub const SIGNED_BUNDLE_FORMAT_V2: &str = "tiramemsu-signed-bundle/2";
/// The signature algorithm of the composite envelope.
pub const ALG_COMPOSITE: &str = "Ed25519+ML-DSA-65";

const KEY_ID_PREFIX: &str = "urn:tiramemsu:key:ed25519-mldsa65:";
const PREFIX: &[u8] = b"CompositeAlgorithmSignatures2025";
const LABEL: &[u8] = b"COMPSIG-MLDSA65-Ed25519-SHA512";
const CTX: &[u8] = SIGNED_BUNDLE_FORMAT_V2.as_bytes();
const ML_PUB_LEN: usize = 1952;
const ML_SIG_LEN: usize = 3309;

/// A composite public key: an Ed25519 key and an ML-DSA-65 key, in that order of use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompositePublicKey {
    /// The Ed25519 public key.
    pub ed25519: [u8; 32],
    /// The encoded ML-DSA-65 public key.
    pub ml_dsa_65: Vec<u8>,
}

impl CompositePublicKey {
    /// `urn:tiramemsu:key:ed25519-mldsa65:<hex of SHA-256(ed25519 ‖ ml_dsa_65)>`.
    pub fn key_id(&self) -> String {
        let mut h = Sha256::new();
        h.update(self.ed25519);
        h.update(&self.ml_dsa_65);
        let mut s = String::from(KEY_ID_PREFIX);
        for b in h.finalize() {
            s.push_str(&format!("{b:02x}"));
        }
        s
    }
}

/// A composite signing key, from two 32-byte seeds.
pub struct CompositeSigningKey {
    ed25519: SigningKey,
    ml_dsa_65: ml_dsa::SigningKey<MlDsa65>,
}

impl CompositeSigningKey {
    /// The key of an Ed25519 secret key and an ML-DSA-65 seed (FIPS 204 ξ).
    pub fn from_seeds(ed25519: &[u8; 32], ml_dsa_65: &[u8; 32]) -> Self {
        CompositeSigningKey {
            ed25519: SigningKey::from_bytes(ed25519),
            ml_dsa_65: ml_dsa::SigningKey::<MlDsa65>::from_seed(&(*ml_dsa_65).into()),
        }
    }

    /// A fresh key from the operating system's random source.
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`] when the random source fails.
    pub fn generate() -> Result<Self> {
        let mut ed = [0u8; 32];
        let mut ml = [0u8; 32];
        getrandom::fill(&mut ed).map_err(|e| invalid(e.to_string()))?;
        getrandom::fill(&mut ml).map_err(|e| invalid(e.to_string()))?;
        Ok(Self::from_seeds(&ed, &ml))
    }

    /// The public half.
    pub fn public_key(&self) -> CompositePublicKey {
        CompositePublicKey {
            ed25519: self.ed25519.verifying_key().to_bytes(),
            ml_dsa_65: self.ml_dsa_65.verifying_key().encode().as_slice().to_vec(),
        }
    }
}

/// The OS random source failed.
#[derive(Debug)]
struct OsError;

impl std::fmt::Display for OsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the operating system's random source failed")
    }
}

impl std::error::Error for OsError {}

fn fill(dst: &mut [u8]) -> core::result::Result<(), OsError> {
    getrandom::fill(dst).map_err(|_| OsError)
}

/// The OS random source as an RNG, for hedged ML-DSA.
struct Os;

impl rand_core::TryRng for Os {
    type Error = OsError;
    fn try_next_u32(&mut self) -> core::result::Result<u32, Self::Error> {
        let mut b = [0u8; 4];
        fill(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }
    fn try_next_u64(&mut self) -> core::result::Result<u64, Self::Error> {
        let mut b = [0u8; 8];
        fill(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }
    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> core::result::Result<(), Self::Error> {
        fill(dst)
    }
}
impl rand_core::TryCryptoRng for Os {}

/// Who may sign what an agent accepts, for composite envelopes.
#[derive(Clone, Debug, Default)]
pub struct CompositeTrustPolicy {
    /// The trusted keys. Empty accepts any valid signature.
    pub trusted: Vec<CompositePublicKey>,
    /// Refuse a bundle that is not signed.
    pub require_signature: bool,
}

/// A bundle and the composite signature of the agent that produced it.
#[derive(Clone, Debug, PartialEq)]
pub struct SignedBundleV2 {
    /// The signed bundle.
    pub bundle: Bundle,
    /// The signer's composite public key.
    pub public_key: CompositePublicKey,
    /// When it was signed, epoch milliseconds (chosen by the signer).
    pub signed_at: i64,
    /// The Ed25519 half.
    pub sig_ed25519: [u8; 64],
    /// The ML-DSA-65 half.
    pub sig_ml_dsa_65: Vec<u8>,
}

/// `M'` of RFC 10073 over the canonical signed object.
fn representative(bundle: &Bundle, key_id: &str, signed_at: i64) -> Result<Vec<u8>> {
    let j = json!({
        "alg": ALG_COMPOSITE,
        "bundle": bundle.to_json(),
        "keyId": key_id,
        "signedAt": signed_at,
    });
    let mut m = String::new();
    canonical(&j, &mut m)?;
    let mut mp = Vec::new();
    mp.extend_from_slice(PREFIX);
    mp.extend_from_slice(LABEL);
    mp.push(CTX.len() as u8);
    mp.extend_from_slice(CTX);
    mp.extend_from_slice(&Sha512::digest(m.as_bytes()));
    Ok(mp)
}

impl SignedBundleV2 {
    /// Signs `bundle` with both halves of `key`.
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`] when the bundle cannot be canonicalised or the random
    /// source fails.
    pub fn sign(bundle: &Bundle, key: &CompositeSigningKey, signed_at: i64) -> Result<Self> {
        let public_key = key.public_key();
        let mp = representative(bundle, &public_key.key_id(), signed_at)?;
        let ml = key
            .ml_dsa_65
            .expanded_key()
            .sign_randomized(&mp, LABEL, &mut Os)
            .map_err(|_| invalid("ML-DSA-65 signing failed"))?;
        Ok(SignedBundleV2 {
            bundle: bundle.clone(),
            public_key,
            signed_at,
            sig_ed25519: key.ed25519.sign(&mp).to_bytes(),
            sig_ml_dsa_65: ml.encode().as_slice().to_vec(),
        })
    }

    /// The signer's key id.
    pub fn signer(&self) -> String {
        self.public_key.key_id()
    }

    /// Verifies both halves and returns the signer's key id.
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`] naming the half that failed, or a malformed key.
    pub fn verify(&self) -> Result<String> {
        let id = self.signer();
        let mp = representative(&self.bundle, &id, self.signed_at)?;
        let ed = VerifyingKey::from_bytes(&self.public_key.ed25519)
            .map_err(|e| invalid(e.to_string()))?;
        let ed_ok = ed
            .verify_strict(
                &mp,
                &ed25519_dalek::Signature::from_bytes(&self.sig_ed25519),
            )
            .is_ok();
        let ml_key = EncodedVerifyingKey::<MlDsa65>::try_from(self.public_key.ml_dsa_65.as_slice())
            .map_err(|_| invalid("the ML-DSA-65 public key has the wrong length"))?;
        let ml_key = ml_dsa::VerifyingKey::<MlDsa65>::decode(&ml_key);
        let ml_ok = EncodedSignature::<MlDsa65>::try_from(self.sig_ml_dsa_65.as_slice())
            .ok()
            .and_then(|e| ml_dsa::Signature::<MlDsa65>::decode(&e))
            .is_some_and(|s| ml_key.verify_with_context(&mp, LABEL, &s));
        // both halves are always checked, so the failure does not depend on their order
        match (ed_ok, ml_ok) {
            (true, true) => Ok(id),
            (false, true) => Err(invalid("the Ed25519 half does not match the bundle")),
            (true, false) => Err(invalid("the ML-DSA-65 half does not match the bundle")),
            (false, false) => Err(invalid("neither half matches the bundle")),
        }
    }

    /// Verifies and applies `policy`: the signature, then the trust list.
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`] or [`Error::UntrustedSigner`].
    pub fn check(&self, policy: &CompositeTrustPolicy) -> Result<String> {
        let id = self.verify()?;
        if !policy.trusted.is_empty() && !policy.trusted.contains(&self.public_key) {
            return Err(Error::UntrustedSigner { key_id: id });
        }
        Ok(id)
    }

    /// The envelope `tiramemsu-signed-bundle/2`.
    pub fn to_json(&self) -> J {
        json!({
            "format": SIGNED_BUNDLE_FORMAT_V2,
            "bundle": self.bundle.to_json(),
            "signature": {
                "alg": ALG_COMPOSITE,
                "publicKey": {
                    "ed25519": B64.encode(self.public_key.ed25519),
                    "mlDsa65": B64.encode(&self.public_key.ml_dsa_65),
                },
                "keyId": self.signer(),
                "signedAt": self.signed_at,
                "sig": {
                    "ed25519": B64.encode(self.sig_ed25519),
                    "mlDsa65": B64.encode(&self.sig_ml_dsa_65),
                },
            },
        })
    }

    /// Reads an envelope back. The signature is not checked: call [`SignedBundleV2::verify`].
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`] for another format or `alg`, a malformed field, or a key id
    /// that does not belong to the public key; the bundle's own errors otherwise.
    pub fn from_json(j: &J) -> Result<Self> {
        if j.get("format").and_then(J::as_str) != Some(SIGNED_BUNDLE_FORMAT_V2) {
            return Err(invalid(format!(
                "the format must be {SIGNED_BUNDLE_FORMAT_V2}"
            )));
        }
        let sig = j
            .get("signature")
            .ok_or_else(|| invalid("`signature` is missing"))?;
        if sig.get("alg").and_then(J::as_str) != Some(ALG_COMPOSITE) {
            return Err(invalid(format!("`alg` must be {ALG_COMPOSITE}")));
        }
        let field = |obj: &str, name: &str, len: usize| -> Result<Vec<u8>> {
            let s = sig
                .get(obj)
                .and_then(|o| o.get(name))
                .and_then(J::as_str)
                .ok_or_else(|| invalid(format!("`{obj}.{name}` is missing")))?;
            let b = B64
                .decode(s)
                .map_err(|_| invalid(format!("`{obj}.{name}` is not base64url")))?;
            if b.len() != len {
                return Err(invalid(format!("`{obj}.{name}` must be {len} bytes")));
            }
            Ok(b)
        };
        let public_key = CompositePublicKey {
            ed25519: field("publicKey", "ed25519", 32)?
                .try_into()
                .expect("length checked"),
            ml_dsa_65: field("publicKey", "mlDsa65", ML_PUB_LEN)?,
        };
        let sig_ed25519: [u8; 64] = field("sig", "ed25519", 64)?
            .try_into()
            .expect("length checked");
        let sig_ml_dsa_65 = field("sig", "mlDsa65", ML_SIG_LEN)?;
        let signed_at = sig
            .get("signedAt")
            .and_then(J::as_i64)
            .ok_or_else(|| invalid("`signedAt` must be an integer"))?;
        if sig.get("keyId").and_then(J::as_str) != Some(&public_key.key_id()) {
            return Err(invalid("`keyId` does not belong to `publicKey`"));
        }
        let bundle = Bundle::from_json(
            j.get("bundle")
                .ok_or_else(|| invalid("`bundle` is missing"))?,
        )?;
        Ok(SignedBundleV2 {
            bundle,
            public_key,
            signed_at,
            sig_ed25519,
            sig_ml_dsa_65,
        })
    }
}

/// Applies a verified composite signed bundle inside a transaction.
pub trait SignedImportV2 {
    /// As [`crate::SignedImport::import_signed_bundle`], for a `/2` envelope.
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`], [`Error::UntrustedSigner`] and the import's own.
    fn import_signed_bundle_v2(
        &mut self,
        signed: &SignedBundleV2,
        policy: &CompositeTrustPolicy,
        confirm_existing: bool,
    ) -> Result<ImportReport>;
}

impl SignedImportV2 for tm_core::TxHandle<'_> {
    // @tg: implements:: [[openspec:signed-bundles#Import under a trust policy]]
    fn import_signed_bundle_v2(
        &mut self,
        signed: &SignedBundleV2,
        policy: &CompositeTrustPolicy,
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
    /// Verifies a composite `signed` against `policy`, then imports it in one transaction. A bad
    /// or untrusted signature fails before the writer is taken and burns no id.
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`], [`Error::UntrustedSigner`] and the import's own.
    pub fn import_signed_bundle_v2(
        &self,
        signed: &SignedBundleV2,
        policy: &CompositeTrustPolicy,
        confirm_existing: bool,
    ) -> Result<(TxReport, ImportReport)> {
        signed.check(policy)?;
        let mut imported = None;
        let report = self.transact(Default::default(), |tx| {
            imported = Some(tx.import_signed_bundle_v2(signed, policy, confirm_existing)?);
            Ok(())
        })?;
        Ok((report, imported.expect("the body ran")))
    }

    /// What importing a composite `signed` would do, with the signer's key id.
    ///
    /// # Errors
    ///
    /// [`Error::SignatureInvalid`], [`Error::UntrustedSigner`] and the preview's own.
    pub fn preview_signed_bundle_v2(
        &self,
        signed: &SignedBundleV2,
        policy: &CompositeTrustPolicy,
    ) -> Result<(String, BundlePreview)> {
        let signer = signed.check(policy)?;
        Ok((signer, self.preview_bundle(&signed.bundle)?))
    }
}
