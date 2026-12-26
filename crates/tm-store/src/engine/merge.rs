//! `Tx::merge` on the storage-trait engine: the host side of
//! [`tm_core::merge::merge_into`] for every backend (OpenSpec change `add-memory-merge`).

use tm_core::merge::{ChangeSet, KnownRow, MergeHost, MergeOptions, MergeReport};
use tm_core::sync::{OriginRange, OriginRow};
use tm_core::{Eid, ObjectId, Result, RetKind, Valid, Value};

use super::{IntoObject, Tx};

impl Tx<'_> {
    /// Merges a peer's change set; see `tm_core::Tx::merge` on the SQL engine, which
    /// runs the same algorithm.
    ///
    /// # Errors
    ///
    /// As the SQL engine's merge.
    // @tg: implements:: [[openspec:memory-merge#Merge is union with earliest retraction]]
    pub fn merge(&mut self, cs: &ChangeSet, opts: &MergeOptions) -> Result<MergeReport> {
        tm_core::merge::merge_into(self, cs, opts)
    }

    /// Gives a fork an origin number from this file's registry.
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
    ) -> Result<tm_core::merge::PeerAssigned> {
        tm_core::merge::assign_peer(self, child_uuid, label, parent_is_fork)
    }
}

impl MergeHost for Tx<'_> {
    fn own_origin(&mut self) -> Result<u16> {
        Ok(self.store.meta("origin")?.unwrap_or(0) as u16)
    }

    fn own_uuid(&mut self) -> Result<String> {
        tm_core::merge::own_uuid(&*self.store)
    }

    fn origins(&mut self) -> Result<Vec<OriginRow>> {
        self.store.origins()
    }

    fn ranges(&mut self) -> Result<Vec<OriginRange>> {
        self.store.origin_ranges()
    }

    fn insert_origin(&mut self, row: &OriginRow) -> Result<()> {
        self.store.insert_origin(row)
    }

    fn set_own_origin(&mut self, n: u16) -> Result<()> {
        self.store.set_meta("origin", i64::from(n))
    }

    fn tx_number(&self) -> u64 {
        self.t
    }

    fn intern(&mut self, v: &Value) -> Result<ObjectId> {
        v.clone().into_object(self)
    }

    fn known(&mut self, eid: Eid) -> Result<Option<KnownRow>> {
        Ok(self.store.statement(eid.oid().raw())?.map(|r| KnownRow {
            s: ObjectId::from_raw(r.s),
            p: ObjectId::from_raw(r.p),
            o: ObjectId::from_raw(r.o),
            valid: Valid {
                from: r.v_from,
                to: r.v_to,
            },
            live: r.live(),
        }))
    }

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
        self.store
            .insert_merged_from(eid.oid().raw(), origin, origin_t, instant)
    }

    fn retract_cascade(&mut self, eid: Eid, kind: RetKind) -> Result<Vec<Eid>> {
        self.retract_merged(eid, kind)
    }

    fn advance_peer(&mut self, uuid: &str, received_to_t: i64) -> Result<()> {
        self.store
            .advance_sync_peer(uuid, Some(received_to_t), None)
    }
}
