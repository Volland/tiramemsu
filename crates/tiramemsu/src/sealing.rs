//! What a file knows about the sealing keys of its data subjects (OpenSpec change
//! `add-crypto-shredding`): which generations exist and which were destroyed.
//! Key bytes never leave the key manager; this reads bookkeeping only.

use tm_core::term::TermReader;
use tm_core::{Error, Result, Value};

use crate::db::Db;

/// One key generation of a data subject.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SealKeyInfo {
    /// 1 for the first key, one more after each erasure.
    pub generation: u64,
    /// The transaction that created the key.
    pub created_t: u64,
    /// The transaction that destroyed it (erased the subject); `None` while live.
    pub destroyed_t: Option<u64>,
}

impl SealKeyInfo {
    /// True while the key can still open the subject's values.
    pub fn is_live(&self) -> bool {
        self.destroyed_t.is_none()
    }
}

impl Db {
    /// The key generations of `subject`, oldest first (empty when nothing was ever
    /// sealed for it).
    ///
    /// # Errors
    ///
    /// `Unsupported` on a redb file, or a storage error.
    // @tg: implements:: [[openspec:crypto-shredding#Key storage options]]
    pub fn seal_key_status(&self, subject: &Value) -> Result<Vec<SealKeyInfo>> {
        if self.kv().is_some() {
            return Err(Error::Unsupported {
                feature: "sealing keys on a redb file".to_string(),
            });
        }
        self.read_committed(|e| {
            let Some(id) = TermReader::encode(e, subject)? else {
                return Ok(Vec::new());
            };
            let mut out = Vec::new();
            e.query(
                "SELECT generation, created_t, destroyed_t FROM seal_key \
                 WHERE subject = ?1 ORDER BY generation",
                &[tm_core::SqlValue::Integer(id.raw())],
                &mut |r| {
                    out.push(SealKeyInfo {
                        generation: r[0].as_i64().unwrap_or(0).max(0) as u64,
                        created_t: r[1].as_i64().unwrap_or(0).max(0) as u64,
                        destroyed_t: r[2].as_i64().map(|t| t.max(0) as u64),
                    });
                    Ok(())
                },
            )?;
            Ok(out)
        })
    }
}
