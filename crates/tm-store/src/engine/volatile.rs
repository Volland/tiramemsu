//! The volatile side table: high-churn state outside the graph. A port of
//! `tm_core::engine::volatile`.

use tm_core::{Error, ObjectId, Position, Result, Tag};

use super::{IntoObject, Tx};
use crate::store::VolatileRow;

impl Tx<'_> {
    /// Erasure needs sealing, which the redb store does not have yet (a follow-up
    /// change gives it key destruction), so it is refused.
    pub fn erase_subject(&mut self, _subject: impl IntoObject) -> Result<bool> {
        Err(Error::Unsupported {
            feature: "erase_subject on a backend without sealing (redb)".to_string(),
        })
    }

    /// Peer sync is SQLite only for now.
    pub fn merge(
        &mut self,
        _cs: &tm_core::merge::ChangeSet,
        _opts: &tm_core::merge::MergeOptions,
    ) -> Result<tm_core::merge::MergeReport> {
        Err(Error::Unsupported {
            feature: "peer sync on a redb file".to_string(),
        })
    }

    /// A backend without sealing has nothing to seal with.
    pub fn seal_for(
        &mut self,
        _s: impl IntoObject,
        _p: impl IntoObject,
        _value: &tm_core::Value,
    ) -> Result<ObjectId> {
        Err(Error::Unsupported {
            feature: "sealed values on a backend without sealing (redb)".to_string(),
        })
    }

    fn volatile_key(&mut self, s: ObjectId, key: ObjectId) -> Result<()> {
        if !s.tag()?.is_subject() {
            return Err(Error::InvalidTerm {
                position: Position::Subject,
                reason: "volatile subject must be subject-capable".to_string(),
            });
        }
        if key.tag()? != Tag::Iri {
            return Err(Error::InvalidTerm {
                position: Position::Key,
                reason: "volatile key must be an IRI".to_string(),
            });
        }
        self.check_known(s, Position::Subject)?;
        self.check_known(key, Position::Key)
    }

    /// Upserts the volatile value of `(s, key)`, with `updated_at` = this instant.
    pub fn set_volatile(
        &mut self,
        s: impl IntoObject,
        key: impl IntoObject,
        value: impl IntoObject,
    ) -> Result<()> {
        let (s, key, value) = (
            s.into_object(self)?,
            key.into_object(self)?,
            value.into_object(self)?,
        );
        self.volatile_key(s, key)?;
        self.check_known(value, Position::Value)?;
        self.store.put_volatile(
            s.raw(),
            key.raw(),
            VolatileRow {
                value: value.raw(),
                updated_at: self.instant,
            },
        )
    }

    /// Removes the volatile value of `(s, key)`; succeeds when there is none.
    pub fn clear_volatile(&mut self, s: impl IntoObject, key: impl IntoObject) -> Result<()> {
        let (s, key) = (s.into_object(self)?, key.into_object(self)?);
        self.volatile_key(s, key)?;
        self.store.delete_volatile(s.raw(), key.raw())?;
        Ok(())
    }
}
