//! What a file knows about the sealing keys of its data subjects (OpenSpec change
//! `add-crypto-shredding`): which generations exist and which were destroyed.
//! Key bytes never leave the key manager; this reads bookkeeping only.

use tm_core::{Result, Value};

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
    /// A storage error.
    // @tg: implements:: [[openspec:crypto-shredding#Key storage options]]
    pub fn seal_key_status(&self, subject: &Value) -> Result<Vec<SealKeyInfo>> {
        self.with_read_store(|r| {
            let Some(id) = tm_core::term::lookup_value(r, subject)? else {
                return Ok(Vec::new());
            };
            Ok(r.seal_key_generations(id.raw())?
                .into_iter()
                .map(|(g, created, destroyed)| SealKeyInfo {
                    generation: g.max(0) as u64,
                    created_t: created.max(0) as u64,
                    destroyed_t: destroyed.map(|t| t.max(0) as u64),
                })
                .collect())
        })
    }
}
