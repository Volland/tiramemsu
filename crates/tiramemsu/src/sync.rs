//! Peers and origin numbers (OpenSpec change `add-memory-merge`): a file keeps
//! origin 0 for its own ids forever and becomes a peer when it receives a number
//! from its parent ([`Db::make_peer`]) or from the operator ([`Db::set_origin`]).
//! Both backends: every operation goes through the storage traits.

use tm_core::merge::{self, ChangeSet, ExportOptions, MergeOptions, MergeReport};
use tm_core::store::WriteStore;
use tm_core::sync::{self, IdKind, OriginRange, OriginRow};
use tm_core::{TxId, TxReport};

use crate::review::PreviewScope;
use tm_core::{Error, Result};

use crate::db::{Db, Writer};
use crate::fork::ForkState;

/// What [`Db::make_peer`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerAssignment {
    /// The fork's UUID.
    pub uuid: String,
    /// The origin number it now holds.
    pub origin: u16,
    /// False when the fork already was a peer and nothing changed.
    pub new: bool,
}

/// The cursors kept for one peer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncPeer {
    /// The peer's lineage UUID.
    pub uuid: String,
    /// The peer's transactions applied here so far.
    pub received_to_t: u64,
    /// This file's transactions exported to the peer so far.
    pub sent_to_t: u64,
}

/// The result of [`Db::preview_merge`]: what merging a change set now would do,
/// computed with the real merge in a dry-run transaction and discarded.
#[derive(Debug)]
pub struct MergePreview {
    /// What the merge would insert, retract and cascade; `None` on failure.
    pub merge: Option<MergeReport>,
    /// The dry-run transaction report, with the commit-time check violations.
    pub report: Option<TxReport>,
    /// Why the merge would fail (`MergeConflict`, `MergeRefused`, `OriginConflict`, ...).
    pub failure: Option<Error>,
    /// The state the preview was computed in.
    pub scope: PreviewScope,
}

impl MergePreview {
    /// True when the merge would commit if nothing changed first.
    pub fn would_commit(&self) -> bool {
        self.failure.is_none()
            && self
                .report
                .as_ref()
                .is_none_or(|r| r.constraint_violations.is_empty())
    }
}

impl Db {
    /// Runs `f` in one write transaction on this file's storage, on either backend,
    /// outside the transaction engine (the registry and cursors are bookkeeping, not
    /// history).
    pub(crate) fn sync_write<R>(
        &self,
        f: impl FnOnce(&mut dyn WriteStore) -> Result<R>,
    ) -> Result<R> {
        let mut w = self.lock()?;
        match &mut *w {
            Writer::Sql(store) => {
                let ex = store.executor();
                ex.begin_immediate()?;
                let done = {
                    let mut st = tm_core::sqlstore::SqlStore::new(&mut *ex);
                    f(&mut st)
                };
                match done {
                    Ok(r) => ex.commit().map(|()| r),
                    Err(e) => {
                        let _ = ex.rollback();
                        Err(e)
                    }
                }
            }
            Writer::Kv(_) => {
                let kv = self
                    .kv()
                    .ok_or_else(|| Error::storage("no key-value store"))?;
                let mut t = kv.store.write()?;
                let r = f(&mut *t)?;
                t.commit()?;
                Ok(r)
            }
        }
    }

    /// Clears what a copied file must not keep of its source: its own origin number
    /// and its sync cursors. The registry and inherited ranges stay (they describe
    /// shared history).
    pub(crate) fn reset_peer_state(&self) -> Result<()> {
        self.sync_write(|st| {
            st.set_meta("origin", 0)?;
            st.clear_sync_peers()
        })?;
        self.refresh_origin_context()
    }

    /// This file's origin number: 0 until it becomes a peer.
    ///
    /// # Errors
    ///
    /// A storage error.
    pub fn origin(&self) -> Result<u16> {
        self.with_read_store(|s| Ok(s.meta("origin")?.unwrap_or(0) as u16))
    }

    /// The origin registry of this file: the numbers it knows, with their UUIDs.
    ///
    /// # Errors
    ///
    /// A storage error.
    pub fn origins(&self) -> Result<Vec<OriginRow>> {
        self.with_read_store(|s| s.origins())
    }

