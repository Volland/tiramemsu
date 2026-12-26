//! Leases: exclusive, expiring claims on a `(subject, key)` pair, kept beside the
//! volatile table (OpenSpec change `add-volatile-leases`).
//!
//! A lease names a holder and the instant it expires at. Both instants are on the
//! caller's clock: tiramemsu never reads a clock to judge a lease, so a caller with
//! its own notion of time (a node clock, a test clock) gets exactly its own answers.
//! A lease is live at `at` while `at < expires_at`. Leases are not statements: they
//! have no eid and no history, and they are replaced, released and pruned in place.
//!
//! One implementation over the storage traits serves every backend: the SQL engine
//! reaches it through [`crate::sqlstore::SqlStore`], the storage-trait engine directly.

use crate::error::{Error, Result};
use crate::id::ObjectId;
use crate::store::{LeaseRow, ReadStore, WriteStore};

/// A lease on a `(subject, key)` pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lease {
    /// Who holds it.
    pub holder: ObjectId,
    /// The caller instant of the latest claim or renewal.
    pub claimed_at: i64,
    /// The caller instant it expires at: live while `at < expires_at`.
    pub expires_at: i64,
}

impl Lease {
    /// True when the lease is live at caller instant `at`.
    #[must_use]
    pub fn live_at(&self, at: i64) -> bool {
        at < self.expires_at
    }

    fn of(row: LeaseRow) -> Lease {
        Lease {
            holder: ObjectId::from_raw(row.holder),
            claimed_at: row.claimed_at,
            expires_at: row.expires_at,
        }
    }
}

/// The outcome of a claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseClaim {
    /// The claimer holds the lease now: a new lease, a renewal of its own, or one
    /// taken over after the previous holder's expired.
    Granted(Lease),
    /// Another holder's lease is live at the claim's instant; nothing was written.
    Held(Lease),
}

/// Claims `(s, key)` for `holder` at caller instant `at`, until `until` (exclusive).
/// Granted when no lease exists, when the existing one is `holder`'s own (a renewal,
/// which may shorten or extend it) or when it is not live at `at`; otherwise
/// [`LeaseClaim::Held`] with the live lease and no write.
///
/// # Errors
///
/// [`Error::InvalidLease`] when `until <= at`; storage errors.
// @tg: implements:: [[openspec:volatile-state#Leases are exclusive while live]]
pub fn claim(
    store: &mut dyn WriteStore,
    s: ObjectId,
    key: ObjectId,
    holder: ObjectId,
    at: i64,
    until: i64,
) -> Result<LeaseClaim> {
    if until <= at {
        return Err(Error::InvalidLease { at, until });
    }
    if let Some(cur) = store.lease(s.raw(), key.raw())?.map(Lease::of) {
        if cur.holder != holder && cur.live_at(at) {
            return Ok(LeaseClaim::Held(cur));
        }
    }
    let row = LeaseRow {
        holder: holder.raw(),
        claimed_at: at,
        expires_at: until,
    };
    store.put_lease(s.raw(), key.raw(), row)?;
    Ok(LeaseClaim::Granted(Lease::of(row)))
}

/// Releases `holder`'s lease on `(s, key)`, live or expired. Returns whether one was
/// removed: false when there is no lease or another holder has it.
///
/// # Errors
///
/// Storage errors.
// @tg: implements:: [[openspec:volatile-state#Leases are released by their holder and pruned after expiry]]
pub fn release(
    store: &mut dyn WriteStore,
    s: ObjectId,
    key: ObjectId,
    holder: ObjectId,
) -> Result<bool> {
    match store.lease(s.raw(), key.raw())? {
        Some(row) if row.holder == holder.raw() => store.delete_lease(s.raw(), key.raw()),
        _ => Ok(false),
    }
}

/// Deletes every lease that is not live at `at`; returns how many.
///
/// # Errors
///
/// Storage errors.
pub fn prune(store: &mut dyn WriteStore, at: i64) -> Result<usize> {
    let mut n = 0;
    for (s, key, row) in store.lease_all()? {
        if !Lease::of(row).live_at(at) && store.delete_lease(s, key)? {
            n += 1;
        }
    }
    Ok(n)
}

/// The lease on `(s, key)` if it is live at `at`.
///
/// # Errors
///
/// Storage errors.
// @tg: implements:: [[openspec:volatile-state#Leases expire at the caller's instant]]
pub fn live(store: &dyn ReadStore, s: ObjectId, key: ObjectId, at: i64) -> Result<Option<Lease>> {
    Ok(store
        .lease(s.raw(), key.raw())?
        .map(Lease::of)
        .filter(|l| l.live_at(at)))
}

/// Every lease live at `at` as `(subject, key, lease)`, ascending by `(subject, key)`.
///
/// # Errors
///
/// Storage errors.
pub fn live_all(store: &dyn ReadStore, at: i64) -> Result<Vec<(ObjectId, ObjectId, Lease)>> {
    Ok(store
        .lease_all()?
        .into_iter()
        .map(|(s, k, row)| (ObjectId::from_raw(s), ObjectId::from_raw(k), Lease::of(row)))
        .filter(|(_, _, l)| l.live_at(at))
        .collect())
}
