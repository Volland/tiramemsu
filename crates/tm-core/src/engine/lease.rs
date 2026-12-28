//! Leases inside a transaction of the SQL engine (OpenSpec change `add-volatile-leases`).
//!
//! Every instant here is the caller's: `at` is when the caller says the operation
//! happens, never this transaction's instant, so a caller with its own clock judges
//! leases by it.

use super::{IntoObject, Tx};
use crate::error::Result;
use crate::lease::{self, Lease, LeaseClaim};
use crate::sqlstore::SqlStore;

impl Tx<'_> {
    /// Claims `(s, key)` for `holder` at caller instant `at` until `until`
    /// (exclusive): granted unless another holder's lease is live at `at`. A claim by
    /// the current holder renews it. The subject and key follow the rules of volatile
    /// values (subject-capable subject, IRI key, both known).
    ///
    /// # Errors
    ///
    /// `InvalidTerm` for a bad subject, key or holder; `InvalidLease` when
    /// `until <= at`; storage errors.
    pub fn claim_lease(
        &mut self,
        s: impl IntoObject,
        key: impl IntoObject,
        holder: impl IntoObject,
        at: i64,
        until: i64,
    ) -> Result<LeaseClaim> {
        let (s, key, holder) = (
            s.into_object(self)?,
            key.into_object(self)?,
            holder.into_object(self)?,
        );
        self.volatile_key(s, key)?;
        self.check_known(holder, crate::error::Position::Value)?;
        lease::claim(
            &mut SqlStore::new(&mut *self.exec),
            s,
            key,
            holder,
            at,
            until,
        )
    }

    /// Releases `holder`'s lease on `(s, key)`, live or expired; false when there is
    /// none or another holder has it.
    ///
    /// # Errors
    ///
    /// `InvalidTerm` for a bad subject or key; storage errors.
    pub fn release_lease(
        &mut self,
        s: impl IntoObject,
        key: impl IntoObject,
        holder: impl IntoObject,
    ) -> Result<bool> {
        let (s, key, holder) = (
            s.into_object(self)?,
            key.into_object(self)?,
            holder.into_object(self)?,
        );
        self.volatile_key(s, key)?;
        lease::release(&mut SqlStore::new(&mut *self.exec), s, key, holder)
    }

    /// The lease on `(s, key)` live at caller instant `at`, as this transaction sees it.
    ///
    /// # Errors
    ///
    /// `InvalidTerm` for a bad subject or key; storage errors.
    pub fn lease(
        &mut self,
        s: impl IntoObject,
        key: impl IntoObject,
        at: i64,
    ) -> Result<Option<Lease>> {
        let (s, key) = (s.into_object(self)?, key.into_object(self)?);
        self.volatile_key(s, key)?;
        lease::live(&SqlStore::new(&mut *self.exec), s, key, at)
    }

    /// Deletes every lease not live at caller instant `at`; returns how many.
    ///
    /// # Errors
    ///
    /// Storage errors.
    pub fn prune_leases(&mut self, at: i64) -> Result<usize> {
        lease::prune(&mut SqlStore::new(&mut *self.exec), at)
    }
}