    /// Gives a file that has no lineage parent the origin number `n`, once. Calling
    /// it again with the same number does nothing.
    ///
    /// # Errors
    ///
    /// `OriginConflict` when the file already has another number, when it is a fork
    /// (a fork takes its number from its parent, [`Db::make_peer`]) or when `n` is
    /// outside 1 to 4095.
    // @tg: implements:: [[openspec:memory-merge#Origin registry]]
    pub fn set_origin(&self, n: u16) -> Result<()> {
        if n == 0 || n > sync::MAX_ORIGIN {
            return Err(Error::OriginConflict {
                origin: n,
                reason: "origin numbers run from 1 to 4095".to_string(),
            });
        }
        let id = self.identity()?;
        if id.parent.is_some() {
            return Err(Error::OriginConflict {
                origin: n,
                reason: "a fork takes its number from its parent (make_peer)".to_string(),
            });
        }
        self.sync_write(|st| {
            let own = st.meta("origin")?.unwrap_or(0) as u16;
            if own == n {
                return Ok(());
            }
            if own != 0 {
                return Err(Error::OriginConflict {
                    origin: n,
                    reason: format!("this file already has origin {own}"),
                });
            }
            let row = OriginRow {
                n,
                uuid: id.uuid.clone(),
                label: None,
                registered_t: 0,
            };
            if sync::check_registration(&st.origins()?, &row)? {
                st.insert_origin(&row)?;
            }
            st.set_meta("origin", i64::from(n))
        })?;
        self.refresh_origin_context()
    }

    /// Makes `child`, a fork of this file, a peer: it takes the next free origin
    /// number from this file's registry, this file records it as history
    /// (`sys:peerOrigin`), and the child receives the registry and the ranges of ids
    /// it inherited, so every id has one canonical name in both files. A root file
    /// without a number takes 1 first. Calling it again for the same fork finishes
    /// an interrupted assignment and changes nothing otherwise.
    ///
    /// # Errors
    ///
    /// `SameIdentity`, `UnknownFork`, `ForkRebased`, `Unsupported` (merged back, made
    /// at a checkpoint or discarded), `OriginUnset` (this file is itself a fork
    /// without a number), `OriginsExhausted`.
    // @tg: implements:: [[openspec:memory-merge#Peers take origin numbers from their parent]]
    pub fn make_peer(&self, child: &Db) -> Result<PeerAssignment> {
        let me = self.identity()?;
        let theirs = child.identity()?;
        if theirs.uuid == me.uuid {
            return Err(Error::SameIdentity { uuid: me.uuid });
        }
        let unknown = || Error::UnknownFork {
            what: theirs.uuid.clone(),
        };
        let record = theirs.parent.clone().ok_or_else(unknown)?;
        if record.uuid != me.uuid {
            return Err(unknown());
        }
        let entry = self
            .forks()?
            .into_iter()
            .find(|f| f.uuid == theirs.uuid)
            .ok_or_else(unknown)?;
        let refuse =
            |reason: &str| Error::unsupported(format!("make_peer for a fork that {reason}"));
        match entry.state {
            ForkState::Rebased => {
                return Err(Error::ForkRebased {
                    uuid: entry.uuid,
                    into: entry.rebased_into.unwrap_or_default(),
                })
            }
            ForkState::Discarded => return Err(refuse("was discarded")),
            _ => {}
        }
        if entry.merged_back.is_some() {
            return Err(refuse(
                "was merged back (its merged statements carry ids this file minted)",
            ));
        }
        if entry.at.is_some() {
            return Err(refuse(
                "was made at a checkpoint (it begins with a revert it would export)",
            ));
        }
        let child_uuid = theirs.uuid.clone();
        let label = entry.label.clone();
        let parent_is_fork = me.parent.is_some();
        // 1. this file: its own number, the child's number, the history statement
        let mut out = None;
        self.transact(Default::default(), |tx| {
            let r = tx.assign_peer(&child_uuid, label.clone(), parent_is_fork)?;
            if r.new {
                tx.record_peer_origin(&child_uuid, r.origin)?;
            }
            out = Some(r);
            Ok(())
        })?;
        let assigned = out.expect("transaction body ran");
        // 2. the child: the registry, its number, the ranges it inherited
        let parent_ranges = self.with_read_store(|s| s.origin_ranges())?;
        let n = assigned.origin;
        child.sync_write(|st| {
            let own = st.meta("origin")?.unwrap_or(0) as u16;
            if own != 0 && own != n {
                return Err(Error::OriginConflict {
                    origin: n,
                    reason: format!("the fork already has origin {own}"),
                });
            }
            let mut held = st.origins()?;
            for row in &assigned.registry {
                if sync::check_registration(&held, row)? {
                    st.insert_origin(row)?;
                    held.push(row.clone());
                }
            }
            st.set_meta("origin", i64::from(n))?;
            for r in &parent_ranges {
                st.insert_origin_range(r)?;
            }
            for (kind, hi) in [
                (IdKind::Stmt, record.hw_stmt),
                (IdKind::Node, record.hw_node),
                (IdKind::BNode, record.hw_bnode),
            ] {
                if hi > 0 {
                    st.insert_origin_range(&OriginRange {
                        kind,
                        hi,
                        origin: assigned.parent_origin,
                    })?;
                }
            }
            Ok(())
        })?;
        self.refresh_origin_context()?;
        child.refresh_origin_context()?;
        Ok(PeerAssignment {
            uuid: child_uuid,
            origin: n,
            new: assigned.new,
        })
    }

