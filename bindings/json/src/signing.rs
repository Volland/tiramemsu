//! Signed bundles over the bridge (OpenSpec change `add-signed-bundles`): the reads
//! `signBundle` and `verifyBundle`, and the policy that `importBundle` and
//! `previewBundle` apply. Without the `signing` feature they fail with
//! `Unsupported`.

#[cfg(feature = "signing")]
use serde_json::json;
use serde_json::Value as J;

#[cfg(feature = "signing")]
use crate::arg;
use crate::Res;

/// True when `op` names a signed envelope or a trust requirement.
pub(crate) fn wants_policy(op: &J) -> bool {
    op.get("signed").is_some_and(|s| !s.is_null())
        || op.get("requireSignature").and_then(J::as_bool) == Some(true)
}

#[cfg(feature = "signing")]
mod on {
    use super::*;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
    use base64::Engine;
    use tiramemsu::{
        Bundle, BundleFormat, Error, SignedBundle, SigningKey, TrustPolicy, VerifyingKey,
    };

    fn key_bytes(s: &str, what: &str) -> Res<[u8; 32]> {
        B64.decode(s)
            .ok()
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
            .ok_or_else(|| arg(format!("`{what}` must be 32 bytes of base64url")))
    }

    /// The trust policy of an op or call: `trustedKeys` (base64url public keys) and
    /// `requireSignature`.
    pub(crate) fn policy(args: &J) -> Res<TrustPolicy> {
        let mut trusted = Vec::new();
        if let Some(keys) = args.get("trustedKeys").filter(|k| !k.is_null()) {
            for k in keys
                .as_array()
                .ok_or_else(|| arg("`trustedKeys` must be an array"))?
            {
                let b = key_bytes(k.as_str().unwrap_or(""), "trustedKeys")?;
                trusted.push(
                    VerifyingKey::from_bytes(&b)
                        .map_err(|_| arg("`trustedKeys` holds an invalid key"))?,
                );
            }
        }
        Ok(TrustPolicy {
            trusted,
            require_signature: args.get("requireSignature").and_then(J::as_bool) == Some(true),
        })
    }

    pub(crate) fn signed(args: &J) -> Res<Option<SignedBundle>> {
        match args.get("signed").filter(|s| !s.is_null()) {
            Some(j) => Ok(Some(SignedBundle::from_json(j).map_err(into_err)?)),
            None => Ok(None),
        }
    }

    fn into_err(e: Error) -> crate::BindError {
        crate::BindError::Db(e)
    }

    /// Refuses, before any transaction opens, an op whose signature or policy fails.
    pub(crate) fn precheck(ops: &[J]) -> Res<()> {
        for op in ops {
            if op.get("op").and_then(J::as_str) != Some("importBundle") || !wants_policy(op) {
                continue;
            }
            let policy = policy(op)?;
            match signed(op)? {
                Some(s) => {
                    s.check(&policy).map_err(into_err)?;
                }
                None => policy.check_unsigned().map_err(into_err)?,
            }
        }
        Ok(())
    }

    pub(crate) fn sign_bundle(args: &J) -> Res<J> {
        let bundle = Bundle::from_json(
            args.get("bundle")
                .ok_or_else(|| arg("`bundle` is required"))?,
        )
        .map_err(into_err)?;
        let secret = key_bytes(
            args.get("secretKey").and_then(J::as_str).unwrap_or(""),
            "secretKey",
        )?;
        let at = args
            .get("signedAt")
            .and_then(J::as_i64)
            .ok_or_else(|| arg("`signedAt` must be an integer (epoch ms)"))?;
        let s =
            SignedBundle::sign(&bundle, &SigningKey::from_bytes(&secret), at).map_err(into_err)?;
        Ok(s.to_json())
    }

    pub(crate) fn verify_bundle(args: &J) -> Res<J> {
        let s = signed(args)?.ok_or_else(|| arg("`signed` is required"))?;
        let policy = policy(args)?;
        Ok(match s.check(&policy) {
            Ok(id) => {
                json!({ "valid": true, "keyId": id, "signedAt": s.signed_at, "error": J::Null })
            }
            Err(e) => json!({
                "valid": false,
                "keyId": s.signer(),
                "signedAt": s.signed_at,
                "error": crate::BindError::Db(e).to_json(),
            }),
        })
    }

    /// `previewBundle` of a signed bundle: the preview with the signer's key id.
    pub(crate) fn preview(
        db: &tiramemsu::Db,
        args: &J,
    ) -> Res<Option<(String, tiramemsu::BundlePreview)>> {
        let policy = policy(args)?;
        match signed(args)? {
            Some(s) => Ok(Some(
                db.preview_signed_bundle(&s, &policy).map_err(into_err)?,
            )),
            None => {
                policy.check_unsigned().map_err(into_err)?;
                Ok(None)
            }
        }
    }

    /// Imports the op's signed bundle inside the open transaction.
    pub(crate) fn import(
        tx: &mut tiramemsu::Tx<'_>,
        op: &J,
    ) -> Res<Option<tiramemsu::ImportReport>> {
        use tiramemsu::SignedImport;
        let policy = policy(op)?;
        match signed(op)? {
            Some(s) => {
                let confirm = op.get("confirmExisting").and_then(J::as_bool) == Some(true);
                Ok(Some(
                    tx.import_signed_bundle(&s, &policy, confirm)
                        .map_err(into_err)?,
                ))
            }
            None => {
                policy.check_unsigned().map_err(into_err)?;
                Ok(None)
            }
        }
    }
}

#[cfg(feature = "signing")]
pub(crate) use on::*;

#[cfg(not(feature = "signing"))]
mod off {
    use super::*;

    fn unsupported() -> crate::BindError {
        crate::BindError::Db(tiramemsu::Error::unsupported(
            "signed bundles (build without the `signing` feature)",
        ))
    }

    pub(crate) fn precheck(ops: &[J]) -> Res<()> {
        if ops
            .iter()
            .any(|o| o.get("op").and_then(J::as_str) == Some("importBundle") && wants_policy(o))
        {
            return Err(unsupported());
        }
        Ok(())
    }

    pub(crate) fn sign_bundle(_args: &J) -> Res<J> {
        Err(unsupported())
    }

    pub(crate) fn verify_bundle(_args: &J) -> Res<J> {
        Err(unsupported())
    }

    pub(crate) fn preview(
        _db: &tiramemsu::Db,
        args: &J,
    ) -> Res<Option<(String, tiramemsu::BundlePreview)>> {
        if wants_policy(args) {
            return Err(unsupported());
        }
        Ok(None)
    }

    pub(crate) fn import(
        _tx: &mut tiramemsu::Tx<'_>,
        op: &J,
    ) -> Res<Option<tiramemsu::ImportReport>> {
        if wants_policy(op) {
            return Err(unsupported());
        }
        Ok(None)
    }
}

#[cfg(not(feature = "signing"))]
pub(crate) use off::*;
