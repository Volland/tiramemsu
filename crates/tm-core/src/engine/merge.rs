//! `Tx::merge` on the SQL engine: the host side of [`crate::merge::merge_into`]
//! (OpenSpec change `add-memory-merge`).

// @lat: [[branching#Two Merge Modes]]

use super::{IntoObject, Tx};
use crate::error::Result;
use crate::exec::SqlValue;
use crate::id::{Eid, ObjectId};
use crate::merge::{ChangeSet, KnownRow, MergeHost, MergeOptions, MergeReport};
use crate::report::{RetKind, Valid};
use crate::sqlstore::SqlStore;
use crate::store::{ReadStore, WriteStore};
use crate::sync::{OriginRange, OriginRow};
use crate::value::Value;

impl Tx<'_> {
    /// Merges a peer's change set.
    ///
    /// Every statement whose canonical id is unknown is inserted with its content and
    /// valid time (references need no order, so cycles merge); a known id with equal
    /// stored content is left alone, and one with other content fails the merge with
    /// `MergeConflict`. Every retraction reported for a locally live statement is
    /// applied with the reported kind and cascades to local dependents (kind
    /// `cascade`); a locally retracted statement stays retracted. A statement whose
    /// referent is retracted, here or in the change set, is inserted and retracted at
    /// once with kind `cascade`. `sys:one` replacement and `sys:unique` checks do not
    /// run across origins. Each inserted statement gets this transaction as `t_add`
    /// and a `merged_from` row with its origin transaction and instant; the peer's
    /// cursor advances to the change set's end.
    ///
    /// # Errors
    ///
    /// `OriginUnset` (this file has no number), `SameIdentity` (the change set came
    /// from a copy of this file), `OriginConflict`, `MergeConflict`, `MergeRefused`
    /// when more than `max_retracts_local` statements this file originated would be
    /// retracted, `Unsupported` for an unregistered origin, or a storage error.
    // @tg: implements:: [[openspec:memory-merge#Merge is union with earliest retraction]]
    pub fn merge(&mut self, cs: &ChangeSet, opts: &MergeOptions) -> Result<MergeReport> {
        crate::merge::merge_into(self, cs, opts)
    }

    /// Gives a fork an origin number from this file's registry (see
    /// [`crate::merge::assign_peer`]).
    ///
    /// # Errors
    ///
    /// `OriginUnset`, `OriginsExhausted`, `OriginConflict`.
    // @tg: implements:: [[openspec:memory-merge#Peers take origin numbers from their parent]]
    pub fn assign_peer(
        &mut self,
        child_uuid: &str,
        label: Option<String>,
        parent_is_fork: bool,
    ) -> Result<crate::merge::PeerAssigned> {
        crate::merge::assign_peer(self, child_uuid, label, parent_is_fork)
    }
}

impl MergeHost for Tx<'_> {
    fn own_origin(&mut self) -> Result<u16> {
        Ok(SqlStore::new(self.exec).meta("origin")?.unwrap_or(0) as u16)
    }

    fn own_uuid(&mut self) -> Result<String> {
        crate::merge::own_uuid(&SqlStore::new(self.exec))
    }

    fn origins(&mut self) -> Result<Vec<OriginRow>> {
        SqlStore::new(self.exec).origins()
    }

    fn ranges(&mut self) -> Result<Vec<OriginRange>> {
        SqlStore::new(self.exec).origin_ranges()
    }

    fn insert_origin(&mut self, row: &OriginRow) -> Result<()> {
        SqlStore::new(self.exec).insert_origin(row)
    }

    fn set_own_origin(&mut self, n: u16) -> Result<()> {
        SqlStore::new(self.exec).set_meta("origin", i64::from(n))
    }

    fn tx_number(&self) -> u64 {
        self.t
    }

    fn intern(&mut self, v: &Value) -> Result<ObjectId> {
        v.clone().into_object(self)
    }

    fn known(&mut self, eid: Eid) -> Result<Option<KnownRow>> {
        Ok(self
            .exec
            .first_row(
                "SELECT s, p, o, v_from, v_to, t_ret IS NULL FROM triple WHERE eid = ?1",
                &[SqlValue::Integer(eid.oid().raw())],
            )?
            .map(|r| KnownRow {
                s: ObjectId::from_raw(r[0].as_i64().unwrap_or(0)),
                p: ObjectId::from_raw(r[1].as_i64().unwrap_or(0)),
                o: ObjectId::from_raw(r[2].as_i64().unwrap_or(0)),
                valid: Valid {
                    from: r[3].as_i64(),
                    to: r[4].as_i64(),
                },
                live: r[5].as_i64() == Some(1),
            }))
    }

    /// Inserts a merged statement under its canonical eid: positions are checked
    /// (foreign origins must be registered), nothing else, because cardinality and
    /// uniqueness do not apply across origins.
    fn insert_canonical(
        &mut self,
        eid: Eid,
        s: ObjectId,
        p: ObjectId,
        o: ObjectId,
        valid: Valid,
    ) -> Result<()> {
        self.check_positions(s, p, o)?;
        valid.check()?;
        self.insert_row(eid, s, p, o, valid)
    }

    fn insert_merged_from(
        &mut self,
        eid: Eid,
        origin: u16,
        origin_t: i64,
        instant: i64,
    ) -> Result<()> {
        SqlStore::new(self.exec).insert_merged_from(eid.oid().raw(), origin, origin_t, instant)
    }

    fn retract_cascade(&mut self, eid: Eid, kind: RetKind) -> Result<Vec<Eid>> {
        self.retract_merged(eid, kind)
    }

    fn advance_peer(&mut self, uuid: &str, received_to_t: i64) -> Result<()> {
        SqlStore::new(self.exec).advance_sync_peer(uuid, Some(received_to_t), None)
    }
}