    /// The sync cursors of every peer this file has exchanged changes with.
    ///
    /// # Errors
    ///
    /// `Unsupported` on a redb file, or a storage error.
    pub fn sync_peers(&self) -> Result<Vec<SyncPeer>> {
        self.with_read_store(|s| {
            Ok(s.sync_peers()?
                .into_iter()
                .map(|(uuid, r, t)| SyncPeer {
                    uuid,
                    received_to_t: r.max(0) as u64,
                    sent_to_t: t.max(0) as u64,
                })
                .collect())
        })
    }

    /// The changes of this file's transactions after `since_t`, for a peer to merge.
    /// See [`tm_core::merge::export_changes`] for what travels.
    ///
    /// # Errors
    ///
    /// `OriginUnset` when this file has no origin number, `Unsupported` on a redb
    /// file, or a storage error.
    // @tg: implements:: [[openspec:memory-merge#Incremental change sets]]
    pub fn export_changes(&self, since_t: u64, opts: &ExportOptions) -> Result<ChangeSet> {
        self.with_read_store(|store| merge::export_changes(store, since_t, opts))
    }

    /// The changes for the peer `uuid` since the last export to it, without its own
    /// assertions (design D6), recording what was sent in the peer's cursor.
    ///
    /// # Errors
    ///
    /// As [`Db::export_changes`], and `Unsupported` for an unknown peer.
    // @tg: implements:: [[openspec:memory-merge#A peer is not sent its own assertions]]
    pub fn export_changes_for(&self, uuid: &str, opts: &ExportOptions) -> Result<ChangeSet> {
        let since = self
            .sync_peers()?
            .into_iter()
            .find(|p| p.uuid == uuid)
            .map_or(0, |p| p.sent_to_t);
        let opts = ExportOptions {
            peer: Some(uuid.to_string()),
            ..opts.clone()
        };
        let cs = self.export_changes(since, &opts)?;
        self.sync_write(|st| st.advance_sync_peer(uuid, None, Some(cs.to_t as i64)))?;
        Ok(cs)
    }

    /// Merges `cs` in one transaction: the union of its statements with this file,
    /// the earliest retraction of each, and the peer's cursor advanced. A refusal
    /// (a constraint, `MergeConflict`, `MergeRefused`) writes nothing.
    ///
    /// # Errors
    ///
    /// See `Tx::merge` and the commit-time check errors.
    // @tg: implements:: [[openspec:memory-merge#Merge is union with earliest retraction]]
    pub fn merge(&self, cs: &ChangeSet, opts: &MergeOptions) -> Result<MergeReport> {
        let mut out = None;
        self.transact(Default::default(), |tx| {
            out = Some(tx.merge(cs, opts)?);
            Ok(())
        })?;
        let r = out.expect("the merge body ran");
        if !r.registered.is_empty() {
            self.refresh_origin_context()?;
        }
        Ok(r)
    }

    /// Runs the merge as a dry run and reports what it would do, committing nothing.
    ///
    /// # Errors
    ///
    /// A host or budget error; a refusal of the merge is reported in
    /// [`MergePreview::failure`].
    // @tg: implements:: [[openspec:memory-merge#Merge preview]]
    pub fn preview_merge(&self, cs: &ChangeSet, opts: &MergeOptions) -> Result<MergePreview> {
        let mut outcome: Option<(Result<MergeReport>, TxId, i64)> = None;
        let report = self.transact(tiramemsu_dry_run(), |tx| {
            let (t, instant) = (tx.t(), tx.instant());
            outcome = Some((tx.merge(cs, opts), t, instant));
            Ok(())
        })?;
        let (r, t, instant) = outcome.expect("the dry run ran its body");
        let scope = PreviewScope {
            basis: TxId(t.0 - 1),
            t,
            instant,
        };
        Ok(match r {
            Ok(m) => MergePreview {
                merge: Some(m),
                report: Some(report),
                failure: None,
                scope,
            },
            Err(e) => MergePreview {
                merge: None,
                report: None,
                failure: Some(e),
                scope,
            },
        })
    }
}

fn tiramemsu_dry_run() -> tm_core::TxOptions {
    tm_core::TxOptions {
        dry_run: true,
        ..Default::default()
    }
}
